//! `background-image` gradient layers that the element's own `Fill` can't draw: painted under its
//! content, bottom layer first, each sized, placed and tiled over the box as CSS does, with px
//! stops and repeating gradients resolved against the tile's gradient line.

use gpui::{
    Background, Bounds, ContentMask, Corners, Hsla, LinearColorStop, Pixels, Size, Window,
    conic_gradient, fill, linear_color_stop, linear_gradient_stops, point, px, radial_gradient,
    size,
};

use crate::css::props::{BgLayer, BgShape, Lp, RadialSize, fill_positions};

/// Bound draw work per layer without counting the offscreen area of a large element.
const MAX_VISIBLE_TILES: usize = 8_192;

fn resolve(l: Lp, of: f32) -> f32 {
    match l {
        Lp::Px(p) => p,
        Lp::Fraction(f) => f * of,
    }
}

/// Compact range: even a massive background only allocates the visible paint work.
#[derive(Clone, Copy, Default)]
struct VisibleTiles {
    first: f64,
    step: f64,
    count: usize,
}

impl VisibleTiles {
    fn origins(self) -> impl Iterator<Item = Pixels> {
        (0..self.count).map(move |i| px((self.first + i as f64 * self.step) as f32))
    }
}

fn visible_tiles(room: Pixels, tile: Pixels, at: Lp, repeat: bool, from: Pixels, to: Pixels) -> VisibleTiles {
    let (room, step, from, to) = (f64::from(f32::from(room)), f64::from(f32::from(tile)),
        f64::from(f32::from(from)), f64::from(f32::from(to)));
    if ![room, step, from, to].iter().all(|v| v.is_finite()) || step <= 0.0 || to <= from {
        return VisibleTiles::default();
    }
    let anchor = match at {
        Lp::Px(p) => f64::from(p),
        Lp::Fraction(f) => (room - step) * f64::from(f),
    };
    if !anchor.is_finite() {
        return VisibleTiles::default();
    }
    if !repeat {
        return VisibleTiles { first: anchor, step, count: usize::from(anchor < to && anchor + step > from) };
    }
    // Anchor to the positioning box, not the clip. Panning can change the first visible tile,
    // but never the lattice. Include partially visible tiles at both edges.
    let first = from - (from - anchor.rem_euclid(step)).rem_euclid(step);
    let count = ((to - first) / step).ceil() as usize;
    VisibleTiles { first, step, count }
}

/// The stops as gpui takes them: positions as fractions of `line` px, and a repeating gradient's
/// period. Fully transparent stops take their neighbors' color, so straight-alpha interpolation
/// fades the way premultiplied CSS does instead of through gray.
fn stops(layer: &BgLayer, line: f32) -> (Vec<LinearColorStop>, f32) {
    let mut at: Vec<Option<f32>> = layer
        .stops
        .iter()
        .map(|s| {
            s.1.map(|p| match p {
                Lp::Px(p) => p / line.max(1e-3),
                Lp::Fraction(f) => f,
            })
        })
        .collect();
    if at.len() == 1 {
        at.push(None);
    }
    fill_positions(&mut at);
    let color = |i: usize| layer.stops[i.min(layer.stops.len() - 1)].0;
    let mut out = Vec::new();
    for (i, at) in at.iter().enumerate() {
        let (c, at) = (color(i), at.unwrap_or(0.0));
        if c.a > 0.0 {
            out.push(linear_color_stop(c, at));
            continue;
        }
        let clear = |n: Hsla| Hsla { a: 0.0, ..n };
        if i > 0 {
            out.push(linear_color_stop(clear(color(i - 1)), at));
        }
        if i + 1 < layer.stops.len() {
            out.push(linear_color_stop(clear(color(i + 1)), at));
        }
        if out.is_empty() {
            out.push(linear_color_stop(c, at));
        }
    }
    let (first, last) = (out[0].percentage, out[out.len() - 1].percentage);
    let period = last - first;
    if !layer.repeating || period <= 1e-4 {
        return (out, 0.0);
    }
    // shortcut: the pattern starts at the first stop's position, taken as 0.
    for s in &mut out {
        s.percentage = (s.percentage - first) / period;
    }
    (out, period)
}

/// The quad to paint over a `tile` and its gradient (the tile clips it).
pub fn quad(layer: &BgLayer, tile: Bounds<Pixels>) -> (Bounds<Pixels>, Background) {
    let (w, h) = (f32::from(tile.size.width), f32::from(tile.size.height));
    let center = |c: [Lp; 2]| (resolve(c[0], w), resolve(c[1], h));
    let around = |(cx, cy): (f32, f32), (hx, hy): (f32, f32)| {
        Bounds::new(tile.origin + point(px(cx - hx), px(cy - hy)), size(px(2.0 * hx), px(2.0 * hy)))
    };
    match layer.shape {
        BgShape::Solid(color) => (tile, color.into()),
        BgShape::Linear(angle) => {
            let a = angle.to_radians();
            let line = (w * a.sin()).abs() + (h * a.cos()).abs();
            let (stops, period) = stops(layer, line);
            (tile, linear_gradient_stops(angle, &stops).repeating(period).color_space(layer.space))
        }
        BgShape::Radial { circle, center: c, size: extent } => {
            let (cx, cy) = center(c);
            let (sx, sy) = ((cx).min(w - cx), (cy).min(h - cy));
            let (fx, fy) = ((cx).max(w - cx), (cy).max(h - cy));
            let (rx, ry) = match (extent, circle) {
                (RadialSize::Radii([x, y]), false) => (resolve(x, w), resolve(y, h)),
                (RadialSize::Radii([r, _]), true) => (resolve(r, w), resolve(r, w)),
                (RadialSize::ClosestSide, false) => (sx, sy),
                (RadialSize::FarthestSide, false) => (fx, fy),
                (RadialSize::ClosestCorner, false) => (sx * 2f32.sqrt(), sy * 2f32.sqrt()),
                (RadialSize::FarthestCorner, false) => (fx * 2f32.sqrt(), fy * 2f32.sqrt()),
                (RadialSize::ClosestSide, true) => (sx.min(sy), sx.min(sy)),
                (RadialSize::FarthestSide, true) => (fx.max(fy), fx.max(fy)),
                (RadialSize::ClosestCorner, true) => (sx.hypot(sy), sx.hypot(sy)),
                (RadialSize::FarthestCorner, true) => (fx.hypot(fy), fx.hypot(fy)),
            };
            let (rx, ry) = (rx.max(1e-3), ry.max(1e-3));
            let (stops, period) = stops(layer, rx);
            // gpui's radial gradient reaches t = 1 at its quad's half size × √2 (an ellipse) or at
            // the length of the half size (a circle): a quad that puts that on the radii.
            let half = (rx / 2f32.sqrt(), ry / 2f32.sqrt());
            (around((cx, cy), half), radial_gradient(circle, &stops).repeating(period).color_space(layer.space))
        }
        BgShape::Conic { from, center: c } => {
            let (cx, cy) = center(c);
            let half = (cx.max(w - cx), cy.max(h - cy));
            let (stops, period) = stops(layer, 1.0);
            (around((cx, cy), half), conic_gradient(from, &stops).repeating(period).color_space(layer.space))
        }
    }
}

/// A repeated hard stop against transparent paints a stripe. Merge adjacent tiles
/// along the stripe so large grids don't shade two full transparent layers per frame.
fn stripe(layer: &BgLayer, tile: Size<Pixels>) -> Option<(bool, Pixels, Hsla)> {
    let BgShape::Linear(angle) = layer.shape else { return None };
    let [(color, Some(start)), (clear, Some(end))] = layer.stops.as_slice() else { return None };
    if layer.repeating || start != end || clear.a != 0.0 {
        return None;
    }
    let (vertical, span) = match angle {
        90.0 if layer.repeat[1] => (true, tile.width),
        180.0 if layer.repeat[0] => (false, tile.height),
        _ => return None,
    };
    let thickness = px(resolve(*start, span.into()));
    (thickness > px(0.) && thickness <= span).then_some((vertical, thickness, *color))
}

/// Paints `layers` (top first) over `bounds`; a layer filling it once takes its corner radii.
// shortcut: tiles of a smaller layer ignore the corner radii; the box clips them square.
pub fn paint(
    layers: &[BgLayer],
    bounds: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    radii: Corners<Pixels>,
    window: &mut Window,
) {
    let Size { width, height } = bounds.size;
    let (w, h) = (f32::from(width), f32::from(height));
    window.with_content_mask(Some(ContentMask { bounds: clip, ..Default::default() }), |window| {
        let visible = window.content_mask().bounds;
        if visible.size.width <= px(0.0) || visible.size.height <= px(0.0) {
            return;
        }
        let from = visible.origin - bounds.origin;
        let to = visible.bottom_right() - bounds.origin;
        for layer in layers.iter().rev() {
            let tw = layer.size[0].map_or(w, |s| resolve(s, w));
            let th = layer.size[1].map_or(h, |s| resolve(s, h));
            if tw < 0.5 || th < 0.5 {
                continue;
            }
            let tile_size = size(px(tw), px(th));
            let xs = visible_tiles(width, tile_size.width, layer.at[0], layer.repeat[0], from.x, to.x);
            let ys = visible_tiles(height, tile_size.height, layer.at[1], layer.repeat[1], from.y, to.y);
            if xs.count == 0 || ys.count == 0 {
                continue;
            }
            if (xs.count > 1 || ys.count > 1)
                && let Some((vertical, thickness, color)) = stripe(layer, tile_size)
            {
                let axis = if vertical { xs } else { ys };
                if axis.count <= MAX_VISIBLE_TILES {
                    for offset in axis.origins() {
                        let band = if vertical {
                            Bounds::new(point(bounds.origin.x + offset, visible.origin.y), size(thickness, visible.size.height))
                        } else {
                            Bounds::new(point(visible.origin.x, bounds.origin.y + offset), size(visible.size.width, thickness))
                        };
                        window.paint_quad(fill(band, color));
                    }
                    continue;
                }
            }
            if xs.count.saturating_mul(ys.count) > MAX_VISIBLE_TILES {
                crate::css::warn_once("background gradient layers over 8192 visible tiles are not drawn");
                continue;
            }

            // Resolve stops and shape once: every tile has identical local gradient geometry.
            let local_tile = Bounds::new(point(px(0.0), px(0.0)), tile_size);
            let (local_quad, background) = quad(layer, local_tile);
            let whole = xs.count == 1 && ys.count == 1 && xs.first == 0.0 && ys.first == 0.0
                && tw == w && th == h && local_quad == local_tile;
            for x in xs.origins() {
                for y in ys.origins() {
                    let origin = bounds.origin + point(x, y);
                    let tile = Bounds::new(origin, tile_size);
                    let quad = fill(Bounds::new(origin + local_quad.origin, local_quad.size), background);
                    window.with_content_mask(Some(ContentMask { bounds: tile, ..Default::default() }), |window| {
                        window.paint_quad(if whole { quad.corner_radii(radii) } else { quad });
                    });
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origins(room: f32, tile: f32, at: Lp, repeat: bool, from: f32, to: f32) -> Vec<f32> {
        visible_tiles(px(room), px(tile), at, repeat, px(from), px(to))
            .origins().map(f32::from).collect()
    }

    #[test]
    fn repeated_tiles_include_partial_edges_but_not_edge_touching_neighbors() {
        assert_eq!(origins(100.0, 30.0, Lp::Px(10.0), true, 0.0, 100.0), vec![-20.0, 10.0, 40.0, 70.0]);
        assert_eq!(origins(60.0, 30.0, Lp::Px(0.0), true, 30.0, 60.0), vec![30.0]);
        assert_eq!(origins(60.0, 30.0, Lp::Px(0.0), true, 29.0, 31.0), vec![0.0, 30.0]);
        // Painting and positioning boxes need not coincide.
        assert_eq!(origins(60.0, 30.0, Lp::Px(0.0), true, -4.0, 64.0), vec![-30.0, 0.0, 30.0, 60.0]);
    }

    #[test]
    fn panning_does_not_reanchor_a_large_fractionally_positioned_background() {
        let at = Lp::Fraction(0.5);
        assert_eq!(origins(1000.0, 12.0, at, true, 457.0, 489.0), vec![446.0, 458.0, 470.0, 482.0]);
        assert_eq!(origins(1000.0, 12.0, at, true, 475.0, 504.0), vec![470.0, 482.0, 494.0]);
        assert_eq!(origins(100.0, 12.5, Lp::Px(1.25), true, 15.0, 26.0), vec![13.75]);
    }

    #[test]
    fn nonrepeating_tiles_keep_their_original_position_and_are_culled_when_offscreen() {
        assert_eq!(origins(100.0, 30.0, Lp::Fraction(1.0), false, 80.0, 85.0), vec![70.0]);
        assert!(origins(100.0, 30.0, Lp::Fraction(1.0), false, 0.0, 70.0).is_empty());
        assert!(origins(100.0, 30.0, Lp::Px(0.0), false, 30.0, 80.0).is_empty());
        assert!(origins(100.0, 30.0, Lp::Px(0.0), true, 30.0, 30.0).is_empty());
        assert!(origins(100.0, f32::NAN, Lp::Px(0.0), true, 0.0, 30.0).is_empty());
    }

    #[test]
    fn visible_budget_covers_a_thousand_pixel_dot_grid_without_unbounded_allocation() {
        let axis = |room, tile, from, to| visible_tiles(px(room), px(tile), Lp::Px(0.0), true, px(from), px(to));
        let full = axis(1000.0, 12.0, 0.0, 1000.0).count;
        assert_eq!(full * full, 7_056);
        assert!(full * full <= MAX_VISIBLE_TILES);

        let clipped = axis(4_000_000.0, 12.0, 3_000_000.0, 3_000_240.0).count;
        assert_eq!(clipped, 20);
        let dense = axis(4_000_000.0, 1.0, 0.0, 4_000_000.0).count;
        assert!(dense.saturating_mul(dense) > MAX_VISIBLE_TILES);
    }

    fn layer(shape: BgShape, stops: Vec<(Hsla, Option<Lp>)>, repeating: bool) -> BgLayer {
        BgLayer { shape, stops, repeating, size: [None, None], at: [Lp::Px(0.0); 2], repeat: [true; 2], space: gpui::ColorSpace::Srgb }
    }

    #[test]
    fn only_hard_transparent_edges_merge_across_repeated_tiles() {
        let tile = size(px(24.), px(16.));
        let color = gpui::black();
        let mut grid = layer(
            BgShape::Linear(90.),
            vec![(color, Some(Lp::Px(1.))), (gpui::transparent_black(), Some(Lp::Px(1.)))],
            false,
        );
        assert_eq!(stripe(&grid, tile), Some((true, px(1.), color)));
        grid.repeat[1] = false;
        assert_eq!(stripe(&grid, tile), None);
        grid.shape = BgShape::Linear(180.);
        assert_eq!(stripe(&grid, tile), Some((false, px(1.), color)));
        grid.stops[1].1 = Some(Lp::Px(2.));
        assert_eq!(stripe(&grid, tile), None);
    }

    #[test]
    fn px_stops_and_repeats_resolve_against_the_line() {
        let (black, white) = (gpui::black(), gpui::white());
        let stripes = layer(
            BgShape::Linear(90.0),
            vec![(black, Some(Lp::Px(0.0))), (black, Some(Lp::Px(5.0))), (white, Some(Lp::Px(5.0))), (white, Some(Lp::Px(10.0)))],
            true,
        );
        let (s, period) = stops(&stripes, 100.0);
        assert!((period - 0.1).abs() < 1e-6, "{period}");
        let at: Vec<f32> = s.iter().map(|s| s.percentage).collect();
        assert_eq!(at, vec![0.0, 0.5, 0.5, 1.0]);
    }

    #[test]
    fn a_transparent_stop_fades_the_neighbor_color() {
        let blue = gpui::blue();
        let dot = layer(BgShape::Linear(0.0), vec![(blue, Some(Lp::Px(2.0))), (gpui::transparent_black(), Some(Lp::Px(3.0)))], false);
        let (s, _) = stops(&dot, 10.0);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].color, Hsla { a: 0.0, ..blue });
        assert!((s[1].percentage - 0.3).abs() < 1e-6);
    }

    #[test]
    fn a_radial_gradient_off_center_reaches_the_farthest_corner() {
        let tile = Bounds::new(point(px(0.0), px(0.0)), size(px(100.0), px(50.0)));
        let l = layer(
            BgShape::Radial { circle: true, center: [Lp::Px(0.0), Lp::Px(0.0)], size: RadialSize::FarthestCorner },
            vec![(gpui::black(), None), (gpui::white(), None)],
            false,
        );
        let (at, _) = quad(&l, tile);
        // A circle about the top left corner reaching the bottom right one: gpui puts t = 1 at
        // the length of the half size.
        let half = f32::from(at.size.width) / 2.0;
        assert!((half * 2f32.sqrt() - 100f32.hypot(50.0)).abs() < 1e-3);
        assert_eq!(at.center(), point(px(0.0), px(0.0)));
    }
}
