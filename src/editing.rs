//! Editable content (`contenteditable`). JS owns the text and the selection
//! (js/src/dom/editing.ts); the host draws the caret and the selected text over the paragraphs that
//! show them, maps the pointer and vertical caret moves to (node, offset) points, and takes typed
//! and composed text through gpui's input handler (`Root`'s `EntityInputHandler`). Offsets are
//! UTF-16 code units, as DOM offsets count.

use std::ops::Range;
use std::rc::Rc;

use gpui::{Bounds, Hsla, Pixels, Point, TextLayout, Window, fill, point, px, rgb, size};
use serde::Deserialize;

/// The selection in the focused editing host, as JS last sent it: the caret (the selection's
/// focus) as a point in a text node or before a `<br>`, and the selected text as
/// (text node, start, end). `host` is `None` while no editing host has focus.
#[derive(Deserialize, Debug, Default, Clone, PartialEq)]
pub struct Selection {
    #[serde(default)]
    pub host: Option<u64>,
    #[serde(default)]
    pub caret: Option<(u64, usize)>,
    #[serde(default)]
    pub ranges: Vec<(u64, usize, usize)>,
}

/// Where one node's text landed in a paragraph: `bytes[i]` is the paragraph byte at the node's
/// UTF-16 offset `i` (collapsed whitespace shares one). A `<br>` has one, before its line break.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub node: u64,
    /// UTF-16 offset of the first entry in `bytes` (zero for a whole text node).
    pub start: usize,
    pub bytes: Vec<usize>,
}

impl Segment {
    pub fn byte(&self, offset: usize) -> usize {
        self.bytes[offset.saturating_sub(self.start).min(self.bytes.len() - 1)]
    }
}

/// A byte range against `text`, clamped to its length and rounded outward to char boundaries:
/// the start down, the end up, so a partly covered char counts as covered. A range made against
/// older, longer (or differently encoded) text collapses to the end instead of slicing the new
/// text mid-char; a reversed range names the same span as its swap. Everything that splits or
/// paints by a stored range goes through here.
///
/// A collapsed range (a caret) alone is the exception: rounding it outward would invent a
/// selection over the char it lands in (and the next edit would replace text nobody selected),
/// so it stays collapsed, snapped down to a char boundary like `clamp_offset_to_text`.
pub fn clamp_range_to_text(text: &str, range: Range<usize>) -> Range<usize> {
    if range.start == range.end {
        let at = clamp_offset_to_text(text, range.start);
        return at..at;
    }
    let len = text.len();
    let (a, b) = (range.start.min(len), range.end.min(len));
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    floor_char_boundary(text, lo)..ceil_char_boundary(text, hi)
}

/// One offset against `text`: clamped to its length and rounded down to a char boundary (a
/// caret inside a char sits before it).
pub fn clamp_offset_to_text(text: &str, offset: usize) -> usize {
    floor_char_boundary(text, offset)
}

fn floor_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn ceil_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset += 1;
    }
    offset
}

/// A paragraph inside an editing host, as laid out in the last frame.
pub struct Para {
    pub host: u64,
    pub layout: TextLayout,
    pub segments: Rc<Vec<Segment>>,
}

/// The paragraph byte of a (node, offset) point, if the node shows in it.
pub fn byte_at(segments: &[Segment], node: u64, offset: usize) -> Option<usize> {
    segments.iter().find(|s| s.node == node).map(|s| s.byte(offset))
}

/// The (node, offset) point at a paragraph byte. At a boundary it's the end of the node before,
/// so typing there continues that text (its bold, its link), as in a browser.
pub fn point_at(segments: &[Segment], byte: usize) -> Option<(u64, usize)> {
    let s = segments
        .iter()
        .find(|s| s.bytes.last().is_some_and(|&end| byte <= end))
        .or_else(|| segments.last())?;
    let offset = s.bytes.iter().position(|&b| b >= byte).unwrap_or(s.bytes.len() - 1);
    Some((s.node, s.start + offset))
}

/// What one paragraph shows of the selection.
#[derive(Clone, Default)]
pub struct Marks {
    pub caret: Option<usize>,
    pub ranges: Vec<Range<usize>>,
    pub caret_color: Option<Hsla>,
    /// The host's `::selection` (text color, background); the background is painted here,
    /// the text color is applied to the paragraph's runs by the renderer.
    pub selection: Option<(Option<Hsla>, Option<Hsla>)>,
}

impl Selection {
    /// The caret and selected bytes in a paragraph of `host`; empty for the others.
    pub fn marks(&self, host: u64, segments: &[Segment]) -> Marks {
        if self.host != Some(host) {
            return Marks::default();
        }
        let ranges = self
            .ranges
            .iter()
            .filter_map(|&(node, a, b)| {
                let s = segments.iter().find(|s| s.node == node)?;
                Some(s.byte(a)..s.byte(b)).filter(|r| !r.is_empty())
            })
            .collect();
        let caret = self.caret.and_then(|(node, offset)| byte_at(segments, node, offset));
        Marks { caret, ranges, caret_color: None, selection: None }
    }
}

/// macOS's highlight for selected text in the focused window.
const SELECTION: u32 = 0xb4d5fe;

/// Paints a paragraph's marks: called before the text paints, so they sit under it.
// shortcut: the caret doesn't blink; blink it on a timer if a steady caret reads as a glitch.
pub fn paint(layout: &TextLayout, marks: &Marks, window: &mut Window) {
    if !layout.is_placed() || (marks.caret.is_none() && marks.ranges.is_empty()) {
        return;
    }
    let bounds = layout.bounds();
    let line = layout.line_height();
    let len = layout.len();
    let highlight: Hsla = marks.selection.and_then(|s| s.1).unwrap_or_else(|| rgb(SELECTION).into());
    for r in &marks.ranges {
        let (Some(a), Some(b)) = (
            layout.position_for_index(r.start.min(len)),
            layout.position_for_index(r.end.min(len)),
        ) else {
            continue;
        };
        // One band per line, to the right edge on all but the last.
        let (mut x, mut y) = (a.x, a.y);
        while y + px(0.5) < b.y {
            window.paint_quad(fill(Bounds::from_corners(point(x, y), point(bounds.right(), y + line)), highlight));
            (x, y) = (bounds.left(), y + line);
        }
        window.paint_quad(fill(Bounds::from_corners(point(x, y), point(b.x, y + line)), highlight));
    }
    if let Some(at) = marks.caret.and_then(|i| layout.position_for_index(i.min(len))) {
        let color = marks.caret_color.unwrap_or(gpui::black());
        window.paint_quad(fill(Bounds::new(at, size(px(1.5), line)), color));
    }
}

/// The caret's box in window coordinates: where the IME's candidate window goes.
pub fn caret_bounds(paras: &[Para], caret: (u64, usize)) -> Option<Bounds<Pixels>> {
    let (para, byte) = find(paras, caret)?;
    let at = para.layout.position_for_index(byte.min(para.layout.len()))?;
    Some(Bounds::new(at, size(px(1.), para.layout.line_height())))
}

fn find(paras: &[Para], (node, offset): (u64, usize)) -> Option<(&Para, usize)> {
    paras
        .iter()
        .filter(|p| p.layout.is_placed())
        .find_map(|p| Some((p, byte_at(&p.segments, node, offset)?)))
}

// How far `at` is from a paragraph: rows first, so the one beside the pointer wins over one below.
fn distance(bounds: Bounds<Pixels>, at: Point<Pixels>) -> f32 {
    let dy = (bounds.top() - at.y).max(at.y - bounds.bottom()).max(px(0.));
    let dx = (bounds.left() - at.x).max(at.x - bounds.right()).max(px(0.));
    f32::from(dy) * 1000. + f32::from(dx)
}

fn index_at(layout: &TextLayout, at: Point<Pixels>) -> usize {
    let b = layout.bounds();
    let inside = point(at.x.clamp(b.left(), b.right()), at.y.clamp(b.top(), b.bottom() - px(1.)));
    layout.closest_index_for_position(inside).unwrap_or_else(|i| i)
}

/// The point under the pointer in `host`'s paragraphs, or in the one nearest it.
pub fn hit(paras: &[Para], host: u64, at: Point<Pixels>) -> Option<(u64, usize)> {
    let para = paras
        .iter()
        .filter(|p| p.host == host && p.layout.is_placed())
        .min_by(|a, b| distance(a.layout.bounds(), at).total_cmp(&distance(b.layout.bounds(), at)))?;
    point_at(&para.segments, index_at(&para.layout, at))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineMove {
    Up,
    Down,
    Start,
    End,
}

/// Where the caret goes a line up or down (keeping its x), or to its line's start or end.
/// The returned x is the horizontal position vertical travel keeps: the caret's own x on the
/// first move, then that same goal across short lines until another edit or movement resets it.
pub fn line_target(paras: &[Para], host: u64, caret: (u64, usize), mv: LineMove, goal_x: Option<Pixels>) -> Option<((u64, usize), Pixels)> {
    let (para, byte) = find(paras, caret)?;
    let layout = &para.layout;
    let at = layout.position_for_index(byte.min(layout.len()))?;
    let x = goal_x.unwrap_or(at.x);
    let (line, bounds) = (layout.line_height(), layout.bounds());
    let mid = at.y + line / 2.;
    let target = match mv {
        LineMove::Start => point_at(&para.segments, index_at(layout, point(bounds.left() - px(1.), mid))),
        LineMove::End => point_at(&para.segments, index_at(layout, point(bounds.right() + px(1.), mid))),
        LineMove::Up | LineMove::Down => {
            let y = if mv == LineMove::Up { mid - line } else { mid + line };
            if y > bounds.top() && y < bounds.bottom() {
                point_at(&para.segments, index_at(layout, point(x, y)))
            } else {
                // Off this paragraph: the nearest one of the host's that way, at its closest line.
                let up = mv == LineMove::Up;
                let next = paras
                    .iter()
                    .filter(|p| p.host == host && p.layout.is_placed())
                    .map(|p| (p, p.layout.bounds()))
                    .filter(|(_, b)| if up { b.bottom() <= bounds.top() + px(0.5) } else { b.top() >= bounds.bottom() - px(0.5) })
                    .min_by(|(_, a), (_, b)| {
                        let gap = |b: &Bounds<Pixels>| if up { bounds.top() - b.bottom() } else { b.top() - bounds.bottom() };
                        f32::from(gap(a)).total_cmp(&f32::from(gap(b)))
                    });
                match next {
                    Some((p, b)) => {
                        let y = if up { b.bottom() - line / 2. } else { b.top() + line / 2. };
                        point_at(&p.segments, index_at(&p.layout, point(x, y)))
                    }
                    // Past the first or last line: its start or end, as browsers go.
                    None => point_at(&para.segments, if up { 0 } else { layout.len() }),
                }
            }
        }
    };
    Some((target?, x))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(node: u64, bytes: &[usize]) -> Segment {
        Segment { node, start: 0, bytes: bytes.to_vec() }
    }

    #[test]
    fn points_map_to_bytes_and_back() {
        // "ab" then "cd" (bold, say), then a line break before "e".
        let segments = [seg(1, &[0, 1, 2]), seg(2, &[2, 3, 4]), seg(3, &[4]), seg(4, &[5, 6])];
        assert_eq!(byte_at(&segments, 2, 1), Some(3));
        assert_eq!(byte_at(&segments, 2, 9), Some(4), "past the end is the end");
        assert_eq!(byte_at(&segments, 9, 0), None);
        // A boundary belongs to the text before it.
        assert_eq!(point_at(&segments, 2), Some((1, 2)));
        assert_eq!(point_at(&segments, 3), Some((2, 1)));
        assert_eq!(point_at(&segments, 6), Some((4, 1)));
        assert_eq!(point_at(&segments, 99), Some((4, 1)));
    }

    #[test]
    fn ranges_clamp_to_the_text_and_its_char_boundaries() {
        // á: bytes 0..2, é: 2..4, 😀: 4..8.
        let text = "áé😀";
        assert_eq!(clamp_range_to_text(text, 1..3), 0..4);
        assert_eq!(clamp_range_to_text(text, 3..5), 2..8);
        assert_eq!(clamp_range_to_text(text, 5..99), 4..8);
        assert_eq!(clamp_range_to_text(text, 99..99), 8..8);
        assert_eq!(clamp_range_to_text(text, 5..2), 2..8, "reversed names the same span");
        assert_eq!(clamp_range_to_text("", 3..5), 0..0);
        assert_eq!(clamp_offset_to_text(text, 3), 2);
        assert_eq!(clamp_offset_to_text(text, 99), 8);
        // A collapsed caret inside a char snaps down to its start and stays collapsed; only
        // offsets the old text made mid-char in the new one are affected.
        assert_eq!(clamp_range_to_text(text, 1..1), 0..0);
        assert_eq!(clamp_range_to_text(text, 3..3), 2..2);
        assert_eq!(clamp_range_to_text(text, 6..6), 4..4);
        assert_eq!(clamp_range_to_text(text, 2..2), 2..2, "a caret on a boundary is untouched");
        assert_eq!(clamp_range_to_text(text, 99..99), 8..8, "a caret past the end is the end");
        // Every stale offset pair yields a range the text can actually be sliced by.
        for a in 0..12 {
            for b in 0..12 {
                let r = clamp_range_to_text(text, a..b);
                assert!(
                    r.start <= r.end && r.end <= text.len() && text.is_char_boundary(r.start) && text.is_char_boundary(r.end),
                    "{a}..{b} -> {r:?}"
                );
                assert!(a != b || r.is_empty(), "a caret stays a caret: {a}..{b} -> {r:?}");
                let _ = &text[r];
            }
        }
    }

    #[test]
    fn marks_are_the_focused_hosts_only() {
        let segments = [seg(1, &[0, 1, 2, 3])];
        let sel = Selection { host: Some(7), caret: Some((1, 3)), ranges: vec![(1, 1, 3), (9, 0, 1)] };
        let marks = sel.marks(7, &segments);
        assert_eq!((marks.caret, marks.ranges), (Some(3), vec![1..3]));
        assert!(sel.marks(8, &segments).caret.is_none());
    }
}
