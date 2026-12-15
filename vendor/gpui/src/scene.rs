// todo("windows"): remove
#![cfg_attr(windows, allow(dead_code))]

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    AtlasTextureId, AtlasTile, Background, BlendMode, Bounds, ContentMask, Corners, Edges, Hsla,
    Pixels, Point, Radians, ScaledPixels, Size, bounds_tree::BoundsTree, point,
};
use std::{
    fmt::Debug,
    iter::Peekable,
    ops::{Add, Range, Sub},
    slice,
    sync::Arc,
};

#[allow(non_camel_case_types, unused)]
pub(crate) type PathVertex_ScaledPixels = PathVertex<ScaledPixels>;

pub(crate) type DrawOrder = u32;

#[derive(Default)]
pub(crate) struct Scene {
    pub(crate) paint_operations: Vec<PaintOperation>,
    primitive_bounds: BoundsTree<ScaledPixels>,
    layer_stack: Vec<DrawOrder>,
    /// gpuijs patch: groups, in the order they start, each the draw orders `start..end` its
    /// painting took, so a renderer can draw a group offscreen and composite it once, as CSS
    /// `opacity` and transforms do. Groups nest; `open_groups` holds the open ones (indices into
    /// `groups`) with the layer stacks set aside while each paints.
    groups: Vec<Group>,
    open_groups: Vec<(usize, Vec<DrawOrder>, Marks)>,
    /// gpuijs patch: CSS `backdrop-filter: blur()` areas, sorted by order once finished.
    pub(crate) backdrops: Vec<Backdrop>,
    pub(crate) shadows: Vec<Shadow>,
    pub(crate) quads: Vec<Quad>,
    pub(crate) paths: Vec<Path<ScaledPixels>>,
    pub(crate) underlines: Vec<Underline>,
    pub(crate) monochrome_sprites: Vec<MonochromeSprite>,
    pub(crate) polychrome_sprites: Vec<PolychromeSprite>,
    pub(crate) surfaces: Vec<PaintSurface>,
}

impl Scene {
    pub fn clear(&mut self) {
        self.paint_operations.clear();
        self.primitive_bounds.clear();
        self.layer_stack.clear();
        self.groups.clear();
        self.open_groups.clear();
        self.backdrops.clear();
        self.paths.clear();
        self.shadows.clear();
        self.quads.clear();
        self.underlines.clear();
        self.monochrome_sprites.clear();
        self.polychrome_sprites.clear();
        self.surfaces.clear();
    }

    pub fn len(&self) -> usize {
        self.paint_operations.len()
    }

    pub fn push_layer(&mut self, bounds: Bounds<ScaledPixels>) {
        let order = self.primitive_bounds.insert(bounds);
        self.layer_stack.push(order);
        self.paint_operations
            .push(PaintOperation::StartLayer(bounds));
    }

    pub fn pop_layer(&mut self) {
        self.layer_stack.pop();
        self.paint_operations.push(PaintOperation::EndLayer);
    }

    /// gpuijs patch: starts a group. `bounds` must cover everything painted (the viewport): the
    /// group starts above all that was painted before, and what it paints sorts above the start.
    pub fn push_group(&mut self, bounds: Bounds<ScaledPixels>, effect: GroupEffect) {
        let start = self.primitive_bounds.insert(bounds);
        self.groups.push(Group {
            start,
            end: DrawOrder::MAX,
            bounds,
            effect: effect.clone(),
        });
        // An enclosing layer would give everything one order below the group's; set it aside.
        let layers = std::mem::take(&mut self.layer_stack);
        let marks = self.marks();
        self.open_groups.push((self.groups.len() - 1, layers, marks));
        self.paint_operations
            .push(PaintOperation::StartGroup(bounds, effect));
    }

    /// gpuijs patch: how much of each kind of primitive there is, to find what a group painted.
    fn marks(&self) -> Marks {
        Marks {
            operations: self.paint_operations.len(),
            groups: self.groups.len(),
            backdrops: self.backdrops.len(),
            shadows: self.shadows.len(),
            quads: self.quads.len(),
            paths: self.paths.len(),
            underlines: self.underlines.len(),
            monochrome_sprites: self.monochrome_sprites.len(),
            polychrome_sprites: self.polychrome_sprites.len(),
            surfaces: self.surfaces.len(),
        }
    }

    /// Conservative pre-transform bounds of what has been painted since `start`.
    /// Returns `None` when nested live groups make the exact contents unknown.
    fn painted_bounds_since(&self, start: &Marks) -> Option<Bounds<ScaledPixels>> {
        let now = self.marks();
        if now.groups != start.groups {
            return None;
        }
        let mut union: Option<Bounds<ScaledPixels>> = None;
        let mut add = |bounds: Bounds<ScaledPixels>| {
            union = Some(union.map_or(bounds, |u| u.union(&bounds)));
        };
        for shadow in &self.shadows[start.shadows..] {
            let reach = if shadow.inset != 0 {
                shadow.clip_bounds
            } else {
                shadow.bounds.dilate(shadow.blur_radius * 3.0)
            };
            add(reach);
        }
        for quad in &self.quads[start.quads..] {
            add(quad.bounds);
        }
        for path in &self.paths[start.paths..] {
            add(path.bounds);
        }
        for underline in &self.underlines[start.underlines..] {
            add(underline.bounds);
        }
        for sprite in &self.monochrome_sprites[start.monochrome_sprites..] {
            let [[a, b], [c, d]] = sprite.transformation.rotation_scale;
            let [tx, ty] = sprite.transformation.translation;
            let x0 = sprite.bounds.origin.x.0;
            let y0 = sprite.bounds.origin.y.0;
            let x1 = x0 + sprite.bounds.size.width.0;
            let y1 = y0 + sprite.bounds.size.height.0;
            let mut left = f32::INFINITY;
            let mut top = f32::INFINITY;
            let mut right = f32::NEG_INFINITY;
            let mut bottom = f32::NEG_INFINITY;
            for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
                left = left.min(a * x + b * y + tx);
                right = right.max(a * x + b * y + tx);
                top = top.min(c * x + d * y + ty);
                bottom = bottom.max(c * x + d * y + ty);
            }
            add(Bounds::new(
                point(ScaledPixels(left), ScaledPixels(top)),
                Size {
                    width: ScaledPixels(right - left),
                    height: ScaledPixels(bottom - top),
                },
            ));
        }
        for sprite in &self.polychrome_sprites[start.polychrome_sprites..] {
            add(sprite.bounds);
        }
        for surface in &self.surfaces[start.surfaces..] {
            add(surface.bounds);
        }
        for backdrop in &self.backdrops[start.backdrops..] {
            add(backdrop.bounds.dilate(backdrop.sigma * 3.0));
        }
        // Antialiasing can cover the half texel just outside primitive bounds. An empty
        // group has empty bounds rather than unknown bounds.
        Some(union.map_or_else(Bounds::default, |bounds| {
            bounds.dilate(ScaledPixels(1.0))
        }))
    }

    /// gpuijs patch: a group with only an opacity, whose primitives don't overlap, looks the same
    /// with each primitive's alpha scaled instead: do that and drop the group, saving the renderer
    /// an offscreen pass over the window (MUI dims each sidebar item to 70%). Glyphs may touch
    /// one another; only their antialiased edges meet. Returns whether it did.
    fn dissolve_group(&mut self, index: usize, start: &Marks) -> bool {
        const MAX_PRIMITIVES: usize = 48;
        let effect = self.groups[index].effect.clone();
        let now = self.marks();
        // Taken just after this group started: any group since nests inside it.
        // gpuijs patch: a clip, mask or non-normal blend is a per-pixel composite effect:
        // fading each primitive instead would not reproduce it.
        if effect.transform != TransformationMatrix::unit()
            || effect.filter.is_some()
            || effect.clip.is_some()
            || effect.mask.is_some()
            || effect.blend != BlendMode::Normal
            || now.groups != start.groups
            || now.backdrops != start.backdrops
            || now.paths != start.paths
            || now.surfaces != start.surfaces
        {
            return false;
        }
        let clipped = |b: &Bounds<ScaledPixels>, m: &ContentMask<ScaledPixels>| b.intersect(&m.bounds);
        let mut boxes: Vec<(bool, Bounds<ScaledPixels>)> = Vec::new();
        let shadows = self.shadows[start.shadows..].iter().map(|s| {
            let reach = if s.inset != 0 { &s.clip_bounds } else { &s.bounds };
            (false, clipped(&reach.dilate(s.blur_radius * 3.), &s.content_mask))
        });
        let quads = self.quads[start.quads..].iter().map(|q| (false, clipped(&q.bounds, &q.content_mask)));
        let underlines = self.underlines[start.underlines..]
            .iter()
            .map(|u| (false, clipped(&u.bounds, &u.content_mask)));
        let glyphs = self.monochrome_sprites[start.monochrome_sprites..]
            .iter()
            .map(|g| (true, clipped(&g.bounds, &g.content_mask)));
        let images = self.polychrome_sprites[start.polychrome_sprites..]
            .iter()
            .map(|p| (false, clipped(&p.bounds, &p.content_mask)));
        for item in shadows.chain(quads).chain(underlines).chain(glyphs).chain(images) {
            if boxes.len() == MAX_PRIMITIVES {
                return false;
            }
            let overlaps = boxes.iter().any(|(glyph, b)| {
                !(*glyph && item.0) && !b.intersect(&item.1).is_empty()
            });
            if overlaps {
                return false;
            }
            boxes.push(item);
        }
        let o = effect.opacity;
        let fade = |primitive: &mut Primitive| match primitive {
            Primitive::Shadow(s) => s.color = s.color.opacity(o),
            Primitive::Quad(q) => {
                q.background = q.background.opacity(o);
                q.border_color = q.border_color.opacity(o);
            }
            Primitive::Underline(u) => u.color = u.color.opacity(o),
            Primitive::MonochromeSprite(g) => g.color = g.color.opacity(o),
            Primitive::PolychromeSprite(p) => p.opacity *= o,
            Primitive::Path(_) | Primitive::Surface(_) => {}
        };
        for s in &mut self.shadows[start.shadows..] {
            s.color = s.color.opacity(o);
        }
        for q in &mut self.quads[start.quads..] {
            q.background = q.background.opacity(o);
            q.border_color = q.border_color.opacity(o);
        }
        for u in &mut self.underlines[start.underlines..] {
            u.color = u.color.opacity(o);
        }
        for g in &mut self.monochrome_sprites[start.monochrome_sprites..] {
            g.color = g.color.opacity(o);
        }
        for p in &mut self.polychrome_sprites[start.polychrome_sprites..] {
            p.opacity *= o;
        }
        // Replaying these operations paints the result again; the group's start becomes a no-op.
        // shortcut: replaying only what's inside into a fresh group would fade it twice; only
        // cached views replay, which gpuijs doesn't use.
        self.paint_operations[start.operations] = PaintOperation::Dissolved;
        for operation in &mut self.paint_operations[start.operations + 1..] {
            if let PaintOperation::Primitive(primitive) = operation {
                fade(primitive);
            }
        }
        self.groups.truncate(index);
        true
    }

    /// gpuijs patch: ends the group `push_group` started, above everything it painted, so what
    /// is painted next sorts after the group.
    pub fn pop_group(&mut self) {
        if let Some((index, layers, marks)) = self.open_groups.pop() {
            if self.dissolve_group(index, &marks) {
                self.layer_stack = layers;
                return;
            }
            // Nested live groups make exact contents unknown; use the conservative
            // group bounds (currently the viewport) rather than skipping the composite.
            let content_bounds = self
                .painted_bounds_since(&marks)
                .or(Some(self.groups[index].bounds));
            self.groups[index].effect.content_bounds = content_bounds;
            if let PaintOperation::StartGroup(_, effect) =
                &mut self.paint_operations[marks.operations]
            {
                effect.content_bounds = content_bounds;
            }
            let end = self.primitive_bounds.insert(self.groups[index].bounds);
            self.groups[index].end = end;
            // The enclosing layers resume above the group.
            self.layer_stack = layers.iter().map(|_| end).collect();
        }
        self.paint_operations.push(PaintOperation::EndGroup);
    }

    /// gpuijs patch: whether any group blends, so a renderer knows its target must be
    /// readable (a blend composite samples what is below the group). Only Metal asks.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn has_blended_groups(&self) -> bool {
        self.groups.iter().any(|g| g.effect.blend != BlendMode::Normal)
    }

    /// gpuijs patch: for each group, whether a non-normal blend group's nearest enclosing
    /// group is this one. Only that nearest group needs offscreen isolation when its own
    /// composite effect is degraded away; inner groups already isolate more deeply nested blending.
    pub(crate) fn direct_blended_descendant_mask(&self) -> Vec<bool> {
        let mut direct = vec![false; self.groups.len()];
        let mut open_groups: Vec<usize> = Vec::new();
        for (index, group) in self.groups.iter().enumerate() {
            while open_groups
                .last()
                .is_some_and(|open| group.start >= self.groups[*open].end)
            {
                open_groups.pop();
            }
            if let Some(parent) = open_groups.last().copied()
                && group.effect.blend != BlendMode::Normal
            {
                direct[parent] = true;
            }
            open_groups.push(index);
        }
        direct
    }

    /// gpuijs patch: the groups drawing `order`, outermost first.
    pub(crate) fn groups_at(&self, order: DrawOrder) -> impl Iterator<Item = (usize, GroupEffect)> + '_ {
        let started = self.groups.partition_point(|g| g.start <= order);
        self.groups[..started]
            .iter()
            .enumerate()
            .filter(move |(_, g)| order < g.end)
            .map(|(i, g)| (i, g.effect.clone()))
    }

    /// gpuijs patch: blurs what is drawn under `backdrop.bounds` before it, as CSS
    /// `backdrop-filter: blur()` does under an element's background.
    pub(crate) fn insert_backdrop(&mut self, mut backdrop: Backdrop) {
        let clipped_bounds = backdrop.bounds.intersect(&backdrop.content_mask.bounds);
        if clipped_bounds.is_empty() {
            return;
        }
        backdrop.order = self
            .layer_stack
            .last()
            .copied()
            .unwrap_or_else(|| self.primitive_bounds.insert(clipped_bounds));
        self.backdrops.push(backdrop.clone());
        self.paint_operations.push(PaintOperation::Backdrop(backdrop));
    }

    pub fn insert_primitive(&mut self, primitive: impl Into<Primitive>) {
        let mut primitive = primitive.into();
        let clipped_bounds = primitive
            .bounds()
            .intersect(&primitive.content_mask().bounds);

        if clipped_bounds.is_empty() {
            return;
        }

        let order = self
            .layer_stack
            .last()
            .copied()
            .unwrap_or_else(|| self.primitive_bounds.insert(clipped_bounds));
        match &mut primitive {
            Primitive::Shadow(shadow) => {
                shadow.order = order;
                self.shadows.push(shadow.clone());
            }
            Primitive::Quad(quad) => {
                quad.order = order;
                self.quads.push(quad.clone());
            }
            Primitive::Path(path) => {
                path.order = order;
                path.id = PathId(self.paths.len());
                self.paths.push(path.clone());
            }
            Primitive::Underline(underline) => {
                underline.order = order;
                self.underlines.push(underline.clone());
            }
            Primitive::MonochromeSprite(sprite) => {
                sprite.order = order;
                self.monochrome_sprites.push(sprite.clone());
            }
            Primitive::PolychromeSprite(sprite) => {
                sprite.order = order;
                self.polychrome_sprites.push(sprite.clone());
            }
            Primitive::Surface(surface) => {
                surface.order = order;
                self.surfaces.push(surface.clone());
            }
        }
        self.paint_operations
            .push(PaintOperation::Primitive(primitive));
    }

    pub fn replay(&mut self, range: Range<usize>, prev_scene: &Scene) {
        for operation in &prev_scene.paint_operations[range] {
            match operation {
                PaintOperation::Primitive(primitive) => self.insert_primitive(primitive.clone()),
                PaintOperation::StartLayer(bounds) => self.push_layer(*bounds),
                PaintOperation::EndLayer => self.pop_layer(),
                PaintOperation::StartGroup(bounds, effect) => {
                    self.push_group(*bounds, effect.clone())
                }
                PaintOperation::EndGroup => self.pop_group(),
                PaintOperation::Dissolved => {}
                PaintOperation::Backdrop(backdrop) => self.insert_backdrop(backdrop.clone()),
            }
        }
    }

    pub fn finish(&mut self) {
        self.backdrops.sort_by_key(|backdrop| backdrop.order);
        self.shadows.sort_by_key(|shadow| shadow.order);
        self.quads.sort_by_key(|quad| quad.order);
        self.paths.sort_by_key(|path| path.order);
        self.underlines.sort_by_key(|underline| underline.order);
        self.monochrome_sprites
            .sort_by_key(|sprite| (sprite.order, sprite.tile.tile_id));
        self.polychrome_sprites
            .sort_by_key(|sprite| (sprite.order, sprite.tile.tile_id));
        self.surfaces.sort_by_key(|surface| surface.order);
    }

    #[cfg_attr(
        all(
            any(target_os = "linux", target_os = "freebsd"),
            not(any(feature = "x11", feature = "wayland"))
        ),
        allow(dead_code)
    )]
    pub(crate) fn batches(&self) -> impl Iterator<Item = PrimitiveBatch<'_>> {
        BatchIterator {
            group_bounds: {
                // gpuijs patch: a backdrop is drawn between batches too.
                let mut b: Vec<DrawOrder> = self.groups.iter().flat_map(|g| [g.start, g.end]).collect();
                b.extend(self.backdrops.iter().map(|backdrop| backdrop.order));
                b.sort_unstable();
                b
            },
            shadows: &self.shadows,
            shadows_start: 0,
            shadows_iter: self.shadows.iter().peekable(),
            quads: &self.quads,
            quads_start: 0,
            quads_iter: self.quads.iter().peekable(),
            paths: &self.paths,
            paths_start: 0,
            paths_iter: self.paths.iter().peekable(),
            underlines: &self.underlines,
            underlines_start: 0,
            underlines_iter: self.underlines.iter().peekable(),
            monochrome_sprites: &self.monochrome_sprites,
            monochrome_sprites_start: 0,
            monochrome_sprites_iter: self.monochrome_sprites.iter().peekable(),
            polychrome_sprites: &self.polychrome_sprites,
            polychrome_sprites_start: 0,
            polychrome_sprites_iter: self.polychrome_sprites.iter().peekable(),
            surfaces: &self.surfaces,
            surfaces_start: 0,
            surfaces_iter: self.surfaces.iter().peekable(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Default)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) enum PrimitiveKind {
    Shadow,
    #[default]
    Quad,
    Path,
    Underline,
    MonochromeSprite,
    PolychromeSprite,
    Surface,
}

/// gpuijs patch: a group's draw orders and effect.
#[derive(Clone, Debug)]
struct Group {
    start: DrawOrder,
    /// `DrawOrder::MAX` while the group is open.
    end: DrawOrder,
    bounds: Bounds<ScaledPixels>,
    effect: GroupEffect,
}

/// gpuijs patch: the number of each kind of primitive at some point, see `Scene::marks`.
struct Marks {
    operations: usize,
    groups: usize,
    backdrops: usize,
    shadows: usize,
    quads: usize,
    paths: usize,
    underlines: usize,
    monochrome_sprites: usize,
    polychrome_sprites: usize,
    surfaces: usize,
}

/// gpuijs patch: how a group's offscreen pixels are composited onto what is below it.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupEffect {
    /// Multiplies the whole group's alpha.
    pub opacity: f32,
    /// Where the group's pixels go, in window device pixels.
    pub transform: TransformationMatrix,
    /// CSS `filter`, its blur in device pixels, and the area it blurs.
    pub filter: Option<(crate::Filter, Bounds<ScaledPixels>)>,
    /// The clip active where the group was pushed, in window device pixels: the composited
    /// group (shadow and blur included) is clipped to it as a whole, not just its primitives.
    pub content_mask: ContentMask<ScaledPixels>,
    /// gpuijs patch: CSS `clip-path`, resolved to device pixels in the group's own
    /// (pre-transform) space: the composite keeps only pixels inside it.
    pub clip: Option<GroupClip>,
    /// gpuijs patch: CSS `mask-image` linear gradient, resolved to device pixels in the
    /// group's own space: the composite multiplies alpha by it.
    pub mask: Option<GroupMask>,
    /// gpuijs patch: CSS `mix-blend-mode` (`Normal` composites over, as before).
    pub blend: BlendMode,
    /// Conservative pre-transform bounds of what the group painted, filled in when the
    /// group ends. `None` means not yet computed; unknown contents use the group bounds.
    pub content_bounds: Option<Bounds<ScaledPixels>>,
}

/// gpuijs patch: a resolved `clip-path` shape, in window device pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum GroupClip {
    /// A circle or ellipse (a circle's radii are equal).
    Ellipse {
        /// The center xy.
        center: [f32; 2],
        /// The radii xy.
        radii: [f32; 2],
    },
    /// A polygon.
    Polygon {
        /// The vertices xy.
        points: Vec<[f32; 2]>,
        /// The `evenodd` fill rule, where set.
        evenodd: bool,
    },
    /// An inset rectangle with rounded corners.
    Inset {
        /// The rectangle.
        bounds: Bounds<ScaledPixels>,
        /// The corner radii.
        radii: Corners<ScaledPixels>,
    },
}

/// gpuijs patch: a resolved `mask-image` linear gradient, in window device pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupMask {
    /// The mask's border box.
    pub bounds: Bounds<ScaledPixels>,
    /// The gradient angle, clockwise from "to top".
    pub angle: f32,
    /// The stops along the gradient line.
    pub stops: Vec<GroupMaskStop>,
    /// `mask-mode: luminance`, where set.
    pub luminance: bool,
}

/// gpuijs patch: one resolved mask stop: `at` as a fraction of the gradient line, `color`
/// unpremultiplied rgba.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroupMaskStop {
    /// The position as a fraction of the gradient line.
    pub at: f32,
    /// The unpremultiplied rgba color.
    pub color: [f32; 4],
}

/// gpuijs patch: an area whose backdrop is blurred: what was drawn there before `order` (within
/// the same group) is replaced by itself blurred, mixed in at `opacity`.
#[derive(Clone, Debug)]
pub(crate) struct Backdrop {
    pub order: DrawOrder,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    /// The Gaussian's standard deviation, CSS `blur()`'s length.
    pub sigma: ScaledPixels,
    pub opacity: f32,
}

pub(crate) enum PaintOperation {
    Primitive(Primitive),
    Backdrop(Backdrop),
    StartLayer(Bounds<ScaledPixels>),
    EndLayer,
    StartGroup(Bounds<ScaledPixels>, GroupEffect),
    EndGroup,
    /// gpuijs patch: a group that was dissolved into its primitives (`Scene::dissolve_group`).
    Dissolved,
}

#[derive(Clone, Debug)]
pub(crate) enum Primitive {
    Shadow(Shadow),
    Quad(Quad),
    Path(Path<ScaledPixels>),
    Underline(Underline),
    MonochromeSprite(MonochromeSprite),
    PolychromeSprite(PolychromeSprite),
    Surface(PaintSurface),
}

impl Primitive {
    pub fn bounds(&self) -> &Bounds<ScaledPixels> {
        match self {
            // gpuijs patch: an inset shadow draws over its padding box, whatever its hole.
            Primitive::Shadow(shadow) if shadow.inset != 0 => &shadow.clip_bounds,
            Primitive::Shadow(shadow) => &shadow.bounds,
            Primitive::Quad(quad) => &quad.bounds,
            Primitive::Path(path) => &path.bounds,
            Primitive::Underline(underline) => &underline.bounds,
            Primitive::MonochromeSprite(sprite) => &sprite.bounds,
            Primitive::PolychromeSprite(sprite) => &sprite.bounds,
            Primitive::Surface(surface) => &surface.bounds,
        }
    }

    pub fn content_mask(&self) -> &ContentMask<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.content_mask,
            Primitive::Quad(quad) => &quad.content_mask,
            Primitive::Path(path) => &path.content_mask,
            Primitive::Underline(underline) => &underline.content_mask,
            Primitive::MonochromeSprite(sprite) => &sprite.content_mask,
            Primitive::PolychromeSprite(sprite) => &sprite.content_mask,
            Primitive::Surface(surface) => &surface.content_mask,
        }
    }
}

#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
struct BatchIterator<'a> {
    /// gpuijs patch: every group's start and end, sorted; no batch spans one.
    group_bounds: Vec<DrawOrder>,
    shadows: &'a [Shadow],
    shadows_start: usize,
    shadows_iter: Peekable<slice::Iter<'a, Shadow>>,
    quads: &'a [Quad],
    quads_start: usize,
    quads_iter: Peekable<slice::Iter<'a, Quad>>,
    paths: &'a [Path<ScaledPixels>],
    paths_start: usize,
    paths_iter: Peekable<slice::Iter<'a, Path<ScaledPixels>>>,
    underlines: &'a [Underline],
    underlines_start: usize,
    underlines_iter: Peekable<slice::Iter<'a, Underline>>,
    monochrome_sprites: &'a [MonochromeSprite],
    monochrome_sprites_start: usize,
    monochrome_sprites_iter: Peekable<slice::Iter<'a, MonochromeSprite>>,
    polychrome_sprites: &'a [PolychromeSprite],
    polychrome_sprites_start: usize,
    polychrome_sprites_iter: Peekable<slice::Iter<'a, PolychromeSprite>>,
    surfaces: &'a [PaintSurface],
    surfaces_start: usize,
    surfaces_iter: Peekable<slice::Iter<'a, PaintSurface>>,
}

impl<'a> Iterator for BatchIterator<'a> {
    type Item = PrimitiveBatch<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut orders_and_kinds = [
            (
                self.shadows_iter.peek().map(|s| s.order),
                PrimitiveKind::Shadow,
            ),
            (self.quads_iter.peek().map(|q| q.order), PrimitiveKind::Quad),
            (self.paths_iter.peek().map(|q| q.order), PrimitiveKind::Path),
            (
                self.underlines_iter.peek().map(|u| u.order),
                PrimitiveKind::Underline,
            ),
            (
                self.monochrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::MonochromeSprite,
            ),
            (
                self.polychrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::PolychromeSprite,
            ),
            (
                self.surfaces_iter.peek().map(|s| s.order),
                PrimitiveKind::Surface,
            ),
        ];
        orders_and_kinds.sort_by_key(|(order, kind)| (order.unwrap_or(u32::MAX), *kind));

        let first = orders_and_kinds[0];
        let second = orders_and_kinds[1];
        let (batch_kind, max_order_and_kind) = if let Some(order) = first.0 {
            // gpuijs patch: a batch never mixes a group's primitives with others.
            let next = self.group_bounds.partition_point(|&b| b <= order);
            let boundary = self.group_bounds.get(next).copied().unwrap_or(u32::MAX);
            let max = (second.0.unwrap_or(u32::MAX), second.1);
            (first.1, max.min((boundary, PrimitiveKind::Shadow)))
        } else {
            return None;
        };

        match batch_kind {
            PrimitiveKind::Shadow => {
                let shadows_start = self.shadows_start;
                let mut shadows_end = shadows_start + 1;
                self.shadows_iter.next();
                while self
                    .shadows_iter
                    .next_if(|shadow| (shadow.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    shadows_end += 1;
                }
                self.shadows_start = shadows_end;
                Some(PrimitiveBatch::Shadows(
                    &self.shadows[shadows_start..shadows_end],
                ))
            }
            PrimitiveKind::Quad => {
                let quads_start = self.quads_start;
                let mut quads_end = quads_start + 1;
                self.quads_iter.next();
                while self
                    .quads_iter
                    .next_if(|quad| (quad.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    quads_end += 1;
                }
                self.quads_start = quads_end;
                Some(PrimitiveBatch::Quads(&self.quads[quads_start..quads_end]))
            }
            PrimitiveKind::Path => {
                let paths_start = self.paths_start;
                let mut paths_end = paths_start + 1;
                self.paths_iter.next();
                while self
                    .paths_iter
                    .next_if(|path| (path.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    paths_end += 1;
                }
                self.paths_start = paths_end;
                Some(PrimitiveBatch::Paths(&self.paths[paths_start..paths_end]))
            }
            PrimitiveKind::Underline => {
                let underlines_start = self.underlines_start;
                let mut underlines_end = underlines_start + 1;
                self.underlines_iter.next();
                while self
                    .underlines_iter
                    .next_if(|underline| (underline.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    underlines_end += 1;
                }
                self.underlines_start = underlines_end;
                Some(PrimitiveBatch::Underlines(
                    &self.underlines[underlines_start..underlines_end],
                ))
            }
            PrimitiveKind::MonochromeSprite => {
                let texture_id = self.monochrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.monochrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.monochrome_sprites_iter.next();
                while self
                    .monochrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.monochrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    sprites: &self.monochrome_sprites[sprites_start..sprites_end],
                })
            }
            PrimitiveKind::PolychromeSprite => {
                let texture_id = self.polychrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.polychrome_sprites_start;
                let mut sprites_end = self.polychrome_sprites_start + 1;
                self.polychrome_sprites_iter.next();
                while self
                    .polychrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.polychrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    sprites: &self.polychrome_sprites[sprites_start..sprites_end],
                })
            }
            PrimitiveKind::Surface => {
                let surfaces_start = self.surfaces_start;
                let mut surfaces_end = surfaces_start + 1;
                self.surfaces_iter.next();
                while self
                    .surfaces_iter
                    .next_if(|surface| (surface.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    surfaces_end += 1;
                }
                self.surfaces_start = surfaces_end;
                Some(PrimitiveBatch::Surfaces(
                    &self.surfaces[surfaces_start..surfaces_end],
                ))
            }
        }
    }
}

#[derive(Debug)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) enum PrimitiveBatch<'a> {
    Shadows(&'a [Shadow]),
    Quads(&'a [Quad]),
    Paths(&'a [Path<ScaledPixels>]),
    Underlines(&'a [Underline]),
    MonochromeSprites {
        texture_id: AtlasTextureId,
        sprites: &'a [MonochromeSprite],
    },
    PolychromeSprites {
        texture_id: AtlasTextureId,
        sprites: &'a [PolychromeSprite],
    },
    Surfaces(&'a [PaintSurface]),
}

/// gpuijs patch: the draw order a batch starts at.
impl PrimitiveBatch<'_> {
    pub(crate) fn order(&self) -> DrawOrder {
        match self {
            PrimitiveBatch::Shadows(s) => s[0].order,
            PrimitiveBatch::Quads(q) => q[0].order,
            PrimitiveBatch::Paths(p) => p[0].order,
            PrimitiveBatch::Underlines(u) => u[0].order,
            PrimitiveBatch::MonochromeSprites { sprites, .. } => sprites[0].order,
            PrimitiveBatch::PolychromeSprites { sprites, .. } => sprites[0].order,
            PrimitiveBatch::Surfaces(s) => s[0].order,
        }
    }
}

#[derive(Default, Debug, Clone)]
#[repr(C)]
pub(crate) struct Quad {
    pub order: DrawOrder,
    pub border_style: BorderStyle,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub background: Background,
    pub border_color: Hsla,
    pub corner_radii: Corners<ScaledPixels>,
    pub border_widths: Edges<ScaledPixels>,
}

impl From<Quad> for Primitive {
    fn from(quad: Quad) -> Self {
        Primitive::Quad(quad)
    }
}

#[derive(Debug, Clone)]
#[repr(C)]
pub(crate) struct Underline {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub thickness: ScaledPixels,
    pub wavy: u32,
}

impl From<Underline> for Primitive {
    fn from(underline: Underline) -> Self {
        Primitive::Underline(underline)
    }
}

#[derive(Debug, Clone)]
#[repr(C)]
pub(crate) struct Shadow {
    pub order: DrawOrder,
    pub blur_radius: ScaledPixels,
    pub bounds: Bounds<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    /// gpuijs patch: nonzero for an inset shadow, drawn inside `clip_bounds` (the padding box)
    /// wherever the blurred `bounds` (the hole) doesn't cover.
    pub inset: u32,
    pub clip_bounds: Bounds<ScaledPixels>,
    pub clip_radii: Corners<ScaledPixels>,
}

impl From<Shadow> for Primitive {
    fn from(shadow: Shadow) -> Self {
        Primitive::Shadow(shadow)
    }
}

/// The style of a border.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(C)]
pub enum BorderStyle {
    /// A solid border.
    #[default]
    Solid = 0,
    /// A dashed border.
    Dashed = 1,
    /// gpuijs patch: a dotted border, dots as long as the border is wide.
    Dotted = 2,
    /// gpuijs patch: a double border: two lines, each a third of its width.
    Double = 3,
}

/// A data type representing a 2 dimensional transformation that can be applied to an element.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct TransformationMatrix {
    /// 2x2 matrix containing rotation and scale,
    /// stored row-major
    pub rotation_scale: [[f32; 2]; 2],
    /// translation vector
    pub translation: [f32; 2],
}

impl Eq for TransformationMatrix {}

impl TransformationMatrix {
    /// The unit matrix, has no effect.
    pub fn unit() -> Self {
        Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [0.0, 0.0],
        }
    }

    /// Move the origin by a given point
    pub fn translate(mut self, point: Point<ScaledPixels>) -> Self {
        self.compose(Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [point.x.0, point.y.0],
        })
    }

    /// Clockwise rotation in radians around the origin
    pub fn rotate(self, angle: Radians) -> Self {
        self.compose(Self {
            rotation_scale: [
                [angle.0.cos(), -angle.0.sin()],
                [angle.0.sin(), angle.0.cos()],
            ],
            translation: [0.0, 0.0],
        })
    }

    /// Scale around the origin
    pub fn scale(self, size: Size<f32>) -> Self {
        self.compose(Self {
            rotation_scale: [[size.width, 0.0], [0.0, size.height]],
            translation: [0.0, 0.0],
        })
    }

    /// Perform matrix multiplication with another transformation
    /// to produce a new transformation that is the result of
    /// applying both transformations: first, `other`, then `self`.
    #[inline]
    pub fn compose(self, other: TransformationMatrix) -> TransformationMatrix {
        if other == Self::unit() {
            return self;
        }
        // Perform matrix multiplication
        TransformationMatrix {
            rotation_scale: [
                [
                    self.rotation_scale[0][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][0],
                    self.rotation_scale[0][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][1],
                ],
                [
                    self.rotation_scale[1][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][0],
                    self.rotation_scale[1][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][1],
                ],
            ],
            translation: [
                self.translation[0]
                    + self.rotation_scale[0][0] * other.translation[0]
                    + self.rotation_scale[0][1] * other.translation[1],
                self.translation[1]
                    + self.rotation_scale[1][0] * other.translation[0]
                    + self.rotation_scale[1][1] * other.translation[1],
            ],
        }
    }

    /// The inverse transformation, mapping a transformed point back to its original
    /// position: `inverse.apply(transform.apply(p)) == p` for every `p`. The linear part
    /// is inverted with the adjugate over the determinant and the translation becomes
    /// the negated transformed translation, `-R⁻¹t`.
    ///
    /// gpuijs patch: returns `None` for a singular matrix (a determinant of zero, e.g.
    /// `scale(0)`, or a non-finite one), which collapses every point onto a line or a
    /// point and so has no inverse. Used to hit-test CSS-transformed groups.
    pub fn inverse(&self) -> Option<Self> {
        let [[a, b], [c, d]] = self.rotation_scale;
        let det = a * d - b * c;
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let inv_det = 1.0 / det;
        let rotation_scale = [[d * inv_det, -b * inv_det], [-c * inv_det, a * inv_det]];
        let translation = [
            -(rotation_scale[0][0] * self.translation[0]
                + rotation_scale[0][1] * self.translation[1]),
            -(rotation_scale[1][0] * self.translation[0]
                + rotation_scale[1][1] * self.translation[1]),
        ];
        let inverse = Self {
            rotation_scale,
            translation,
        };
        // A tiny determinant can overflow the inverse to infinity; such a matrix has
        // no usable inverse either.
        if inverse
            .rotation_scale
            .iter()
            .flatten()
            .chain(inverse.translation.iter())
            .all(|value| value.is_finite())
        {
            Some(inverse)
        } else {
            None
        }
    }

    /// Apply transformation to a point, mainly useful for debugging
    pub fn apply(&self, point: Point<Pixels>) -> Point<Pixels> {
        let input = [point.x.0, point.y.0];
        let mut output = self.translation;
        for (i, output_cell) in output.iter_mut().enumerate() {
            for (k, input_cell) in input.iter().enumerate() {
                *output_cell += self.rotation_scale[i][k] * *input_cell;
            }
        }
        Point::new(output[0].into(), output[1].into())
    }
}

impl Default for TransformationMatrix {
    fn default() -> Self {
        Self::unit()
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
pub(crate) struct MonochromeSprite {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub tile: AtlasTile,
    pub transformation: TransformationMatrix,
}

impl From<MonochromeSprite> for Primitive {
    fn from(sprite: MonochromeSprite) -> Self {
        Primitive::MonochromeSprite(sprite)
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
pub(crate) struct PolychromeSprite {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub grayscale: bool,
    pub opacity: f32,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub tile: AtlasTile,
}

impl From<PolychromeSprite> for Primitive {
    fn from(sprite: PolychromeSprite) -> Self {
        Primitive::PolychromeSprite(sprite)
    }
}

/// gpuijs patch: a CPU-decoded video frame in NV12 format.
///
/// The Y plane is full resolution. The UV plane is half resolution in each dimension
/// (rounded up for odd sizes) with interleaved Cb/Cr bytes. The initial consumers
/// treat samples as full-range BT.601, matching the existing surface shader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoFrame {
    pub(crate) id: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) y_plane: Arc<[u8]>,
    pub(crate) y_stride: usize,
    pub(crate) uv_plane: Arc<[u8]>,
    pub(crate) uv_stride: usize,
}

impl VideoFrame {
    /// Create an NV12 frame from strided planes.
    ///
    /// Panics when a stride is too small or a plane is too short for the frame size.
    pub fn new_nv12(
        width: u32,
        height: u32,
        y_plane: Arc<[u8]>,
        y_stride: usize,
        uv_plane: Arc<[u8]>,
        uv_stride: usize,
    ) -> Self {
        assert!(width > 0 && height > 0, "video frames must be non-empty");
        let width = width as usize;
        let height = height as usize;
        let chroma_width = width.div_ceil(2);
        let chroma_height = height.div_ceil(2);
        assert!(y_stride >= width, "Y stride is smaller than the frame width");
        let y_required = y_stride
            .checked_mul(height - 1)
            .and_then(|length| length.checked_add(width))
            .expect("Y plane dimensions overflow");
        assert!(y_plane.len() >= y_required, "Y plane is too short");
        assert!(
            uv_stride >= chroma_width * 2,
            "UV stride is smaller than the interleaved chroma width"
        );
        assert!(uv_stride % 2 == 0, "NV12 UV strides must be even");
        let uv_required = uv_stride
            .checked_mul(chroma_height - 1)
            .and_then(|length| length.checked_add(chroma_width * 2))
            .expect("UV plane dimensions overflow");
        assert!(uv_plane.len() >= uv_required, "UV plane is too short");
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            width: width as u32,
            height: height as u32,
            y_plane,
            y_stride,
            uv_plane,
            uv_stride,
        }
    }

    /// Create an NV12 frame from tightly packed planes.
    pub fn from_nv12_planes(width: u32, height: u32, y_plane: Vec<u8>, uv_plane: Vec<u8>) -> Self {
        let y_stride = width as usize;
        let uv_stride = width.div_ceil(2) as usize * 2;
        Self::new_nv12(
            width,
            height,
            Arc::from(y_plane),
            y_stride,
            Arc::from(uv_plane),
            uv_stride,
        )
    }

    /// Width in luma samples.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in luma samples.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Identity and layout of this immutable frame for renderer upload caches.
    pub(crate) fn key(&self) -> VideoFrameKey {
        VideoFrameKey {
            id: self.id,
            width: self.width,
            height: self.height,
            y_stride: self.y_stride,
            uv_stride: self.uv_stride,
        }
    }
}

/// gpuijs patch: cache identity of one immutable CPU-decoded frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct VideoFrameKey {
    id: u64,
    width: u32,
    height: u32,
    y_stride: usize,
    uv_stride: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct PaintSurface {
    pub order: DrawOrder,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    #[cfg(target_os = "macos")]
    pub image_buffer: core_video::pixel_buffer::CVPixelBuffer,
    /// gpuijs patch: CPU-decoded frames used by non-macOS surface rendering.
    #[cfg(not(target_os = "macos"))]
    pub video_frame: VideoFrame,
}

impl From<PaintSurface> for Primitive {
    fn from(surface: PaintSurface) -> Self {
        Primitive::Surface(surface)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PathId(pub(crate) usize);

/// A line made up of a series of vertices and control points.
#[derive(Clone, Debug)]
pub struct Path<P: Clone + Debug + Default + PartialEq> {
    pub(crate) id: PathId,
    pub(crate) order: DrawOrder,
    pub(crate) bounds: Bounds<P>,
    pub(crate) content_mask: ContentMask<P>,
    pub(crate) vertices: Vec<PathVertex<P>>,
    pub(crate) color: Background,
    start: Point<P>,
    current: Point<P>,
    contour_count: usize,
}

impl Path<Pixels> {
    /// Create a new path with the given starting point.
    pub fn new(start: Point<Pixels>) -> Self {
        Self {
            id: PathId(0),
            order: DrawOrder::default(),
            vertices: Vec::new(),
            start,
            current: start,
            bounds: Bounds {
                origin: start,
                size: Default::default(),
            },
            content_mask: Default::default(),
            color: Default::default(),
            contour_count: 0,
        }
    }

    /// Scale this path by the given factor.
    pub fn scale(&self, factor: f32) -> Path<ScaledPixels> {
        Path {
            id: self.id,
            order: self.order,
            bounds: self.bounds.scale(factor),
            content_mask: self.content_mask.scale(factor),
            vertices: self
                .vertices
                .iter()
                .map(|vertex| vertex.scale(factor))
                .collect(),
            start: self.start.map(|start| start.scale(factor)),
            current: self.current.scale(factor),
            contour_count: self.contour_count,
            color: self.color,
        }
    }

    /// Move the start, current point to the given point.
    pub fn move_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        self.start = to;
        self.current = to;
    }

    /// Draw a straight line from the current point to the given point.
    pub fn line_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }
        self.current = to;
    }

    /// Draw a curve from the current point to the given point, using the given control point.
    pub fn curve_to(&mut self, to: Point<Pixels>, ctrl: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }

        self.push_triangle(
            (self.current, ctrl, to),
            (point(0., 0.), point(0.5, 0.), point(1., 1.)),
        );
        self.current = to;
    }

    /// Push a triangle to the Path.
    pub fn push_triangle(
        &mut self,
        xy: (Point<Pixels>, Point<Pixels>, Point<Pixels>),
        st: (Point<f32>, Point<f32>, Point<f32>),
    ) {
        self.bounds = self
            .bounds
            .union(&Bounds {
                origin: xy.0,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.1,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.2,
                size: Default::default(),
            });

        self.vertices.push(PathVertex {
            xy_position: xy.0,
            st_position: st.0,
            content_mask: Default::default(),
        });
        self.vertices.push(PathVertex {
            xy_position: xy.1,
            st_position: st.1,
            content_mask: Default::default(),
        });
        self.vertices.push(PathVertex {
            xy_position: xy.2,
            st_position: st.2,
            content_mask: Default::default(),
        });
    }
}

impl<T> Path<T>
where
    T: Clone + Debug + Default + PartialEq + PartialOrd + Add<T, Output = T> + Sub<Output = T>,
{
    #[allow(unused)]
    pub(crate) fn clipped_bounds(&self) -> Bounds<T> {
        self.bounds.intersect(&self.content_mask.bounds)
    }
}

impl From<Path<ScaledPixels>> for Primitive {
    fn from(path: Path<ScaledPixels>) -> Self {
        Primitive::Path(path)
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
pub(crate) struct PathVertex<P: Clone + Debug + Default + PartialEq> {
    pub(crate) xy_position: Point<P>,
    pub(crate) st_position: Point<f32>,
    pub(crate) content_mask: ContentMask<P>,
}

impl PathVertex<Pixels> {
    pub fn scale(&self, factor: f32) -> PathVertex<ScaledPixels> {
        PathVertex {
            xy_position: self.xy_position.scale(factor),
            st_position: self.st_position,
            content_mask: self.content_mask.scale(factor),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Radians, px};

    fn scaled_bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds::new(
            point(ScaledPixels(x), ScaledPixels(y)),
            Size {
                width: ScaledPixels(width),
                height: ScaledPixels(height),
            },
        )
    }

    fn transformed_group_effect() -> GroupEffect {
        GroupEffect {
            opacity: 1.0,
            transform: TransformationMatrix::unit().scale(Size {
                width: 2.0,
                height: 2.0,
            }),
            filter: None,
            content_mask: ContentMask {
                bounds: scaled_bounds(0.0, 0.0, 1000.0, 1000.0),
                corner_radii: Corners::default(),
            },
            clip: None,
            mask: None,
            blend: BlendMode::Normal,
            content_bounds: None,
        }
    }

    fn test_quad(bounds: Bounds<ScaledPixels>) -> Quad {
        Quad {
            order: 0,
            border_style: BorderStyle::default(),
            bounds,
            content_mask: ContentMask {
                bounds: scaled_bounds(0.0, 0.0, 1000.0, 1000.0),
                corner_radii: Corners::default(),
            },
            background: Background::default(),
            border_color: Hsla::default(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        }
    }

    fn assert_point_close(actual: Point<Pixels>, expected: Point<Pixels>) {
        assert!(
            (actual.x - expected.x).abs() < px(0.001)
                && (actual.y - expected.y).abs() < px(0.001),
            "expected {expected:?}, got {actual:?}"
        );
    }

    fn assert_round_trip(transform: TransformationMatrix) {
        let inverse = transform.inverse().expect("matrix should be invertible");
        for point in [
            point(px(0.), px(0.)),
            point(px(3.), px(-2.)),
            point(px(-7.5), px(11.25)),
        ] {
            assert_point_close(inverse.apply(transform.apply(point)), point);
            assert_point_close(transform.apply(inverse.apply(point)), point);
        }
        // The inverse of the inverse is the original again.
        let restored = inverse.inverse().expect("inverse should be invertible");
        for i in 0..2 {
            for k in 0..2 {
                assert!(
                    (restored.rotation_scale[i][k] - transform.rotation_scale[i][k]).abs()
                        < 0.001
                );
            }
            assert!((restored.translation[i] - transform.translation[i]).abs() < 0.001);
        }
    }

    #[test]
    fn group_content_bounds_track_painted_primitives() {
        let mut scene = Scene::default();
        let viewport = scaled_bounds(0.0, 0.0, 1000.0, 1000.0);
        scene.push_group(viewport, transformed_group_effect());
        scene.insert_primitive(test_quad(scaled_bounds(20.0, 30.0, 100.0, 40.0)));
        scene.pop_group();

        let expected = scaled_bounds(19.0, 29.0, 102.0, 42.0);
        assert_eq!(scene.groups[0].effect.content_bounds, Some(expected));
        let PaintOperation::StartGroup(_, effect) = &scene.paint_operations[0] else {
            panic!("group start should remain a paint operation");
        };
        assert_eq!(effect.content_bounds, Some(expected));
    }

    #[test]
    fn empty_group_content_bounds_are_empty() {
        let mut scene = Scene::default();
        let viewport = scaled_bounds(0.0, 0.0, 1000.0, 1000.0);
        scene.push_group(viewport, transformed_group_effect());
        scene.pop_group();

        assert_eq!(scene.groups[0].effect.content_bounds, Some(Bounds::default()));
    }

    #[test]
    fn nested_group_content_bounds_fall_back_to_group_bounds() {
        let mut scene = Scene::default();
        let viewport = scaled_bounds(0.0, 0.0, 1000.0, 1000.0);
        scene.push_group(viewport, transformed_group_effect());
        scene.push_group(viewport, transformed_group_effect());
        scene.insert_primitive(test_quad(scaled_bounds(20.0, 30.0, 100.0, 40.0)));
        scene.pop_group();
        scene.pop_group();

        assert_eq!(scene.groups[0].effect.content_bounds, Some(viewport));
    }

    #[test]
    fn inverse_of_unit_is_unit() {
        assert_eq!(
            TransformationMatrix::unit().inverse(),
            Some(TransformationMatrix::unit())
        );
        assert_round_trip(TransformationMatrix::unit());
    }

    #[test]
    fn inverse_of_translation() {
        let transform = TransformationMatrix::unit()
            .translate(point(ScaledPixels(10.), ScaledPixels(-4.)));
        assert_round_trip(transform);
        let inverse = transform.inverse().unwrap();
        assert_eq!(inverse.translation, [-10., 4.]);
        assert_eq!(inverse.rotation_scale, [[1., 0.], [0., 1.]]);
    }

    #[test]
    fn inverse_of_rotation_90_degrees() {
        let transform =
            TransformationMatrix::unit().rotate(Radians(std::f32::consts::FRAC_PI_2));
        assert_round_trip(transform);
        let inverse = transform.inverse().unwrap();
        // Rotating by -90 degrees: (x, y) -> (y, -x).
        assert_point_close(
            inverse.apply(point(px(2.), px(5.))),
            point(px(5.), px(-2.)),
        );
    }

    #[test]
    fn inverse_of_scale() {
        let transform = TransformationMatrix {
            rotation_scale: [[2., 0.], [0., 0.5]],
            translation: [3., -1.],
        };
        assert_round_trip(transform);
        let inverse = transform.inverse().unwrap();
        assert_eq!(inverse.rotation_scale, [[0.5, 0.], [0., 2.]]);
        assert_eq!(inverse.translation, [-1.5, 2.]);
        // A flip is invertible too.
        let flip = TransformationMatrix {
            rotation_scale: [[-1., 0.], [0., 1.]],
            translation: [10., 0.],
        };
        assert_round_trip(flip);
    }

    #[test]
    fn inverse_of_composed_transform() {
        // A composed transform mixing translation, rotation and scale.
        let transform = TransformationMatrix::unit()
            .translate(point(ScaledPixels(4.), ScaledPixels(7.)))
            .rotate(Radians(0.7))
            .scale(Size {
                width: 1.5,
                height: 0.25,
            });
        assert_round_trip(transform);
    }

    #[test]
    fn inverse_of_singular_matrix_is_none() {
        // scale(0) on one or both axes collapses the plane.
        for rotation_scale in [[[0., 0.], [0., 1.]], [[1., 0.], [0., 0.]], [[0., 0.], [0., 0.]]] {
            let transform = TransformationMatrix {
                rotation_scale,
                translation: [5., 5.],
            };
            assert_eq!(transform.inverse(), None);
        }
        // Rows that are multiples of each other are singular however they got there.
        let skew_singular = TransformationMatrix {
            rotation_scale: [[1., 2.], [2., 4.]],
            translation: [0., 0.],
        };
        assert_eq!(skew_singular.inverse(), None);
    }
}

