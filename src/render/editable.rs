use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Context, IntoElement, MouseButton, ParentElement,
    Pixels, StatefulInteractiveElement, Styled, TextLayout, Window, canvas, div,
};
use serde_json::json;

use crate::editing;
use crate::editing::Segment;

use super::Root;
use super::events::layout_point;
use super::inline::editable_at;

/// Typing into editable content: the IME reads the caret's text node, and what it inserts goes to
/// JS (`textinput`, `composition`), which edits the DOM and sends the new selection back.
impl gpui::EntityInputHandler for Root {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let units: Vec<u16> = self.tree.nodes.get(&self.edit.caret?.0)?.text.as_ref()?.encode_utf16().collect();
        // Both ends inside the node's UTF-16 units, in order: a range made against older text
        // must not slice past (or backwards through) the current one.
        let (lo, hi) = (range.start.min(range.end), range.start.max(range.end));
        let range = lo.min(units.len())..hi.min(units.len());
        adjusted.replace(range.clone());
        Some(String::from_utf16_lossy(&units[range]))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<gpui::UTF16Selection> {
        let (node, offset) = self.edit.caret?;
        // The caret node's UTF-16 length, so a selection sent against older text stays inside it.
        let len = self.tree.nodes.get(&node).and_then(|n| n.text.as_ref()).map_or(0, |t| t.encode_utf16().count());
        let clamp = |o: usize| o.min(len);
        // What is selected in the caret's node, when the selection is all in it.
        let range = match self.edit.ranges.as_slice() {
            [(n, a, b)] if *n == node => clamp(*a).min(clamp(*b))..clamp(*a).max(clamp(*b)),
            _ => clamp(offset)..clamp(offset),
        };
        Some(gpui::UTF16Selection { range, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.marked.clone()?;
        // Marked text lives in the caret's node: keep the range the platform sees inside it.
        let len = self.edit.caret.and_then(|(n, _)| self.tree.get(n).text.as_ref()).map_or(0, |t| t.encode_utf16().count());
        let (lo, hi) = (marked.start.min(marked.end).min(len), marked.start.max(marked.end).min(len));
        Some(lo..hi)
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, _: &mut Context<Self>) {
        let Some(host) = self.edit.host else { return };
        // A replacement range outside a composition: an accent picked for the letter before.
        let replace = range.filter(|_| self.marked.is_none()).map(|r| [r.start, r.end]);
        self.marked = None;
        self.bridge.event(host, "textinput", json!({ "text": text, "replace": replace }));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        let Some(host) = self.edit.host else { return };
        let start = (self.marked.as_ref().map(|m| m.start))
            .or(range.map(|r| r.start))
            .or(self.edit.caret.map(|c| c.1))
            .unwrap_or(0);
        self.marked = Some(start..start + text.encode_utf16().count());
        self.bridge.event(host, "composition", json!({ "text": text }));
    }

    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        editing::caret_bounds(&self.editables.borrow(), self.edit.caret?)
    }

    fn character_index_for_point(&mut self, _: gpui::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Root {
    /// An editing host's presses place the caret (a double press a word, a triple its block),
    /// Shift and drags extend the selection; while focused it holds gpui's focus for typing.
    pub(super) fn editing_events<E: StatefulInteractiveElement>(&self, id: u64, mut el: E) -> E {
        let (this, reported) = (self.this.clone(), self.reported.clone());
        el = el.on_mouse_down(MouseButton::Left, move |e, window, cx| {
            reported.editing.set(true);
            let Some(root) = this.upgrade() else { return };
            let root = root.read(cx);
            // Editable content with no placed text yet (an empty editor) hits no paragraph;
            // the press still focuses it, the caret at the host's very start.
            root.line_goal_x.set(None);
            let (node, offset) = root.caret_at(id, layout_point(window, e.position)).unwrap_or((id, 0));
            let init = json!({ "node": node, "offset": offset, "extend": e.modifiers.shift, "detail": e.click_count });
            root.bridge.event(id, "caret", init);
        });
        let this = self.this.clone();
        let last = Cell::new(None);
        el = el.on_mouse_move(move |e, window, cx| {
            let Some(root) = this.upgrade() else { return };
            let root = root.read(cx);
            // An OS file drag over an editing host is not a caret drag.
            if e.pressed_button != Some(MouseButton::Left) || root.edit.host != Some(id) || cx.active_external_paths().is_some() {
                return;
            }
            root.line_goal_x.set(None);
            let point = root.caret_at(id, layout_point(window, e.position));
            if let Some((node, offset)) = point
                && last.replace(point) != point
            {
                root.bridge.event(id, "caret", json!({ "node": node, "offset": offset, "drag": true }));
            }
        });
        if self.js_focused == Some(id) {
            el = el.track_focus(&self.edit_focus);
        }
        el
    }

    /// An editable paragraph: its layout kept for hit-testing, over the caret and selected text.
    pub(super) fn editable_text(
        &self, host: u64, first: u64, text: AnyElement, layout: TextLayout, segments: Rc<Vec<Segment>>,
    ) -> AnyElement {
        let mut marks = self.edit.marks(host, &segments);
        marks.caret_color = std::iter::successors(Some(first), |&n| self.tree.get(n).parent)
            .find_map(|n| {
                let style = self.styles.get(&n)?;
                style.caret_color.or_else(|| style.base.text.as_ref()?.color)
            });
        marks.selection = self.styles.get(&host).and_then(|c| c.selection);
        self.editables.borrow_mut().push(editing::Para { host, layout: layout.clone(), segments });
        let marks = canvas(|_, _, _, _| {}, move |_, _, window, _| editing::paint(&layout, &marks, window))
            .absolute()
            .size_full();
        div().relative().child(marks).child(text).into_any_element()
    }

    /// Whether `id` is in editable content: inside an element whose `contenteditable` is
    /// `true`, empty or `plaintext-only`, with no `false` in between.
    pub(super) fn editable(&self, id: u64) -> bool {
        editable_at(&self.tree, id)
    }

    /// The outermost editable element around `id`: it takes focus and the caret.
    pub(super) fn editing_host(&self, id: u64) -> Option<u64> {
        if !self.editable(id) {
            return None;
        }
        let mut host = id;
        while let Some(parent) = self.tree.get(host).parent
            && self.editable(parent)
        {
            host = parent;
        }
        Some(host)
    }

    pub(super) fn is_editing_host(&self, id: u64) -> bool {
        self.tree.editable.contains(&id) && self.editing_host(id) == Some(id)
    }

    /// Where a press at `at` puts the caret in `host`'s text.
    fn caret_at(&self, host: u64, at: gpui::Point<Pixels>) -> Option<(u64, usize)> {
        editing::hit(&self.editables.borrow(), host, at)
    }

    /// Where a key moves the caret, for the keys that need the layout: up and down a line, and to
    /// the line's ends (Home/End, ⌘← and ⌘→). JS moves it by characters and words itself.
    pub(super) fn caret_move(&self, key: &str, command: bool) -> Option<(u64, usize)> {
        let (host, caret) = (self.edit.host?, self.edit.caret?);
        let mv = match (key, command) {
            ("ArrowUp", false) => editing::LineMove::Up,
            ("ArrowDown", false) => editing::LineMove::Down,
            ("Home", _) | ("ArrowLeft", true) => editing::LineMove::Start,
            ("End", _) | ("ArrowRight", true) => editing::LineMove::End,
            _ => return None,
        };
        let vertical = matches!(mv, editing::LineMove::Up | editing::LineMove::Down);
        if !vertical {
            self.line_goal_x.set(None);
        }
        let (target, x) = editing::line_target(&self.editables.borrow(), host, caret, mv, if vertical { self.line_goal_x.get() } else { None })?;
        if vertical {
            self.line_goal_x.set(Some(x));
        }
        Some(target)
    }
}
