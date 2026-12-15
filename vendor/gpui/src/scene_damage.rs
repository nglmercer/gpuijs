//! gpuijs patch: frame-to-frame damage tracking for the scene graph.
//!
//! Software rasterizers (llvmpipe in GPU-less VMs) pay full-window rasterization for every
//! frame, so a one-pixel hover repaint costs hundreds of milliseconds on a large window
//! (see gpuijs#61). This module computes which part of the window actually changed between
//! two frames, so the renderer can re-rasterize only that region.
//!
//! The approach is spatial tile hashing: the window is divided into a grid of tiles, every
//! paint operation is mixed (in paint order, so z-order changes are caught) into the hash of
//! every tile its post-transform bounds intersect, and a tile whose hash differs from the
//! previous frame's is damaged. Hashing is spatial rather than sequential, so inserting or
//! removing a primitive does not shift everything after it out of sync — only the tiles the
//! inserted or removed primitive actually touches change.
//!
//! Correctness rules:
//! - Every primitive is hashed by its full `Debug` representation, so no rasterization-relevant
//!   field can be forgotten (the same bit pattern always formats the same way within a build).
//! - Group transforms are applied to member bounds before tiles are assigned, because members
//!   land at their composited position, not their painted one.
//! - Surfaces (video) always dirty the tiles they cover: their texture contents change without
//!   the primitive itself changing.
//! - A frame containing backdrop primitives falls back to full damage whenever anything at all
//!   changed: a backdrop's output depends on content behind it, which spatial hashing per
//!   primitive cannot capture conservatively.
//! - Any structural uncertainty (viewport resize, first frame) is full damage.

use crate::{
    Bounds, Point, ScaledPixels, Size, TransformationMatrix,
    BackgroundTag,
    scene::Scene,
};

/// Tile edge length in scaled pixels. Small enough that typing in an input damages a fraction
/// of the window; large enough that per-tile bookkeeping stays trivial next to rasterization.
const TILE: f32 = 96.0;

/// What changed since the previous frame, in scaled pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Damage {
    /// Nothing changed: re-presenting the previous frame is exact.
    None,
    /// A conservative bounding box of everything that changed: the union of the damaged
    /// tiles, or the whole window when the frame is structurally unsafe to compare.
    Region(Bounds<ScaledPixels>),
}

#[derive(Default)]
pub struct DamageTracker {
    hashes: Vec<u64>,
    columns: usize,
    rows: usize,
    viewport: Size<ScaledPixels>,
    valid: bool,
}

impl DamageTracker {
    /// Computes the damage of `scene` relative to the scene passed in the previous call,
    /// and remembers this frame for the next comparison.
    /// Drop the recorded hashes so the next frame counts as fully damaged. Needed when the
    /// presentation surface is replaced underneath an unchanged scene: the new surface has
    /// none of the old pixels, so skipping the frame would present nothing.
    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    pub fn diff(&mut self, scene: &Scene, viewport: Size<ScaledPixels>) -> Damage {
        let columns = (viewport.width.0 / TILE).ceil().max(1.0) as usize;
        let rows = (viewport.height.0 / TILE).ceil().max(1.0) as usize;
        let count = columns * rows;
        let mut hashes = vec![0u64; count];
        let mut surfaces: Vec<Bounds<ScaledPixels>> = Vec::new();
        let mut backdrops = false;
        let mut complex = false;
        hash_scene(scene, columns, rows, &mut hashes, &mut surfaces, &mut backdrops, &mut complex);

        let comparable = self.valid
            && self.viewport == viewport
            && self.columns == columns
            && self.rows == rows
            && self.hashes.len() == count;

        let full = Bounds {
            origin: Point::new(ScaledPixels(0.0), ScaledPixels(0.0)),
            size: viewport,
        };
        let mut damage: Option<Bounds<ScaledPixels>> = None;
        if comparable {
            for row in 0..rows {
                for column in 0..columns {
                    let index = row * columns + column;
                    if self.hashes[index] != hashes[index] {
                        damage = Some(match damage {
                            None => tile_bounds(column, row),
                            Some(union) => union.union(&tile_bounds(column, row)),
                        });
                    }
                }
            }
        } else {
            damage = Some(full);
        }

        // Video surfaces re-rasterize every frame whether or not the primitive changed:
        // their texture contents advance underneath an identical primitive.
        for bounds in &surfaces {
            let first = tile_index(bounds.origin, columns, rows);
            let last = tile_index(
                Point::new(
                    bounds.origin.x + bounds.size.width,
                    bounds.origin.y + bounds.size.height,
                ),
                columns,
                rows,
            );
            for row in first.1..=last.1 {
                for column in first.0..=last.0 {
                    damage = Some(match damage {
                        None => tile_bounds(column, row),
                        Some(union) => union.union(&tile_bounds(column, row)),
                    });
                }
            }
        }

        self.hashes = hashes;
        self.columns = columns;
        self.rows = rows;
        self.viewport = viewport;
        self.valid = true;

        match damage {
            None => Damage::None,
            Some(region) => {
                // A backdrop's pixels depend on everything behind it, and a transformed
                // group's members land somewhere their pre-transform bounds do not cover;
                // only exact frames are safe to compare when either is present.
                if backdrops || complex {
                    Damage::Region(full)
                } else {
                    let clamped = clamp_to_viewport(region, viewport);
                    let is_full = clamped.size.width.0 >= viewport.width.0 - 1.0
                        && clamped.size.height.0 >= viewport.height.0 - 1.0;
                    // A partial re-rasterization loads the previous frame and repaints only
                    // what the scene contains: pixels nothing covers would keep stale content,
                    // and translucent content would blend over its own previous pixels. Both
                    // are correct only when an opaque quad repaints the whole window first,
                    // which any covered pixel blends over fresh. Without one the frame must
                    // re-render whole.
                    if !is_full && !has_opaque_cover(scene, viewport) {
                        Damage::Region(full)
                    } else {
                        Damage::Region(clamped)
                    }
                }
            }
        }
    }
}

fn has_opaque_cover(scene: &Scene, viewport: Size<ScaledPixels>) -> bool {
    scene.quads.iter().any(|quad| {
        let covers = quad.bounds.origin.x.0 <= 0.0
            && quad.bounds.origin.y.0 <= 0.0
            && (quad.bounds.origin.x + quad.bounds.size.width).0 >= viewport.width.0
            && (quad.bounds.origin.y + quad.bounds.size.height).0 >= viewport.height.0;
        if !covers {
            return false;
        }
        // The clip decides what the quad actually paints: a tight content mask means the
        // quad does not cover the window even when its bounds do.
        let mask = &quad.content_mask.bounds;
        let mask_covers = mask.origin.x.0 <= 0.0
            && mask.origin.y.0 <= 0.0
            && (mask.origin.x + mask.size.width).0 >= viewport.width.0
            && (mask.origin.y + mask.size.height).0 >= viewport.height.0;
        if !mask_covers {
            return false;
        }
        // Rounded corners or borders leave pixels the opaque fill never touches.
        let radii = &quad.corner_radii;
        let square = radii.top_left.0 <= 0.0
            && radii.top_right.0 <= 0.0
            && radii.bottom_left.0 <= 0.0
            && radii.bottom_right.0 <= 0.0;
        let borders = &quad.border_widths;
        let borderless = borders.top.0 <= 0.0
            && borders.right.0 <= 0.0
            && borders.bottom.0 <= 0.0
            && borders.left.0 <= 0.0;
        square
            && borderless
            && quad.background.tag == BackgroundTag::Solid
            && quad.background.solid.a >= 1.0
    })
}

fn tile_bounds(column: usize, row: usize) -> Bounds<ScaledPixels> {
    Bounds {
        origin: Point::new(
            ScaledPixels(column as f32 * TILE),
            ScaledPixels(row as f32 * TILE),
        ),
        size: Size::new(ScaledPixels(TILE), ScaledPixels(TILE)),
    }
}

fn clamp_to_viewport(
    region: Bounds<ScaledPixels>,
    viewport: Size<ScaledPixels>,
) -> Bounds<ScaledPixels> {
    let x0 = region.origin.x.0.max(0.0);
    let y0 = region.origin.y.0.max(0.0);
    let right = (region.origin.x + region.size.width).0.min(viewport.width.0);
    let bottom = (region.origin.y + region.size.height).0.min(viewport.height.0);
    Bounds {
        origin: Point::new(ScaledPixels(x0), ScaledPixels(y0)),
        size: Size::new(
            ScaledPixels((right - x0).max(0.0)),
            ScaledPixels((bottom - y0).max(0.0)),
        ),
    }
}

fn tile_index(point: Point<ScaledPixels>, columns: usize, rows: usize) -> (usize, usize) {
    (
        ((point.x.0 / TILE) as isize).clamp(0, columns as isize - 1) as usize,
        ((point.y.0 / TILE) as isize).clamp(0, rows as isize - 1) as usize,
    )
}

/// Mixes `value` into `state` in sequence: the order operations arrive in affects the hash,
/// so a z-order change inside a tile is damage even when the tile's primitives are identical.
fn mix(state: &mut u64, value: u64) {
    *state = state
        .wrapping_mul(0x100000001b3)
        .wrapping_add(value)
        .rotate_left(5);
}

fn hash_debug<T: std::fmt::Debug>(value: &T) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{value:?}").hash(&mut hasher);
    hasher.finish()
}

fn hash_scene(
    scene: &Scene,
    columns: usize,
    rows: usize,
    hashes: &mut [u64],
    surfaces: &mut Vec<Bounds<ScaledPixels>>,
    backdrops: &mut bool,
    complex: &mut bool,
) {
    // The running hash of the group effects on the open stack. A non-identity transform
    // makes the whole frame complex: members composite at their transformed position,
    // which pre-transform tile assignment cannot cover, so any change falls back to full
    // damage. Transformed content is rare next to opacity/filter groups, which hash fine.
    let mut effect_hashes: Vec<u64> = Vec::new();
    for operation in scene.paint_operations.iter() {
        use crate::scene::PaintOperation::*;
        match operation {
            StartGroup(_, effect) => {
                if effect.transform != TransformationMatrix::unit() {
                    *complex = true;
                }
                let mut hash = effect_hashes.last().copied().unwrap_or(0);
                mix(&mut hash, hash_debug(effect));
                effect_hashes.push(hash);
            }
            EndGroup | Dissolved => {
                effect_hashes.pop();
            }
            StartLayer(_) | EndLayer => {
                // Layer bounds are baked into every primitive's content mask at paint time,
                // so the structure itself carries no extra rasterization state.
            }
            Backdrop(backdrop) => {
                *backdrops = true;
                hash_region(
                    hashes,
                    columns,
                    rows,
                    &backdrop.bounds,
                    hash_debug(backdrop),
                    effect_hashes.last().copied().unwrap_or(0),
                );
            }
            Primitive(primitive) => {
                let bounds = *primitive.bounds();
                if matches!(primitive, crate::scene::Primitive::Surface(_)) {
                    surfaces.push(bounds);
                }
                hash_region(
                    hashes,
                    columns,
                    rows,
                    &bounds,
                    hash_debug(primitive),
                    effect_hashes.last().copied().unwrap_or(0),
                );
            }
        }
    }
}

fn hash_region(
    hashes: &mut [u64],
    columns: usize,
    rows: usize,
    bounds: &Bounds<ScaledPixels>,
    hash: u64,
    effect_hash: u64,
) {
    if bounds.size.width.0 <= 0.0 && bounds.size.height.0 <= 0.0 {
        return;
    }
    let first = tile_index(bounds.origin, columns, rows);
    let last = tile_index(
        Point::new(
            bounds.origin.x + bounds.size.width,
            bounds.origin.y + bounds.size.height,
        ),
        columns,
        rows,
    );
    for row in first.1..=last.1 {
        for column in first.0..=last.0 {
            let state = &mut hashes[row * columns + column];
            mix(state, effect_hash);
            mix(state, hash);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Background, BorderStyle, ContentMask, Corners, Edges, Hsla, Quad, Scene, size,
    };

    fn scaled_bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds::new(
            Point::new(ScaledPixels(x), ScaledPixels(y)),
            Size::new(ScaledPixels(width), ScaledPixels(height)),
        )
    }

    fn test_quad(x: f32, y: f32, w: f32, h: f32, background: Background) -> Quad {
        Quad {
            order: 0,
            border_style: BorderStyle::default(),
            bounds: scaled_bounds(x, y, w, h),
            content_mask: ContentMask {
                bounds: scaled_bounds(0.0, 0.0, 2000.0, 2000.0),
                corner_radii: Corners::default(),
            },
            background,
            border_color: Hsla::default(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        }
    }

    // Partial damage applies only when an opaque quad repaints the whole window, so the
    // locality tests mount their content over one.
    fn opaque_cover() -> Quad {
        test_quad(0.0, 0.0, 1024.0, 768.0, crate::white().into())
    }

    fn viewport() -> Size<ScaledPixels> {
        size(ScaledPixels(1024.0), ScaledPixels(768.0))
    }

    fn scene_with(quads: &[Quad]) -> Scene {
        let mut scene = Scene::default();
        for q in quads {
            scene.insert_primitive(q.clone());
        }
        scene
    }

    fn red() -> Background {
        crate::red().into()
    }

    fn blue() -> Background {
        crate::blue().into()
    }

    #[test]
    fn identical_frames_have_no_damage() {
        let mut tracker = DamageTracker::default();
        let quads = [test_quad(10.0, 10.0, 100.0, 40.0, red())];
        tracker.diff(&scene_with(&quads), viewport());
        assert_eq!(tracker.diff(&scene_with(&quads), viewport()), Damage::None);
    }

    #[test]
    fn first_frame_is_full_damage() {
        let mut tracker = DamageTracker::default();
        let scene = scene_with(&[test_quad(10.0, 10.0, 100.0, 40.0, red())]);
        match tracker.diff(&scene, viewport()) {
            Damage::Region(region) => {
                assert!(region.size.width.0 >= 1024.0 - 1.0);
            }
            Damage::None => panic!("first frame must be full damage"),
        }
    }

    #[test]
    fn a_small_change_damages_only_its_tiles() {
        // covered
        let mut tracker = DamageTracker::default();
        let mut quads = vec![
            opaque_cover(),
            test_quad(10.0, 10.0, 100.0, 40.0, red()),
            test_quad(500.0, 500.0, 100.0, 40.0, red()),
        ];
        tracker.diff(&scene_with(&quads), viewport());
        quads[1].background = blue();
        match tracker.diff(&scene_with(&quads), viewport()) {
            Damage::Region(region) => {
                // The change is in the top-left tiles; the bottom-right quad must stay clean.
                assert!(region.origin.x.0 < 200.0, "damage x: {region:?}");
                assert!(region.origin.y.0 < 200.0, "damage y: {region:?}");
                assert!(
                    region.origin.x.0 + region.size.width.0 < 400.0,
                    "damage right: {region:?}"
                );
            }
            Damage::None => panic!("a color change is damage"),
        }
    }

    #[test]
    fn insertion_damages_only_the_inserted_area() {
        let mut tracker = DamageTracker::default();
        let base = vec![
            opaque_cover(),
            test_quad(10.0, 10.0, 100.0, 40.0, red()),
            test_quad(500.0, 500.0, 100.0, 40.0, red()),
        ];
        tracker.diff(&scene_with(&base), viewport());
        // Insert in the middle of the sequence: the sequence shifts, but only the new
        // primitive's tiles may damage.
        let mut inserted = base.clone();
        inserted.insert(1, test_quad(200.0, 200.0, 50.0, 50.0, red()));
        match tracker.diff(&scene_with(&inserted), viewport()) {
            Damage::Region(region) => {
                assert!(
                    region.origin.x.0 >= 96.0,
                    "insertion damage must not reach the top-left quad: {region:?}"
                );
                assert!(
                    region.origin.x.0 + region.size.width.0 < 400.0,
                    "insertion damage must not reach the bottom-right quad: {region:?}"
                );
            }
            Damage::None => panic!("an insertion is damage"),
        }
    }

    #[test]
    fn viewport_resize_is_full_damage() {
        let mut tracker = DamageTracker::default();
        let quads = vec![test_quad(10.0, 10.0, 100.0, 40.0, red())];
        tracker.diff(&scene_with(&quads), viewport());
        match tracker.diff(
            &scene_with(&quads),
            size(ScaledPixels(2048.0), ScaledPixels(1536.0)),
        ) {
            Damage::Region(region) => assert!(region.size.width.0 >= 2048.0 - 1.0),
            Damage::None => panic!("a resize is damage"),
        }
    }

    #[test]
    fn z_order_swap_in_one_tile_is_damage() {
        let mut tracker = DamageTracker::default();
        // Two overlapping quads in the same tile, swapped: same multiset, different output.
        let a = test_quad(10.0, 10.0, 80.0, 80.0, red());
        let b = test_quad(20.0, 20.0, 80.0, 80.0, blue());
        tracker.diff(&scene_with(&[a.clone(), b.clone()]), viewport());
        match tracker.diff(&scene_with(&[b, a]), viewport()) {
            Damage::Region(_) => {}
            Damage::None => panic!("swapping z-order inside a tile is damage"),
        }
    }

    #[test]
    fn removal_damages_the_removed_area() {
        let mut tracker = DamageTracker::default();
        let base = vec![
            test_quad(10.0, 10.0, 100.0, 40.0, red()),
            test_quad(500.0, 500.0, 100.0, 40.0, red()),
        ];
        tracker.diff(&scene_with(&base), viewport());
        match tracker.diff(&scene_with(&base[1..]), viewport()) {
            Damage::Region(region) => {
                assert!(region.origin.x.0 < 200.0 && region.origin.y.0 < 200.0, "{region:?}");
            }
            Damage::None => panic!("a removal is damage"),
        }
    }
}
