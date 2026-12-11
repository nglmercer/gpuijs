//! Native text and range inputs. The host applies edits immediately and sequences controlled values against JavaScript.

mod ime;
mod layout;
pub(super) mod picker;
mod range;

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, FocusHandle, Focusable, KeyBinding,
    KeyDownEvent, KeyUpEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    SharedString, TransformationMatrix, Window, actions, point, px, size,
};
use layout::Layout;
use lightningcss::properties::ui::Resize;
use serde_json::json;
use unicode_segmentation::*;

use crate::css::cascade::PlaceholderStyle;
use crate::editing::{clamp_offset_to_text, clamp_range_to_text};
use crate::geometry::{layout_position, viewport_bounds};
use crate::protocol::Props;
use crate::render::Bridge;

pub use range::{RangeInput, range_bindings};

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Undo,
        Redo,
    ]
);



const CONTEXT: &str = "TextInput";

pub fn bindings() -> Vec<KeyBinding> {
    let ctx = Some(CONTEXT);
    vec![
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("cmd-a", SelectAll, ctx),
        KeyBinding::new("ctrl-a", SelectAll, ctx),
        KeyBinding::new("cmd-v", Paste, ctx),
        KeyBinding::new("ctrl-v", Paste, ctx),
        KeyBinding::new("cmd-c", Copy, ctx),
        KeyBinding::new("ctrl-c", Copy, ctx),
        KeyBinding::new("cmd-x", Cut, ctx),
        KeyBinding::new("ctrl-x", Cut, ctx),
        KeyBinding::new("cmd-z", Undo, ctx),
        KeyBinding::new("ctrl-z", Undo, ctx),
        KeyBinding::new("cmd-shift-z", Redo, ctx),
        KeyBinding::new("ctrl-shift-z", Redo, ctx),
        KeyBinding::new("ctrl-y", Redo, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, ctx),
    ]
}

#[derive(Clone)]
struct EditSnapshot {
    content: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
}

/// State of an active textarea resize drag. The pointer stays anchored where the gesture
/// started; JS applies the resized inline style against the element's current border box.
#[derive(Clone, Copy)]
struct ResizeDrag {
    pointer: Point<Pixels>,
    mode: Resize,
}

/// Which color-picker surface a drag is acting on.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickerDrag {
    Sv,
    Hue,
}

pub struct TextInput {
    id: u64,
    bridge: Bridge,
    props: Props,
    /// Seq of the last `change` sent to JS.
    seq: u64,
    focus_handle: FocusHandle,
    content: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    /// A `<textarea>`: lines wrap, and Enter and the arrows work across them.
    multiline: bool,
    last_layout: Option<Layout>,
    last_bounds: Option<Bounds<Pixels>>,
    last_transform: Option<TransformationMatrix>,
    is_selecting: bool,
    undo_stack: Vec<EditSnapshot>,
    redo_stack: Vec<EditSnapshot>,
    /// `pointer-events: none`, set by the root as it builds the field's box: presses pass through.
    pub inert: Rc<Cell<bool>>,
    /// The `::placeholder` style, set by the root as it builds the field's box.
    pub placeholder_style: Rc<RefCell<Option<PlaceholderStyle>>>,
    /// The `::selection` (text color, background), set likewise.
    pub selection_style: Rc<Cell<Option<(Option<gpui::Hsla>, Option<gpui::Hsla>)>>>,
    /// `caret-color`, set likewise; `None` is `auto` (the text color).
    pub caret_color: Rc<Cell<Option<gpui::Hsla>>>,
    /// `field-sizing: content`, set likewise.
    pub grows: Rc<Cell<bool>>,
    /// `resize`, set likewise; `None` means no author declaration, not `resize: none`.
    pub resize: Rc<Cell<Option<Resize>>>,
    /// Whether native control chrome survives `appearance` (the number spinner, here).
    pub native_appearance: Rc<Cell<bool>>,
    resizing: Option<ResizeDrag>,
    /// Set when anything in the page listens for `copy`/`cut`/`paste` (see render): the
    /// clipboard actions then defer their default to JS's answer instead of running at once.
    /// Shared with the root and every other field.
    pub clipboard_listening: Rc<Cell<bool>>,
    /// Answers awaited, by the seq the event carried.
    clipboard_pending: std::collections::HashMap<u64, PendingClipboard>,
    clipboard_seq: u64,
    /// The internal picker popup (color/date/time/datetime-local) is open.
    pub picker_open: bool,
    /// Hue of the color picker, kept separately so saturation/value moves don't lose it on grays.
    pub picker_hue: f32,
    /// The month the calendar shows.
    pub picker_view: (i32, u32),
    /// The time the time rows edit.
    pub picker_time: (u32, u32),
    pub picker_drag: Option<PickerDrag>,
    /// Bounds of the color picker's surfaces, written as their canvases paint.
    pub sv_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub hue_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
}

/// A clipboard action whose default waits on JS's answer (see `clipboard_listening`): the
/// event went first, this runs only when the answer is not canceled. The operation reads the
/// field's state fresh when it runs — the answer takes milliseconds, so the selection the user
/// sees is the one it applies to.
enum PendingClipboard {
    /// Insert this clipboard text (already newline-flattened for a single-line field).
    Paste { text: String },
    Copy,
    Cut,
}

impl TextInput {
    /// Native text state for bench diagnostics (the JS-visible value intentionally differs for
    /// a number input's intermediate typed states).
    pub(crate) fn bench_state(&self) -> serde_json::Value {
        json!({
            "value": self.content.as_ref(),
            "selection": [self.selected_range.start, self.selected_range.end],
        })
    }

    pub fn new(id: u64, props: Props, multiline: bool, bridge: Bridge, cx: &mut Context<Self>) -> Self {
        TextInput {
            id,
            bridge,
            content: props.value.clone().unwrap_or_default().into(),
            props,
            seq: 0,
            focus_handle: cx.focus_handle(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            multiline,
            last_layout: None,
            last_bounds: None,
            last_transform: None,
            is_selecting: false,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            inert: Rc::default(),
            placeholder_style: Rc::default(),
            selection_style: Rc::default(),
            caret_color: Rc::default(),
            grows: Rc::default(),
            resize: Rc::default(),
            native_appearance: Rc::new(Cell::new(true)),
            resizing: None,
            clipboard_listening: Rc::default(),
            clipboard_pending: std::collections::HashMap::new(),
            clipboard_seq: 0,
            picker_open: false,
            picker_hue: 0.0,
            picker_view: { let (y, m, _) = picker::today(); (y, m) },
            picker_time: (0, 0),
            picker_drag: None,
            sv_bounds: Rc::default(),
            hue_bounds: Rc::default(),
        }
    }

    /// The props this entity was last synced from (see `selection_applies_now` in render/controls.rs).
    pub fn props(&self) -> &Props {
        &self.props
    }

    pub fn set_props(&mut self, props: Props, cx: &mut Context<Self>) {
        if accepts_value(&self.props, &props, self.seq, &self.content) {
            self.content = props.value.clone().unwrap_or_default().into();
            // The selection was made against the old text: clamp it to the new text's length
            // and char boundaries, or painting it could slice a multibyte char mid-way. A
            // collapsed caret stays collapsed (see `clamp_range_to_text`).
            self.selected_range = clamp_range_to_text(&self.content, self.selected_range.clone());
            self.marked_range = None;
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.report_selection();
            cx.notify();
        }
        self.props = props;
    }

    fn snapshot(&self) -> EditSnapshot {
        EditSnapshot {
            content: self.content.clone(),
            selected_range: self.selected_range.clone(),
            selection_reversed: self.selection_reversed,
        }
    }

    fn push_undo(&mut self) {
        let snapshot = self.snapshot();
        if self.undo_stack.last().is_none_or(|last| last.content != snapshot.content) {
            self.undo_stack.push(snapshot);
            if self.undo_stack.len() > 100 {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();
    }

    fn apply_snapshot(&mut self, snapshot: EditSnapshot, cx: &mut Context<Self>) {
        self.content = snapshot.content;
        self.selected_range = clamp_range_to_text(&self.content, snapshot.selected_range);
        self.selection_reversed = snapshot.selection_reversed;
        self.marked_range = None;
        self.edited();
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if is_readonly(&self.props) {
            return;
        }
        let current = self.snapshot();
        if let Some(previous) = self.undo_stack.pop() {
            self.redo_stack.push(current);
            self.apply_snapshot(previous, cx);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if is_readonly(&self.props) {
            return;
        }
        let current = self.snapshot();
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack.push(current);
            self.apply_snapshot(next, cx);
        }
    }

    fn edited(&mut self) {
        self.seq += 1;
        let range = clamp_range_to_text(&self.content, self.selected_range.clone());
        let direction = if range.is_empty() {
            "none"
        } else if self.selection_reversed {
            "backward"
        } else {
            "forward"
        };
        self.bridge.event(
            self.id,
            "change",
            json!({
                "value": self.content.as_ref(),
                "seq": self.seq,
                "selStart": self.offset_to_utf16(range.start),
                "selEnd": self.offset_to_utf16(range.end),
                "selDirection": direction,
            }),
        );
    }

    /// Whether this input type has an internal picker popup.
    pub fn has_picker(&self) -> bool {
        picker::picker_type(&self.props).is_some()
    }

    /// Open the picker with its state initialized from the current value (or today/now/black).
    pub fn open_picker(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = picker::picker_type(&self.props) else { return };
        match kind {
            "color" => {
                let rgb = picker::parse_hex(&self.content).unwrap_or((0, 0, 0));
                let (h, _, _) = picker::rgb_hsv(rgb.0, rgb.1, rgb.2);
                self.picker_hue = h;
            }
            "date" | "datetime-local" => {
                let date_part = if kind == "datetime-local" {
                    self.content.split('T').next().unwrap_or("")
                } else {
                    self.content.as_ref()
                };
                let (y, m, _) = picker::parse_date(date_part).unwrap_or_else(picker::today);
                self.picker_view = (y, m);
                if kind == "datetime-local" {
                    self.picker_time = self
                        .content
                        .split('T')
                        .nth(1)
                        .and_then(picker::parse_time)
                        .unwrap_or((0, 0));
                }
            }
            "time" => {
                self.picker_time = picker::parse_time(&self.content).unwrap_or((0, 0));
            }
            _ => {}
        }
        self.picker_open = true;
        cx.notify();
    }

    pub fn close_picker(&mut self, cx: &mut Context<Self>) {
        if self.picker_open {
            self.picker_open = false;
            self.picker_drag = None;
            cx.notify();
        }
    }

    pub fn toggle_picker(&mut self, cx: &mut Context<Self>) {
        if self.picker_open {
            self.close_picker(cx);
        } else {
            self.open_picker(cx);
        }
    }

    /// A color committed from the picker surface: the control keeps its `#rrggbb` text.
    fn commit_picker_color(&mut self, cx: &mut Context<Self>) {
        let rgb = picker::parse_hex(&self.content).unwrap_or((0, 0, 0));
        let (_, s, v) = picker::rgb_hsv(rgb.0, rgb.1, rgb.2);
        self.content = picker::hex_of(picker::hsv_rgb(self.picker_hue, s, v)).into();
        self.edited();
        cx.notify();
    }

    pub fn pick_sv(&mut self, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = *self.sv_bounds.borrow() else { return };
        let sat = ((position.x - bounds.origin.x) / bounds.size.width).clamp(0.0, 1.0);
        let val = 1.0 - ((position.y - bounds.origin.y) / bounds.size.height).clamp(0.0, 1.0);
        self.content = picker::hex_of(picker::hsv_rgb(self.picker_hue, sat, val)).into();
        self.edited();
        cx.notify();
    }

    pub fn pick_hue(&mut self, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = *self.hue_bounds.borrow() else { return };
        self.picker_hue = ((position.x - bounds.origin.x) / bounds.size.width).clamp(0.0, 1.0) * 360.0;
        self.commit_picker_color(cx);
    }

    /// A day cell in the calendar, in the input's value format; selecting a day closes a plain
    /// date picker, while datetime-local stays open for its time rows.
    pub fn pick_day(&mut self, year: i32, month: u32, day: u32, cx: &mut Context<Self>) {
        let date = format!("{year:04}-{month:02}-{day:02}");
        if picker::picker_type(&self.props) == Some("datetime-local") {
            let (h, m) = self.picker_time;
            self.content = format!("{date}T{h:02}:{m:02}").into();
        } else {
            self.content = date.into();
            self.close_picker(cx);
        }
        self.edited();
        cx.notify();
    }

    /// The time rows commit `HH:MM` (or the datetime's time part) on every step.
    pub fn commit_picker_time(&mut self, cx: &mut Context<Self>) {
        let (h, m) = self.picker_time;
        if picker::picker_type(&self.props) == Some("datetime-local") {
            let date = self
                .content
                .split('T')
                .next()
                .filter(|part| picker::parse_date(part).is_some())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let (y, mo, d) = picker::today();
                    format!("{y:04}-{mo:02}-{d:02}")
                });
            self.content = format!("{date}T{h:02}:{m:02}").into();
        } else {
            self.content = format!("{h:02}:{m:02}").into();
        }
        self.edited();
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        if self.picker_open && k.key == "escape" {
            self.close_picker(cx);
            cx.stop_propagation();
            return;
        }
        if !self.multiline
            && is_number(&self.props)
            && !k.modifiers.platform
            && !k.modifiers.control
            && !k.modifiers.alt
            && matches!(k.key.as_str(), "up" | "down")
        {
            // Native number fields step with the vertical arrows. The keydown is still
            // reported below; shortcut: unlike a browser, JS can't cancel this default
            // asynchronously after the host has applied it.
            self.step_number(if k.key == "up" { 1.0 } else { -1.0 }, cx);
        }
        if self.multiline && !k.modifiers.platform && !k.modifiers.control {
            match k.key.as_str() {
                "enter" => self.replace_text_in_range(None, "\n", window, cx),
                // A row up or down, at the same x.
                "up" | "down" => {
                    if let Some(layout) = &self.last_layout {
                        let at = layout.position(self.display_offset(self.cursor_offset()));
                        let dy = if k.key == "up" { -0.5 } else { 1.5 } * layout.line_height;
                        let ix = self.content_offset(layout.index(point(at.x, at.y + dy)));
                        if k.modifiers.shift { self.select_to(ix, cx) } else { self.move_to(ix, cx) }
                    }
                }
                _ => {}
            }
        }
        let key = match event.keystroke.key.as_str() {
            "enter" => "Enter",
            "escape" => "Escape",
            "tab" => "Tab",
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            _ => return,
        };
        // Always reported: JS bubbles it, and an ancestor may listen (cmdk's list navigation).
        // With the modifiers, as the window observer reports them, so both reports of the same
        // press carry the same signature.
        let m = &event.keystroke.modifiers;
        self.bridge.event(
            self.id,
            "keydown",
            json!({ "key": key, "metaKey": m.platform, "ctrlKey": m.control, "shiftKey": m.shift, "altKey": m.alt }),
        );
    }

    /// The physical release of a key `on_key_down` reports: the same subset, on release, so
    /// a field's `onKeyUp` and DOM `keyup` listeners hear the real timing (auto-repeat
    /// pairs never reach here — the platform layer filters them).
    fn on_key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        let key = match event.keystroke.key.as_str() {
            "enter" => "Enter",
            "escape" => "Escape",
            "tab" => "Tab",
            "up" => "ArrowUp",
            "down" => "ArrowDown",
            _ => return,
        };
        let m = &event.keystroke.modifiers;
        self.bridge.event(
            self.id,
            "keyup",
            json!({ "key": key, "metaKey": m.platform, "ctrlKey": m.control, "shiftKey": m.shift, "altKey": m.alt }),
        );
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), cx);
        } else {
            self.move_to(self.selected_range.start, cx)
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), cx);
        } else {
            self.move_to(self.selected_range.end, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.content.len(), cx)
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if is_readonly(&self.props) {
            return;
        }
        if self.selected_range.is_empty() {
            self.select_to(self.previous_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if is_readonly(&self.props) {
            return;
        }
        if self.selected_range.is_empty() {
            self.select_to(self.next_boundary(self.cursor_offset()), cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    /// The textarea resize mode: the CSS initial is none, but a textarea with no declaration
    /// is resizable in both directions in a browser's UA sheet. Horizontal-writing `inline`/`block`
    /// map to x/y here.
    fn resize_mode(&self) -> Option<Resize> {
        if !self.multiline || self.props.disabled {
            return None;
        }
        let mode = self.resize.get().unwrap_or(Resize::Both);
        (mode != Resize::None).then_some(mode)
    }

    fn start_resize(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(mode), Some(position)) = (
            self.resize_mode(),
            layout_position(event.position, self.last_transform),
        ) else {
            return;
        };
        window.focus(&self.focus_handle);
        self.resizing = Some(ResizeDrag {
            pointer: position,
            mode,
        });
        cx.notify();
        cx.stop_propagation();
    }

    fn resize_axes(mode: Resize) -> (bool, bool) {
        match mode {
            Resize::Both => (true, true),
            Resize::Horizontal | Resize::Inline => (true, false),
            Resize::Vertical | Resize::Block => (false, true),
            Resize::None => (false, false),
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.props.disabled {
            return;
        }
        window.focus(&self.focus_handle);
        // Control labels are not editable text: clicking activates the control through the
        // page click path, but must not leave a caret or start a selection.
        if is_file(&self.props) || is_button_input(&self.props) || is_color(&self.props) {
            // A color input activates its picker from anywhere in the control, as Chrome's
            // color well does; file and button inputs only activate through the click path.
            if is_color(&self.props) {
                self.toggle_picker(cx);
            }
            return;
        }
        self.is_selecting = true;
        let index = self.index_for_mouse_position(event.position).unwrap_or_else(|| self.cursor_offset());
        if event.modifiers.shift {
            self.select_to(index, cx);
        } else {
            self.move_to(index, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = false;
        if self.resizing.take().is_some() {
            cx.notify();
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(drag) = self.resizing
            && let Some(position) = layout_position(event.position, self.last_transform)
        {
            let (x, y) = Self::resize_axes(drag.mode);
            self.bridge.event(
                self.id,
                "textarea-resize",
                json!({
                    "dx": f32::from(position.x - drag.pointer.x),
                    "dy": f32::from(position.y - drag.pointer.y),
                    "resizeX": x,
                    "resizeY": y,
                }),
            );
            cx.stop_propagation();
            return;
        }
        if self.is_selecting && let Some(index) = self.index_for_mouse_position(event.position) {
            self.select_to(index, cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = if self.multiline { text } else { text.replace('\n', " ") };
            if !self.clipboard_listening.get() {
                self.replace_text_in_range(None, &text, window, cx);
                return;
            }
            // Deferred default: the `paste` event goes first, as a browser dispatches it before
            // the insertion, and the text is inserted only when JS's answer is not canceled
            // (see `clipboard_answer`). A `preventDefault()` there — the paste-as-plain-text
            // pattern, OTP handlers — means no insertion at all.
            self.defer_clipboard("paste", PendingClipboard::Paste { text: text.clone() }, &text);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        // A password field copies nothing, as in a browser: the real text never reaches the
        // clipboard (and no bullets either).
        if self.is_masked() {
            return;
        }
        let range = clamp_range_to_text(&self.content, self.selected_range.clone());
        if range.is_empty() {
            return;
        }
        if !self.clipboard_listening.get() {
            // Editing copy/cut ignore the result, as before: no JS promise to reject.
            let _ = cx.write_to_clipboard(ClipboardItem::new_string(self.content[range].to_string()));
            return;
        }
        let text = self.content[range].to_string();
        self.defer_clipboard("copy", PendingClipboard::Copy, &text);
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        // Suppressed entirely with copy (see above): no clipboard write, no deletion.
        if self.is_masked() {
            return;
        }
        let range = clamp_range_to_text(&self.content, self.selected_range.clone());
        if range.is_empty() {
            return;
        }
        if !self.clipboard_listening.get() {
            let _ = cx.write_to_clipboard(ClipboardItem::new_string(self.content[range].to_string()));
            self.replace_text_in_range(None, "", window, cx);
            return;
        }
        let text = self.content[range].to_string();
        self.defer_clipboard("cut", PendingClipboard::Cut, &text);
    }

    /// `replace_text_in_range` without the window the trait signature carries (it goes unused):
    /// the deferred clipboard default runs it from the root's message handling, where there is
    /// no window.
    fn replace_content(&mut self, range_utf16: Option<Range<usize>>, new_text: &str, cx: &mut Context<Self>) {
        if self.props.disabled || is_readonly(&self.props) || is_file(&self.props) || is_button_input(&self.props) || is_color(&self.props) {
            return;
        }
        let range = clamp_range_to_text(
            &self.content,
            range_utf16
                .as_ref()
                .map(|range_utf16| self.range_from_platform(range_utf16))
                .or(self.marked_range.clone())
                .unwrap_or(self.selected_range.clone()),
        );

        let new_text = if !self.multiline && is_number(&self.props) && !new_text.is_empty() {
            let filtered = filter_number_insert(&self.content[..range.start], new_text, &self.content[range.end..]);
            if filtered.is_empty() {
                return;
            }
            filtered
        } else {
            new_text.to_owned()
        };

        self.push_undo();
        self.content =
            (self.content[0..range.start].to_owned() + &new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.marked_range.take();
        self.edited();
        cx.notify();
    }

    /// Sends the clipboard event for JS to dispatch (cancelable, with `text` already in its
    /// `clipboardData`) and queues the default behind its answer.
    fn defer_clipboard(&mut self, kind: &str, pending: PendingClipboard, text: &str) {
        self.clipboard_seq += 1;
        let seq = self.clipboard_seq;
        self.clipboard_pending.insert(seq, pending);
        self.bridge.event(self.id, kind, json!({ "seq": seq, "text": text }));
    }

    /// JS's answer to a deferred clipboard event: run the default unless a handler canceled
    /// it. A canceled copy/cut with `override_text` (the handler's `clipboardData.setData`)
    /// writes that instead of the selection, as in a browser. The selection is read fresh:
    /// the answer takes milliseconds, and what the user still sees selected is what applies.
    pub fn clipboard_answer(
        &mut self,
        seq: u64,
        prevented: bool,
        override_text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.clipboard_pending.remove(&seq) else {
            return;
        };
        let write = |text: String| {
            let _ = cx.write_to_clipboard(ClipboardItem::new_string(text));
        };
        let selected = |input: &TextInput| {
            let range = clamp_range_to_text(&input.content, input.selected_range.clone());
            (!range.is_empty() && !input.is_masked()).then(|| input.content[range].to_string())
        };
        match pending {
            PendingClipboard::Paste { text } => {
                if !prevented {
                    self.replace_content(None, &text, cx);
                }
            }
            PendingClipboard::Copy | PendingClipboard::Cut => {
                let cut = matches!(pending, PendingClipboard::Cut);
                match (prevented, override_text) {
                    (true, None) => {}
                    (true, Some(text)) => write(text),
                    (false, _) => {
                        if let Some(text) = selected(self) {
                            write(text);
                        }
                    }
                }
                // The deletion a canceled cut never performs either: nothing about the
                // selection was the handler's to keep otherwise.
                if cut && !prevented {
                    self.replace_content(None, "", cx);
                }
            }
        }
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = clamp_offset_to_text(&self.content, offset);
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.report_selection();
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        let offset = if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        };
        clamp_offset_to_text(&self.content, offset)
    }

    // Use the field's own transform when mapping pointer positions.
    fn index_for_mouse_position(&self, position: Point<Pixels>) -> Option<usize> {
        let position = layout_position(position, self.last_transform)?;
        if self.content.is_empty() {
            return Some(0);
        }
        let (Some(bounds), Some(layout)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return Some(0);
        };
        if position.y < bounds.top() {
            return Some(0);
        }
        if position.y > bounds.bottom() {
            return Some(self.content.len());
        }
        // The layout measures the displayed text (bullets for a password); map its offset
        // back to the value's.
        let display_len = if self.is_masked() {
            self.content.chars().count() * MASK_CHAR.len_utf8()
        } else {
            self.content.len()
        };
        Some(self.content_offset(layout.index(position - bounds.origin).min(display_len)))
    }

    pub(crate) fn caret_offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        self.last_layout.as_ref()?;
        Some(self.offset_to_utf16(self.index_for_mouse_position(position)?))
    }

    pub(crate) fn caret_rect(&self, offset: usize) -> Option<Bounds<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        let bounds = self.last_bounds?;
        let byte = self.display_offset(self.offset_from_utf16(offset));
        let caret = Bounds::new(
            bounds.origin + layout.position(byte),
            size(px(0.0), layout.line_height),
        );
        Some(viewport_bounds(caret, self.last_transform))
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = clamp_offset_to_text(&self.content, offset);
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.report_selection();
        cx.notify()
    }

    /// Whether this field masks its text (`type=password`, see `is_password`).
    fn is_masked(&self) -> bool {
        is_password(&self.props, self.multiline)
    }

    /// The offset a platform text-input range names, in content bytes: for a masked field the
    /// platform sees bullets (one UTF-16 unit per character), so its offsets count characters.
    fn platform_offset_to_byte(&self, offset: usize) -> usize {
        if self.is_masked() {
            byte_offset_of_char(&self.content, offset)
        } else {
            self.offset_from_utf16(offset)
        }
    }

    /// The platform offset a content byte offset names (see `platform_offset_to_byte`).
    fn byte_to_platform_offset(&self, offset: usize) -> usize {
        if self.is_masked() {
            char_index_of_byte(&self.content, offset)
        } else {
            self.offset_to_utf16(offset)
        }
    }

    fn range_from_platform(&self, range: &Range<usize>) -> Range<usize> {
        self.platform_offset_to_byte(range.start)..self.platform_offset_to_byte(range.end)
    }

    fn range_to_platform(&self, range: &Range<usize>) -> Range<usize> {
        self.byte_to_platform_offset(range.start)..self.byte_to_platform_offset(range.end)
    }

    /// Where a content offset sits in the displayed text: under masking it is the bullet
    /// offset, otherwise the offset itself.
    fn display_offset(&self, offset: usize) -> usize {
        if self.is_masked() {
            display_offset_for_content(&self.content, offset)
        } else {
            offset
        }
    }

    /// The content offset a displayed-text offset names (the inverse of `display_offset`).
    fn content_offset(&self, display: usize) -> usize {
        if self.is_masked() {
            content_offset_for_display(&self.content, display)
        } else {
            display
        }
    }

    /// Steps a number input by `direction` steps, clamped to its min/max. Browsers base the
    /// stepping lattice on `min` when one is present and otherwise on zero.
    fn step_number(&mut self, direction: f64, cx: &mut Context<Self>) {
        if self.props.disabled || is_readonly(&self.props) {
            return;
        }
        let attr = |name: &str| self.props.attrs.get(name).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
        let value = stepped_number_value(&self.content, attr("min"), attr("max"), attr("step"), direction);
        if self.content.trim().parse::<f64>().ok() == Some(value) {
            return;
        }
        self.push_undo();
        self.content = format!("{value}").into();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.edited();
        cx.notify();
    }

    /// Reports the selection to JS, in JS string (UTF-16) offsets into the real value, so
    /// `selectionStart`/`selectionEnd`/`selectionDirection` read what the field shows.
    fn report_selection(&self) {
        let range = clamp_range_to_text(&self.content, self.selected_range.clone());
        let direction = if range.is_empty() {
            "none"
        } else if self.selection_reversed {
            "backward"
        } else {
            "forward"
        };
        self.bridge.event(
            self.id,
            "selection",
            json!({
                "selStart": self.offset_to_utf16(range.start),
                "selEnd": self.offset_to_utf16(range.end),
                "selDirection": direction,
            }),
        );
    }

    /// Sets the selection from JS (`setSelectionRange`/`select()`), in UTF-16 offsets into
    /// the real value; `backward` puts the caret at the start. Reported back like any move.
    pub fn set_selection_utf16(&mut self, start: usize, end: usize, backward: bool, cx: &mut Context<Self>) {
        let a = clamp_offset_to_text(&self.content, self.offset_from_utf16(start));
        let b = clamp_offset_to_text(&self.content, self.offset_from_utf16(end));
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        self.selected_range = lo..hi;
        self.selection_reversed = backward && lo != hi;
        self.report_selection();
        cx.notify();
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        utf8_offset_for_utf16(&self.content, offset)
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

/// The byte offset in `text` a UTF-16 offset names: past the end is the end, and an offset
/// inside a surrogate pair lands after its char — always a char boundary.
fn utf8_offset_for_utf16(text: &str, offset: usize) -> usize {
    let mut utf8_offset = 0;
    let mut utf16_count = 0;
    for ch in text.chars() {
        if utf16_count >= offset {
            break;
        }
        utf16_count += ch.len_utf16();
        utf8_offset += ch.len_utf8();
    }
    utf8_offset
}

/// The bullet a password field draws for each character (U+2022), as browsers draw.
pub const MASK_CHAR: char = '\u{2022}';

/// Whether these props are a masked (password) field: a single-line `<input type=password>`.
/// Read from the live props, so toggling `type` between `password` and `text` masks and
/// unmasks the same field, as in a browser.
fn is_password(props: &Props, multiline: bool) -> bool {
    !multiline
        && props
            .attrs
            .get("type")
            .is_some_and(|t| t.trim().eq_ignore_ascii_case("password"))
}

/// The value an arrow step moves to, as HTML's step algorithm applies it: a value off the
/// lattice first snaps in the arrow's direction and consumes that one step; the lattice ends
/// clamp the result. The reversed-direction guard uses the count left after that snap.
fn stepped_number_value(content: &str, min: Option<f64>, max: Option<f64>, step: Option<f64>, direction: f64) -> f64 {
    let step = step.filter(|v| *v > 0.0 && v.is_finite()).unwrap_or(1.0);
    let base = min.unwrap_or(0.0);
    let parsed = content.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    let current = parsed.unwrap_or(0.0);
    if direction == 0.0 {
        return current;
    }
    let quotient = (current - base) / step;
    let near = quotient.round();
    let mut value = current;
    let mut remaining = direction;
    if (quotient - near).abs() >= 1e-9 {
        value = if direction < 0.0 {
            remaining += 1.0;
            base + quotient.floor() * step
        } else {
            remaining -= 1.0;
            base + quotient.ceil() * step
        };
    }
    value += step * remaining;
    if let Some(max) = max.filter(|max| value > *max) {
        value = base + ((max - base) / step).floor() * step;
    }
    if let Some(min) = min.filter(|min| value < *min) {
        value = base + ((min - base) / step).ceil() * step;
    }
    if parsed.is_some() && ((remaining < 0.0 && current < value) || (remaining > 0.0 && current > value)) {
        return current;
    }
    if let Some(min) = min {
        value = value.max(min);
    }
    if let Some(max) = max {
        value = value.min(max);
    }
    value
}

/// Whether a text field rejects user edits. `readonly` is a boolean HTML attribute: even
/// `readonly="false"` is readonly because the attribute is present.
pub(super) fn is_readonly(props: &Props) -> bool {
    props.attrs.contains_key("readonly")
}

/// Whether these props are a file field. Its native text is only the chosen-file label;
/// the browser-style button is control chrome drawn by layout.
pub(super) fn is_file(props: &Props) -> bool {
    props
        .attrs
        .get("type")
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("file"))
}

/// Whether these props are a button input (`submit`, `reset` or `button`). It remains a text
/// entity so its label participates in input focus and activation, but its text is control chrome.
pub(super) fn is_button_input(props: &Props) -> bool {
    props.attrs.get("type").is_some_and(|t| {
        let t = t.trim();
        t.eq_ignore_ascii_case("submit") || t.eq_ignore_ascii_case("reset") || t.eq_ignore_ascii_case("button")
    })
}

/// Whether these props are a color input. It keeps the input entity for focus and activation,
/// but its shown color is control chrome rather than editable text.
pub(super) fn is_color(props: &Props) -> bool {
    props
        .attrs
        .get("type")
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("color"))
}

/// Whether these props are a number field: a single-line `<input type=number>`.
fn is_number(props: &Props) -> bool {
    props
        .attrs
        .get("type")
        .is_some_and(|t| t.trim().eq_ignore_ascii_case("number"))
}

/// The characters of an insertion a number field accepts in their position. This keeps the
/// partial states typing passes through (`1.`, `1e`, `1e-`), while rejecting other letters,
/// extra signs/decimals/exponents and misplaced signs.
fn filter_number_insert(before: &str, text: &str, after: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        let prefix = String::new() + before + &out;
        let joined = String::new() + &prefix + after;
        let exponent = joined.find(['e', 'E']);
        let before_exponent = exponent.is_none_or(|at| prefix.len() <= at);
        let allow = match ch {
            '0'..='9' => true,
            '.' => !joined.contains('.') && before_exponent,
            'e' | 'E' => {
                exponent.is_none()
                    && prefix.chars().any(|c| c.is_ascii_digit())
                    && !after.starts_with(['e', 'E'])
            }
            '+' | '-' => {
                let position = prefix.len();
                let after_sign = position == 0
                    || prefix.ends_with('e')
                    || prefix.ends_with('E');
                let duplicate_at_start = position == 0 && after.starts_with(['+', '-']);
                let duplicate_after_e = position > 0
                    && (prefix.ends_with('e') || prefix.ends_with('E'))
                    && after.starts_with(['+', '-']);
                after_sign && !duplicate_at_start && !duplicate_after_e
            }
            _ => false,
        };
        if allow {
            out.push(ch);
        }
    }
    out
}

/// A password's display text: one bullet per character, so the character count (and with it
/// caret and selection positions by character) is the value's own; only byte offsets differ,
/// which `display_offset_for_content` maps between.
fn masked_text(content: &str) -> String {
    content.chars().map(|_| MASK_CHAR).collect()
}

/// The byte offset in the masked display text a content byte offset names: one bullet
/// (3 bytes) per character before it, a mid-char offset rounding down to its char's bullet.
fn display_offset_for_content(content: &str, offset: usize) -> usize {
    let at = clamp_offset_to_text(content, offset);
    content[..at].chars().count() * MASK_CHAR.len_utf8()
}

/// The content byte offset a masked display byte offset names (see `display_offset_for_content`).
fn content_offset_for_display(content: &str, display: usize) -> usize {
    byte_offset_of_char(content, display / MASK_CHAR.len_utf8())
}

/// The char index a content byte offset names (mid-char rounds down to its char).
fn char_index_of_byte(content: &str, offset: usize) -> usize {
    let at = clamp_offset_to_text(content, offset);
    content[..at].chars().count()
}

/// The byte offset of the `n`th character of `content` (past the end is its length).
fn byte_offset_of_char(content: &str, n: usize) -> usize {
    content.char_indices().nth(n).map_or(content.len(), |(at, _)| at)
}

/// Whether a `value` prop from JS should overwrite the native text.
fn accepts_value(old: &Props, new: &Props, sent_seq: u64, content: &str) -> bool {
    new.value != old.value
        && new.seq.unwrap_or(0) >= sent_seq
        && new.value.as_deref().unwrap_or("") != content
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(value: &str, seq: u64) -> Props {
        Props {
            value: Some(value.into()),
            seq: Some(seq),
            ..Default::default()
        }
    }

    #[test]
    fn utf16_offsets_land_on_char_boundaries() {
        // "á😀": á is 1 UTF-16 unit / 2 bytes, 😀 is 2 units / 4 bytes.
        assert_eq!(utf8_offset_for_utf16("á😀", 0), 0);
        assert_eq!(utf8_offset_for_utf16("á😀", 1), 2);
        assert_eq!(utf8_offset_for_utf16("á😀", 2), 6, "inside the surrogate pair is past the char");
        assert_eq!(utf8_offset_for_utf16("á😀", 3), 6);
        assert_eq!(utf8_offset_for_utf16("á😀", 99), 6);
    }

    #[test]
    fn a_replaced_value_keeps_the_selection_usable() {
        // What `set_props` does to the selection it kept when JS replaces the value: byte
        // offsets of the old text against the new, shorter or differently encoded one.
        let kept = |new: &str, old: Range<usize>| clamp_range_to_text(new, old);
        assert_eq!(kept("á", 0..4), 0..2, "shorter text clamps to its end");
        assert_eq!(kept("áé😀", 1..3), 0..4, "offsets inside multibyte chars round outward");
        assert_eq!(kept("", 2..4), 0..0);
        assert_eq!(kept("áé😀", 8..8), 8..8, "a caret at the end stays a caret");
        // A collapsed caret the new text puts mid-char snaps to a boundary and stays
        // collapsed: the next keystroke must not replace a char nobody selected.
        assert_eq!(kept("áé😀", 1..1), 0..0);
        assert_eq!(kept("áé😀", 3..3), 2..2);
        assert_eq!(kept("áé😀", 6..6), 4..4);
        assert_eq!(kept("áé😀", 99..99), 8..8);
        for new in ["", "á", "áé😀x"] {
            for a in 0..10 {
                for b in 0..10 {
                    let r = kept(new, a..b);
                    assert!(r.start <= r.end && new.is_char_boundary(r.start) && new.is_char_boundary(r.end), "{new:?} {a}..{b} -> {r:?}");
                    assert!(a != b || r.is_empty(), "a caret stays a caret: {new:?} {a}..{b} -> {r:?}");
                    let _ = &new[r];
                }
            }
        }
    }

    #[test]
    fn password_masking_maps_offsets_by_character() {
        // "hé😀": h (1 byte), é (2 bytes, 1 UTF-16 unit), 😀 (4 bytes, 2 units).
        let content = "hé😀";
        assert_eq!(masked_text(content), "•••");
        assert_eq!(masked_text(""), "");
        // Display offsets are one bullet (3 bytes) per character.
        assert_eq!(display_offset_for_content(content, 0), 0);
        assert_eq!(display_offset_for_content(content, 1), 3);
        assert_eq!(display_offset_for_content(content, 3), 6);
        assert_eq!(display_offset_for_content(content, 7), 9);
        assert_eq!(display_offset_for_content(content, 99), 9, "past the end is the end");
        assert_eq!(display_offset_for_content(content, 2), 3, "mid-char rounds down to its char");
        // And back: a mid-bullet display offset belongs to that bullet's character.
        assert_eq!(content_offset_for_display(content, 0), 0);
        assert_eq!(content_offset_for_display(content, 4), 1);
        assert_eq!(content_offset_for_display(content, 6), 3);
        assert_eq!(content_offset_for_display(content, 99), 7);
        for at in [0usize, 1, 3, 7] {
            assert_eq!(content_offset_for_display(content, display_offset_for_content(content, at)), at);
        }
        assert_eq!(char_index_of_byte(content, 7), 3);
        assert_eq!(byte_offset_of_char(content, 2), 3);
        assert_eq!(byte_offset_of_char(content, 99), 7);
    }

    #[test]
    fn textarea_resize_modes_map_to_axes() {
        assert_eq!(TextInput::resize_axes(Resize::Both), (true, true));
        assert_eq!(TextInput::resize_axes(Resize::Horizontal), (true, false));
        assert_eq!(TextInput::resize_axes(Resize::Inline), (true, false));
        assert_eq!(TextInput::resize_axes(Resize::Vertical), (false, true));
        assert_eq!(TextInput::resize_axes(Resize::Block), (false, true));
        assert_eq!(TextInput::resize_axes(Resize::None), (false, false));
    }

    #[test]
    fn number_insertions_keep_only_numeric_characters_in_valid_positions() {
        let filter = |before, text, after| filter_number_insert(before, text, after);
        assert_eq!(filter("", "abc", ""), "");
        assert_eq!(filter("", "12.5", ""), "12.5");
        assert_eq!(filter("1", "e", ""), "e");
        assert_eq!(filter("1e", "-", ""), "-");
        assert_eq!(filter("", "e", ""), "");
        assert_eq!(filter("1", "e", "e2"), "");
        assert_eq!(filter("1.", ".", ""), "");
        assert_eq!(filter("1e", "e", ""), "");
        assert_eq!(filter("", "-", ""), "-");
        assert_eq!(filter("1", "-", ""), "");
        assert_eq!(filter("", "-", "-1"), "");
        assert_eq!(filter("12", "x3y", ""), "3");
    }

    #[test]
    fn number_arrows_step_on_the_min_lattice_and_clamp_to_max() {
        assert_eq!(stepped_number_value("2", Some(0.0), Some(3.0), Some(0.5), 1.0), 2.5);
        assert_eq!(stepped_number_value("2.5", Some(0.0), Some(3.0), Some(0.5), 1.0), 3.0);
        assert_eq!(stepped_number_value("3", Some(0.0), Some(3.0), Some(0.5), 1.0), 3.0);
        assert_eq!(stepped_number_value("3", Some(0.0), Some(3.0), Some(0.5), -1.0), 2.5);
        assert_eq!(stepped_number_value("", Some(1.0), None, Some(2.0), 1.0), 1.0);
        assert_eq!(stepped_number_value("", Some(1.0), None, Some(2.0), -1.0), 1.0);
        assert_eq!(stepped_number_value("", None, Some(-1.0), Some(2.0), 1.0), -2.0);
        assert_eq!(stepped_number_value("", None, Some(-1.0), Some(2.0), -1.0), -2.0);
        assert_eq!(stepped_number_value("invalid", None, None, None, -1.0), -1.0);
        assert_eq!(stepped_number_value("7", Some(1.0), Some(8.0), Some(2.0), 1.0), 7.0, "an off-lattice max does not become a step");
        assert_eq!(stepped_number_value("7", Some(1.0), Some(8.0), Some(2.0), -1.0), 5.0);
        assert_eq!(stepped_number_value("4", Some(1.0), Some(8.0), Some(2.0), 1.0), 5.0, "an off-lattice value steps to the next lattice point");
        assert_eq!(stepped_number_value("2", Some(1.0), Some(8.0), Some(2.0), -1.0), 1.0);
        assert_eq!(stepped_number_value("9", Some(1.0), Some(8.0), Some(2.0), 1.0), 9.0, "an aligned value past max does not step backwards");
        assert_eq!(stepped_number_value("10", Some(1.0), Some(8.0), Some(2.0), 1.0), 7.0, "a mismatched value consumes the step snapping first");
        assert_eq!(stepped_number_value("-3", Some(1.0), Some(8.0), Some(2.0), -1.0), -3.0);
    }

    #[test]
    fn readonly_is_a_boolean_attribute() {
        let with_readonly = |v: &str| Props {
            attrs: [("readonly".to_string(), v.to_string())].into(),
            ..Default::default()
        };
        assert!(is_readonly(&with_readonly("")));
        assert!(is_readonly(&with_readonly("false")), "a present boolean attribute is true");
        assert!(!is_readonly(&Props::default()));
    }

    #[test]
    fn password_type_detection() {
        let with_type = |t: &str| Props {
            attrs: [( "type".to_string(), t.to_string())].into(),
            ..Default::default()
        };
        assert!(is_password(&with_type("password"), false));
        assert!(is_password(&with_type("Password"), false), "the type enumerated value is case-insensitive");
        assert!(!is_password(&with_type("text"), false));
        assert!(!is_password(&with_type("password"), true), "a textarea never masks");
        assert!(!is_password(&Props::default(), false));
    }

    #[test]
    fn controlled_value_rules() {
        // Typed "a" then "ab" (seq 2); JS's render of seq 1 arrives late and must be ignored.
        assert!(!accepts_value(&props("", 0), &props("a", 1), 2, "ab"));
        // JS caught up: same text, nothing to do.
        assert!(!accepts_value(&props("a", 1), &props("ab", 2), 2, "ab"));
        // JS transformed the latest edit (uppercase): apply it.
        assert!(accepts_value(&props("", 0), &props("A", 1), 1, "a"));
        // JS cleared the field after submit.
        assert!(accepts_value(&props("hello", 5), &props("", 5), 5, "hello"));
        // An unchanged defaultValue-style prop never clobbers typed text.
        assert!(!accepts_value(&props("x", 0), &props("x", 0), 3, "xyz"));
    }
}
