//! Overlay scrollbars for scroll containers, painted by the host.
//!
//! gpui never paints a thumb or track in the div path: `Style::scrollbar_width` only reserves
//! layout gutter space through Taffy. So the renderer adds this module's canvas as a scroll
//! container's last child (painted after its content) and draws the thumb as a plain quad.
//!
//! The canvas is prepainted under the container's scroll offset, like every child, so its
//! bounds arrive shifted by that offset. `bars` takes the container-frame bounds (the caller
//! subtracts the container's own offset, keeping ancestors') and the thumb never moves with
//! the content. Painting is purely visual: the canvas has no hitbox, so presses and wheel
//! scrolling behave exactly as before, and `scrollbar-width: none` only skips the canvas.
//!
//! The canvas is laid out 0x0 at the container's padding-box corner (see `Root::scrollbar`):
//! a full-size canvas would be counted by gpui as scrollable content plus the padding, so a
//! panel whose content exactly fits would overflow by the padding. Its own bounds carry no
//! frame then; the caller takes the frame from the container's `ScrollHandle` bounds.
//!
//! Chrome fades overlay scrollbars out after about a second idle. That needs a clock, and the
//! host's only frame clock is the `animating` request-animation-frame loop, which rebuilds the
//! whole tree every frame it runs. Keeping that loop alive after every scroll pause (and
//! hiding the affordance in screenshot captures) costs more than it saves here, so thumbs are
//! always visible while the content overflows: thin, translucent, and on top of the content's
//! edge, which is how overlay scrollbars are meant to sit.

use gpui::{
    Bounds, Corners, Hsla, Pixels, Point, ScrollHandle, TransformationMatrix, Window, fill, point,
    px, size,
};

use crate::css::props::ScrollbarWidth;

/// The thumb color when `scrollbar-color` sets none in a light used scheme: a neutral gray
/// translucent enough to read on light content.
pub const DEFAULT_THUMB: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 0.5,
    a: 0.55,
};

/// The same, in a dark used scheme (`color-scheme: dark`, or `light dark` under a dark
/// system): the light counterpart, so a dark subtree's scrollbars don't keep a light thumb.
pub const DARK_THUMB: Hsla = Hsla {
    h: 0.0,
    s: 0.0,
    l: 0.8,
    a: 0.55,
};

/// The thumb color `scrollbar-color: auto` paints for an element's used scheme.
pub fn default_thumb(used_dark: bool) -> Hsla {
    if used_dark { DARK_THUMB } else { DEFAULT_THUMB }
}

/// How far the thumb sits in from the container's edge, so it doesn't hug the border.
const EDGE_INSET: f32 = 2.0;
/// The shortest thumb when the track can also leave enough room to drag.
const MIN_THUMB: f32 = 24.0;
/// Reserve this much travel on long tracks, or half of a short track.
const MIN_THUMB_TRAVEL: f32 = 8.0;

/// The thumb's thickness for a `scrollbar-width` value: `thin` is a slim overlay thumb,
/// `auto` (the initial value) a classic-width one, still painted as an overlay.
pub fn thickness(width: ScrollbarWidth) -> f32 {
    match width {
        ScrollbarWidth::Thin => 6.0,
        _ => 10.0,
    }
}

/// Where a thumb sits along its track: `(position, length)` in px from the track's start, or
/// `None` when there is nothing to scroll. `visible` is the scrollport's size along the axis,
/// `max_offset` how far it can scroll, `offset` how far it has scrolled (all px, `offset`
/// clamped into range).
pub fn thumb(track: f32, visible: f32, max_offset: f32, offset: f32) -> Option<(f32, f32)> {
    if !(track > 0.0 && visible > 0.0 && max_offset > 0.0) {
        return None;
    }
    let max_len = track - MIN_THUMB_TRAVEL.min(track / 2.0);
    let len = (track * visible / (visible + max_offset))
        .max(MIN_THUMB)
        .min(max_len);
    let offset = if offset.is_finite() {
        offset.clamp(0.0, max_offset)
    } else {
        0.0
    };
    Some((offset / max_offset * (track - len), len))
}

/// A flag on the DOM owner's hitbox tag for a native scrollbar thumb. Generated CSS boxes
/// reserve bits 60-62, so use the top bit.
pub const THUMB_HIT: u64 = 1 << 63;

/// One painted piece, with a scroll mapping for draggable thumbs.
pub struct Bar {
    pub bounds: Bounds<Pixels>,
    color: Hsla,
    radius: f32,
    pub thumb: Option<Thumb>,
}

#[derive(Clone, Copy)]
pub struct Thumb {
    vertical: bool,
    scroll_per_pixel: f32,
}

impl Thumb {
    fn new(vertical: bool, max: f32, travel: f32) -> Option<Self> {
        (travel > 0.0).then(|| Self { vertical, scroll_per_pixel: max / travel })
    }

    pub fn start(self, handle: ScrollHandle, position: Point<Pixels>, window: &Window) -> Drag {
        let inverse = window.inverse_transform_at(position);
        let start = inverse.map_or(position, |matrix| matrix.apply(position));
        let offset = handle.offset();
        Drag { thumb: self, handle, inverse, start, offset }
    }
}

pub struct Drag {
    thumb: Thumb,
    handle: ScrollHandle,
    inverse: Option<TransformationMatrix>,
    start: Point<Pixels>,
    offset: Point<Pixels>,
}

impl Drag {
    /// Apply the drag and report whether the content moved.
    pub fn update(&self, position: Point<Pixels>) -> bool {
        let position = self.inverse.map_or(position, |matrix| matrix.apply(position));
        let delta = (position - self.start) * self.thumb.scroll_per_pixel;
        let mut offset = self.handle.offset();
        let before = offset;
        let max = self.handle.max_offset();
        if self.thumb.vertical {
            offset.y = (self.offset.y - delta.y).clamp(-max.height, px(0.0));
        } else {
            offset.x = (self.offset.x - delta.x).clamp(-max.width, px(0.0));
        }
        self.handle.set_offset(offset);
        offset != before
    }
}

/// The padding-box size inside a border box of `size`, `border` being its resolved widths
/// (top, right, bottom, left): the frame the bars are painted in (see the module doc on why
/// the canvas's own 0x0 bounds can't supply it).
pub fn frame_size(size: (f32, f32), border: [f32; 4]) -> (f32, f32) {
    ((size.0 - border[3] - border[1]).max(0.0), (size.1 - border[0] - border[2]).max(0.0))
}

/// How a scroll container's bars paint: the thickness per axis in px (the vertical bar's
/// width, the horizontal bar's height), the thumb's color and corner radius (`None` is half
/// the thickness, a pill) and the track's color, if any. `::-webkit-scrollbar*` overrides feed
/// this; the standard `scrollbar-width`/`scrollbar-color` and the defaults fill its gaps.
pub struct BarStyle {
    pub vertical: f32,
    pub horizontal: f32,
    pub thumb: Hsla,
    pub thumb_radius: Option<f32>,
    pub track: Option<Hsla>,
}

/// The bars to paint for a container whose padding box, in its own (unscrolled) frame, starts
/// at `origin` with `frame` size. The padding box is the scrollport the scroll range is
/// measured against (vendored gpui's `scroll_max` subtracts it), so it is also the visible
/// size a thumb's proportion is taken from. `scroll` is which axes overflow-scroll, and
/// `offset` the scroll position per axis (positive down/right). A track bar comes first on
/// each axis it has a color for, then the thumb; with both axes scrolling each track stops
/// short of the other axis's thumb.
pub fn bars(
    origin: (f32, f32),
    frame: (f32, f32),
    max_offset: (f32, f32),
    offset: (f32, f32),
    scroll: (bool, bool),
    style: &BarStyle,
) -> Vec<Bar> {
    let (w, h) = frame;
    // The thumb also sits `EDGE_INSET` in from the end edge, so it never exceeds the frame on
    // the cross axis either; on a frame smaller than the inset there is no thumb at all.
    let clamp = |t: f32| {
        t.min((w - EDGE_INSET).max(0.0))
            .min((h - EDGE_INSET).max(0.0))
            .max(0.0)
    };
    let (tv, th) = (clamp(style.vertical), clamp(style.horizontal));
    let vertical = scroll.1 && thumb(h, h, max_offset.1, offset.1).is_some();
    let horizontal = scroll.0 && thumb(w, w, max_offset.0, offset.0).is_some();
    // Each track stops short of the other axis's thumb: the corner reservation is the other
    // axis's thickness plus the inset.
    let corner_v = if vertical && horizontal { th + EDGE_INSET } else { 0.0 };
    let corner_h = if vertical && horizontal { tv + EDGE_INSET } else { 0.0 };
    let mut painted = Vec::new();
    let mut bar = |x: f32, y: f32, bw: f32, bh: f32, color, radius, thumb| {
        if bw > 0.0 && bh > 0.0 {
            let bounds = Bounds::new(point(px(origin.0 + x), px(origin.1 + y)), size(px(bw), px(bh)));
            painted.push(Bar { bounds, color, radius, thumb });
        }
    };
    // Reserving the corner can leave a track with nothing in it (a panel barely taller than
    // the corner): that axis simply paints nothing, it must not unwrap a `None` thumb.
    if vertical && let Some((pos, len)) = thumb(h - corner_v, h, max_offset.1, offset.1) {
        let x = w - EDGE_INSET - tv;
        if let Some(track) = style.track {
            bar(x, 0.0, tv, h - corner_v, track, 0.0, None);
        }
        let thumb = Thumb::new(true, max_offset.1, h - corner_v - len);
        bar(x, pos, tv, len, style.thumb, style.thumb_radius.unwrap_or(tv / 2.0), thumb);
    }
    if horizontal && let Some((pos, len)) = thumb(w - corner_h, w, max_offset.0, offset.0) {
        let y = h - EDGE_INSET - th;
        if let Some(track) = style.track {
            bar(0.0, y, w - corner_h, th, track, 0.0, None);
        }
        let thumb = Thumb::new(false, max_offset.0, w - corner_h - len);
        bar(pos, y, len, th, style.thumb, style.thumb_radius.unwrap_or(th / 2.0), thumb);
    }
    painted
}

/// Paints `bars` (see `bars`) as filled, rounded quads.
pub fn paint(bars: &[Bar], window: &mut Window) {
    for &Bar { bounds, color, radius, .. } in bars {
        let quad = fill(bounds, color);
        window.paint_quad(if radius > 0.0 {
            quad.corner_radii(Corners::all(px(radius)))
        } else {
            quad
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stl(t: f32, track: Option<Hsla>) -> BarStyle {
        BarStyle { vertical: t, horizontal: t, thumb: DEFAULT_THUMB, thumb_radius: None, track }
    }

    #[test]
    fn no_overflow_no_thumb() {
        assert_eq!(thumb(200.0, 200.0, 0.0, 0.0), None);
        assert_eq!(thumb(0.0, 200.0, 100.0, 0.0), None);
        assert_eq!(thumb(200.0, 0.0, 100.0, 0.0), None);
        assert_eq!(thumb(200.0, 200.0, -5.0, 0.0), None);
    }

    #[test]
    fn thumb_hit_does_not_overlap_generated_css_ids() {
        use crate::css::{
            Pseudo,
            cascade::{PSEUDO_TEXT, pseudo_id},
        };

        for id in [1, 42, 1 << 40] {
            for kind in [Pseudo::Before, Pseudo::After] {
                let pseudo = pseudo_id(id, kind);
                assert_eq!(pseudo & THUMB_HIT, 0);
                assert_eq!((pseudo | PSEUDO_TEXT) & THUMB_HIT, 0);
            }
        }
    }

    #[test]
    fn thumb_size_and_position_are_proportional() {
        // Half the content visible: thumb half the track, at the ends at both extremes.
        assert_eq!(thumb(200.0, 200.0, 200.0, 0.0), Some((0.0, 100.0)));
        assert_eq!(thumb(200.0, 200.0, 200.0, 100.0), Some((50.0, 100.0)));
        assert_eq!(thumb(200.0, 200.0, 200.0, 200.0), Some((100.0, 100.0)));
        // A quarter visible of a longer scroll.
        assert_eq!(thumb(400.0, 100.0, 300.0, 300.0), Some((300.0, 100.0)));
    }

    #[test]
    fn thumb_is_clamped() {
        // Tons of content: the raw thumb would be under 2px; the minimum keeps it grabbable.
        // (200 * 10 / 10010 = 0.19…, clamped to MIN_THUMB.)
        assert_eq!(thumb(200.0, 10.0, 10_000.0, 0.0), Some((0.0, MIN_THUMB)));
        // Short tracks still leave travel for the thumb to reach both ends.
        assert_eq!(thumb(16.0, 8.0, 800.0, 0.0), Some((0.0, 8.0)));
        assert_eq!(thumb(16.0, 8.0, 800.0, 800.0), Some((8.0, 8.0)));
        // Offsets past either end clamp to the ends.
        assert_eq!(thumb(200.0, 200.0, 200.0, 999.0), Some((100.0, 100.0)));
        assert_eq!(thumb(200.0, 200.0, 200.0, -50.0), Some((0.0, 100.0)));
        assert_eq!(thumb(200.0, 200.0, 200.0, f32::NAN), Some((0.0, 100.0)));
    }

    fn rects(list: &[Bar]) -> Vec<(f32, f32, f32, f32, f32)> {
        list.iter()
            .map(|Bar { bounds: b, radius: r, .. }| {
                (
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height),
                    *r,
                )
            })
            .collect()
    }

    #[test]
    fn bars_sit_on_the_end_edges() {
        // Vertical only: right edge, inset 2px, 6px thick, half the 200px track at scroll 0.
        let list = bars((10.0, 20.0), (100.0, 200.0), (0.0, 200.0), (0.0, 0.0), (true, true), &stl(6.0, None));
        assert_eq!(rects(&list), vec![(102.0, 20.0, 6.0, 100.0, 3.0)]);
        // Scrolled to the bottom, the thumb ends flush with the track end.
        let list = bars((10.0, 20.0), (100.0, 200.0), (0.0, 200.0), (0.0, 200.0), (true, true), &stl(6.0, None));
        assert_eq!(rects(&list), vec![(102.0, 120.0, 6.0, 100.0, 3.0)]);
        // Horizontal only: bottom edge.
        let list = bars((0.0, 0.0), (200.0, 100.0), (200.0, 0.0), (100.0, 0.0), (true, true), &stl(6.0, None));
        assert_eq!(rects(&list), vec![(50.0, 92.0, 100.0, 6.0, 3.0)]);
        // An axis that doesn't scroll paints nothing, overflowing or not.
        let list = bars((0.0, 0.0), (200.0, 100.0), (200.0, 200.0), (0.0, 0.0), (false, true), &stl(6.0, None));
        assert!(rects(&list).iter().all(|&(_, _, w, _, _)| w == 6.0));
    }

    #[test]
    fn bars_shorten_at_the_corner_and_paint_tracks_only_when_colored() {
        let track = Hsla { h: 0.0, s: 0.0, l: 0.9, a: 1.0 };
        // Both axes: each track stops 8px (6 thumb + 2 inset) short of the corner.
        let list = bars((0.0, 0.0), (200.0, 200.0), (200.0, 200.0), (0.0, 0.0), (true, true), &stl(6.0, Some(track)));
        assert_eq!(
            rects(&list),
            vec![
                (192.0, 0.0, 6.0, 192.0, 0.0),   // vertical track
                (192.0, 0.0, 6.0, 96.0, 3.0),    // vertical thumb: half of 192
                (0.0, 192.0, 192.0, 6.0, 0.0),   // horizontal track
                (0.0, 192.0, 96.0, 6.0, 3.0),    // horizontal thumb
            ]
        );
        assert_eq!(list[0].color, track);
        assert_eq!(list[1].color, DEFAULT_THUMB);
        // No track color: thumbs only.
        let list = bars((0.0, 0.0), (200.0, 200.0), (200.0, 200.0), (0.0, 0.0), (true, true), &stl(6.0, None));
        assert_eq!(rects(&list).len(), 2);
    }

    #[test]
    fn narrow_panels_with_both_axes_never_panic_and_stay_in_frame() {
        // Zero-size, and panels too small for a thumb plus its inset on an axis: nothing.
        for frame in [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (6.0, 6.0), (2.0, 2.0), (10.0, 10.0)] {
            let list = bars((0.0, 0.0), frame, (200.0, 200.0), (0.0, 0.0), (true, true), &stl(10.0, Some(DEFAULT_THUMB)));
            assert!(list.is_empty(), "{frame:?} -> {:?}", rects(&list));
        }
        // A track exactly eaten by the corner reservation paints only the other axis:
        // 4px wide at 6px thickness leaves a 2px thumb, corner 4px, no horizontal track.
        let list = bars((0.0, 0.0), (4.0, 100.0), (200.0, 200.0), (0.0, 0.0), (true, true), &stl(6.0, None));
        assert_eq!(rects(&list), vec![(0.0, 0.0, 2.0, 32.0, 1.0)]);
        // Symmetrically for height.
        let list = bars((0.0, 0.0), (100.0, 4.0), (200.0, 200.0), (0.0, 0.0), (true, true), &stl(6.0, None));
        assert_eq!(rects(&list), vec![(0.0, 0.0, 32.0, 2.0, 1.0)]);
        // 20px square, 6px thumbs: the shortened 12px tracks reserve half for travel.
        let list = bars((0.0, 0.0), (20.0, 20.0), (200.0, 200.0), (0.0, 0.0), (true, true), &stl(6.0, None));
        assert_eq!(rects(&list), vec![(12.0, 0.0, 6.0, 6.0, 3.0), (0.0, 12.0, 6.0, 6.0, 3.0)]);
        assert!(list.iter().all(|bar| bar.thumb.is_some()));
        // Every small frame in both axes: bars, if any, lie inside the frame.
        for w in [0.0, 1.0, 2.0, 4.0, 7.0, 8.0, 20.0, 200.0] {
            for h in [0.0, 1.0, 2.0, 4.0, 7.0, 8.0, 20.0, 200.0] {
                let list = bars((3.0, 5.0), (w, h), (200.0, 200.0), (50.0, 50.0), (true, true), &stl(6.0, Some(DEFAULT_THUMB)));
                for &(x, y, bw, bh, _) in &rects(&list) {
                    assert!(
                        x >= 3.0 && y >= 5.0 && x + bw <= 3.0 + w && y + bh <= 5.0 + h,
                        "{w}x{h}: x={x} y={y} w={bw} h={bh}"
                    );
                }
            }
        }
        // Degenerate sizes from a 0x0 canvas frame or a shrunk window: no bars, no panic.
        for frame in [(f32::NAN, 100.0), (100.0, f32::NAN), (-10.0, 100.0)] {
            assert!(bars((0.0, 0.0), frame, (200.0, 200.0), (0.0, 0.0), (true, true), &stl(6.0, None)).is_empty(), "{frame:?}");
        }
    }

    #[test]
    fn frame_size_is_the_padding_box_inside_the_border_box() {
        // (top, right, bottom, left) borders: 100 - 4 - 2 wide, 50 - 1 - 3 tall.
        assert_eq!(frame_size((100.0, 50.0), [1.0, 2.0, 3.0, 4.0]), (94.0, 46.0));
        assert_eq!(frame_size((100.0, 50.0), [0.0; 4]), (100.0, 50.0));
        // Borders wider than the box clamp to an empty frame, never negative.
        assert_eq!(frame_size((5.0, 5.0), [4.0, 4.0, 4.0, 4.0]), (0.0, 0.0));
    }

    #[test]
    fn default_thumb_follows_the_used_scheme() {
        assert_eq!(default_thumb(false), DEFAULT_THUMB);
        assert_eq!(default_thumb(true), DARK_THUMB);
        // The dark thumb is the lighter gray, readable on dark content.
        assert!(DARK_THUMB.l > DEFAULT_THUMB.l);
        assert_eq!(DARK_THUMB.a, DEFAULT_THUMB.a);
    }

    #[test]
    fn thickness_follows_scrollbar_width() {
        assert_eq!(thickness(ScrollbarWidth::Thin), 6.0);
        assert_eq!(thickness(ScrollbarWidth::Auto), 10.0);
    }
}
