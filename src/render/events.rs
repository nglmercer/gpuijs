//! Pointer reporting, focus, and cancellation of native wheel actions.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use gpui::{
    Context, DispatchPhase, FileDropEvent, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, ScrollHandle, ScrollWheelEvent, Window, canvas, point,
    px,
};
use gpui::{MouseButton, NavigationDirection, ScrollDelta, StatefulInteractiveElement};
use serde_json::json;

use crate::css::cascade::{Computed, PSEUDO_TEXT};
use crate::css::props::AppRegion;
use crate::tree::{BODY, HTML};

use super::Bridge;
use super::Root;

impl Bridge {
    /// Pointer events no element reported, dispatched from `target` (else `<body>`),
    /// with `hit` the deepest element under the pointer when one was recorded.
    fn document_from(&self, mut extra: serde_json::Value, target: Option<u64>, hit: Option<u64>, events: &[&str]) {
        extra["events"] = json!(events);
        if let Some(target) = target {
            extra["target"] = json!(target);
        }
        let extra = with_hit(extra, hit);
        self.event(HTML, "document", extra);
    }

    /// One step of an OS file drag (`entered`/`pending`/`submit`/`exited`) for
    /// JS to turn into HTML5 drag events (see dnd.ts). `hit` is the deepest
    /// element under the pointer when one was recorded for the step.
    pub(super) fn filedrop(&self, window: &Window, phase: &str, paths: &[PathBuf], hit: Option<u64>) {
        let mut extra = at(window);
        extra["phase"] = json!(phase);
        extra["paths"] = json!(paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>());
        let extra = with_hit(extra, hit);
        self.event(HTML, "filedrop", extra);
    }
}

/// The modifier keys held, as a DOM event's `ctrlKey`/`metaKey`/`shiftKey`/`altKey`
/// (the same names the keyboard payload uses).
fn modifiers_json(m: &gpui::Modifiers) -> serde_json::Value {
    json!({ "ctrlKey": m.control, "metaKey": m.platform, "shiftKey": m.shift, "altKey": m.alt })
}

/// Where the pointer is, as a DOM event's `clientX`/`clientY`, with the modifiers
/// held (drag-and-drop negotiation and ordinary pointer handlers both read them).
pub(super) fn at(window: &Window) -> serde_json::Value {
    let p = window.mouse_position();
    let mut extra = json!({ "clientX": f32::from(p.x), "clientY": f32::from(p.y) });
    if let (Some(extra), Some(mods)) = (extra.as_object_mut(), modifiers_json(&window.modifiers()).as_object()) {
        extra.extend(mods.clone());
    }
    extra
}

fn dom_button(button: MouseButton) -> usize {
    match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Navigate(NavigationDirection::Back) => 3,
        MouseButton::Navigate(NavigationDirection::Forward) => 4,
    }
}

const BUTTON_MASKS: [u8; 5] = [1, 4, 2, 8, 16];

fn button_at(window: &Window, button: usize, buttons: u8, detail: usize) -> serde_json::Value {
    let mut extra = at(window);
    extra["button"] = json!(button);
    extra["buttons"] = json!(buttons);
    extra["detail"] = json!(detail);
    extra
}

fn with_pointer_event(mut extra: serde_json::Value, event: Option<&str>) -> serde_json::Value {
    extra["pointerEvent"] = json!(event);
    extra
}

fn move_at(window: &Window, buttons: u8, pressed: Option<MouseButton>) -> serde_json::Value {
    let mut extra = at(window);
    extra["button"] = json!(pressed.map_or(0, dom_button));
    extra["buttons"] = json!(buttons);
    let earlier = window.earlier_mouse_positions();
    if !earlier.is_empty() {
        extra["coalescedPositions"] = json!(
            earlier.iter().map(|p| [f32::from(p.x), f32::from(p.y)]).collect::<Vec<_>>()
        );
    }
    extra
}

/// The window-space `p` in the hit element's local layout space: inside a transformed
/// container the layout geometry the caret math compares against is untransformed, so
/// the press is inverse-mapped the way hit-testing already inverse-maps it for picking.
pub(super) fn layout_point(window: &Window, p: gpui::Point<Pixels>) -> gpui::Point<Pixels> {
    match window.inverse_transform_at(p) {
        Some(inverse) => inverse.apply(p),
        None => p,
    }
}

/// Adds `hit` — the deepest element under the pointer, wired or not — when known.
pub(super) fn with_hit(mut extra: serde_json::Value, hit: Option<u64>) -> serde_json::Value {
    if let Some(hit) = hit {
        extra["hit"] = json!(hit);
    }
    extra
}

/// Generated boxes hit the element that owns them.
fn pointer_target(window: &Window) -> Option<u64> {
    window.hover_target().map(|tag| tag & (PSEUDO_TEXT - 1))
}

/// The native hit for this event, or the element that handled it.
pub(super) fn deepest(hit: Option<u64>, reporter: u64) -> u64 {
    hit.unwrap_or(reporter)
}

/// The node pressed, plus the deepest hit for the current event.
fn pressed_at(mut extra: serde_json::Value, pressed: Option<u64>, hit: Option<u64>) -> serde_json::Value {
    if let Some(target) = pressed {
        extra["target"] = json!(target);
    }
    with_hit(extra, hit)
}

/// After each `E` reaches the window: what the host changed for it alone (a scroll) goes to the GPU
/// now; input JS heard of goes once JS has settled (see `Msg::Settled`).
fn present_after<E: gpui::MouseEvent>(window: &mut Window, bridge: &Bridge) {
    let bridge = bridge.clone();
    window.on_mouse_event(move |_: &E, phase, window, cx| {
        if phase == DispatchPhase::Capture {
            let bridge = bridge.clone();
            window.defer(cx, move |window, cx| {
                if !bridge.unsettled() {
                    window.draw_and_present_now(cx);
                }
            });
        }
    });
}

/// Per-press flags: whether this mouse event already went to JS (see `Root::boxed`).
#[derive(Default)]
pub(super) struct Reported {
    pub(super) scrollbar_drag: RefCell<Option<crate::scrollbar::Drag>>,
    pub(super) down: Cell<bool>,
    pub(super) up: Cell<bool>,
    pub(super) click: Cell<bool>,
    buttons: Cell<u8>,
    pointer_event: Cell<Option<&'static str>>,
    secondary_targets: [Cell<Option<u64>>; BUTTON_MASKS.len()],
    /// An element reported the current pointer move; `document` hears it from JS then.
    pub(super) moved: Cell<bool>,
    /// The innermost node under the current press: the target of a press no element reported.
    pub(super) down_target: Cell<Option<u64>>,
    /// The press consumed by the current primary release.
    released_press: Cell<Option<u64>>,
    /// The innermost hitbox at the current move or release, sampled during capture.
    pub(super) move_target: Cell<Option<u64>>,
    pub(super) up_target: Cell<Option<u64>>,
    /// The press is on a native `<select>`, which toggles its own list.
    pub(super) on_select: Cell<bool>,
    /// The innermost `app-region` box under the press took it (see `AppRegion`).
    pub(super) region: Cell<bool>,
    /// The innermost `dblclick` listener under a second click reported it.
    pub(super) dblclick: Cell<bool>,
    /// The innermost `wheel` listener under the pointer reported the current wheel event.
    pub(super) wheel: Cell<bool>,
    /// Seq of the wheel event being dispatched (assigned in capture, read by the reporting
    /// element's bubble listener, so JS answers for exactly that event).
    pub(super) wheel_seq: Cell<u64>,
    /// Whether any element in the current build listens for `wheel`. When none does, capture
    /// takes no snapshot and JS never answers, so scrolling is never deferred.
    pub(super) any_wheel: Cell<bool>,
    /// The press is in editable content, which keeps the focus it takes.
    pub(super) editing: Cell<bool>,
    /// A pointer press suppresses the focus indicator until the next keystroke.
    pub(super) pointer_focus: Cell<bool>,
    /// The current move/release is gpui's synthetic mouse event for an OS file
    /// drag (see the `filedrop` reporting in `render`): ordinary move/release
    /// reporting stays silent for it and JS hears a `filedrop` message instead.
    /// Set in capture, read by the reporting elements and the root's own
    /// document fallbacks.
    pub(super) ext_move: Cell<bool>,
    pub(super) ext_up: Cell<bool>,
    /// The reporting element of the current OS drag step when hit testing found no target.
    pub(super) ext_hit: Cell<Option<u64>>,
    /// An OS file drag is over the window: its paths (snapshotted while gpui's
    /// active drag holds them) and whether JS has heard `entered` for it yet.
    pub(super) ext_paths: RefCell<Option<Vec<PathBuf>>>,
    pub(super) ext_entered: Cell<bool>,
}

/// One dispatched wheel event's scroll snapshot: every scroll container's offset before gpui
/// applied this event's delta, by node id. Taken in capture (before any bubble-phase scroll
/// listener moves an offset), so a canceled wheel can be undone exactly.
pub(super) struct WheelPending {
    pub(super) seq: u64,
    pub(super) before: Vec<(u64, ScrollHandle, gpui::Point<Pixels>)>,
}

/// JS's answer for wheel `seq`. When canceled, subtract the delta gpui scrolled for it
/// (after − before; the after is the next snapshot's before, else the live offsets) from the
/// live offsets, and shift later snapshots by the same delta so their own deltas stay exact
/// when their answers land. The answered entry and every earlier one drop: earlier entries
/// were never dispatched to JS (JS answers in order), so their deltas stand. The after is
/// the snapshot *after the answered entry* (`pending[pos]` once it is removed), not the
/// queue front: an unreported wheel ahead of it (over a region nothing listens on) is
/// still queued there, and reading its older before as the after would subtract the wrong
/// delta and scroll farther instead of restoring.
pub(super) fn wheel_answer(pending: &mut VecDeque<WheelPending>, seq: u64, prevented: bool) -> bool {
    let Some(pos) = pending.iter().position(|p| p.seq == seq) else {
        return false;
    };
    let entry = pending.remove(pos).unwrap();
    let mut changed = false;
    if prevented {
        let next: HashMap<u64, gpui::Point<Pixels>> = pending
            .get(pos)
            .map(|p| p.before.iter().map(|(id, _, o)| (*id, *o)).collect())
            .unwrap_or_default();
        let mut delta: HashMap<u64, gpui::Point<Pixels>> = HashMap::new();
        for (id, handle, before) in &entry.before {
            let after = next.get(id).copied().unwrap_or_else(|| handle.offset());
            let d = point(after.x - before.x, after.y - before.y);
            if d.x != px(0.) || d.y != px(0.) {
                delta.insert(*id, d);
                let live = handle.offset();
                handle.set_offset(point(live.x - d.x, live.y - d.y));
            }
        }
        if !delta.is_empty() {
            changed = true;
            for later in pending.iter_mut().skip(pos) {
                for (id, _, o) in &mut later.before {
                    if let Some(d) = delta.get(id) {
                        o.x -= d.x;
                        o.y -= d.y;
                    }
                }
            }
        }
    }
    pending.drain(..pos);
    changed
}

/// gpui's key name -> the DOM's `KeyboardEvent.key`.
pub(super) fn dom_key(key: &str, typed: Option<&str>) -> String {
    if let Some(number) = key.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
        && (1..=24).contains(&number)
    {
        return format!("F{number}");
    }
    let named = match key {
        "escape" => "Escape",
        "enter" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "space" => " ",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "menu" | "contextmenu" => "ContextMenu",
        _ => return typed.filter(|t| !t.is_empty()).unwrap_or(key).to_owned(),
    };
    named.to_owned()
}

impl Root {
    pub(super) fn wire_box_actions<E: StatefulInteractiveElement>(
        &self, mut el: E, id: u64, c: &Computed, no_pointer: bool,
    ) -> E {
        let props = &self.tree.get(id).props;
        let disabled = self.tree.disabled_state(id) == Some(true);
        // A custom title bar: the innermost `app-region` box under a press decides. Dragging one
        // moves the window, and a double-click does what the system's title bar does.
        if let Some(region) = c.app_region
            && !no_pointer
        {
            let reported = self.reported.clone();
            el = el.on_mouse_down(MouseButton::Left, move |e, window, _| {
                if reported.region.replace(true) || region == AppRegion::NoDrag {
                    return;
                }
                match e.click_count {
                    2 => window.titlebar_double_click(),
                    _ => window.start_window_move(),
                }
            });
        }
        // JS bubbles events itself, so for each press only the innermost listener reports; the root
        // resets these flags as each event starts. Propagation is never stopped, so ancestors' gpui
        // clicks and the root's blur still see the press.
        if props.listens("click") && !disabled && !no_pointer {
            let (bridge, reported) = (self.bridge.clone(), self.reported.clone());
            let up_too = props.listens("mouseup");
            el = el.on_click(move |e, window, _| {
                if !e.standard_click() {
                    return;
                }
                if e.mouse_position().is_none() {
                    bridge.event(id, "click", json!({ "detail": 0 }));
                    return;
                }
                // gpui runs click before mouse-up listeners; browsers send pointerup first.
                let hit = Some(deepest(reported.up_target.get(), id));
                if reported.ext_up.get() && reported.ext_hit.get().is_none() {
                    reported.ext_hit.set(hit);
                }
                let Some(pressed) = reported.released_press.get() else {
                    return;
                };
                let init = button_at(window, 0, reported.buttons.get(), e.click_count());
                // An OS file drop's synthetic release reports as `filedrop`, never
                // as a mouseup/click (the flags still claim the event, below).
                if !reported.up.replace(true) && !reported.ext_up.get() {
                    let up = with_pointer_event(init.clone(), reported.pointer_event.get());
                    match up_too {
                        true => bridge.event(id, "mouseup", pressed_at(up, Some(pressed), hit)),
                        false => bridge.document_from(up, Some(pressed), hit, &["pointerup", "mouseup"]),
                    }
                }
                if !reported.click.replace(true) && !reported.ext_up.get() {
                    bridge.event(id, "click", pressed_at(init, Some(pressed), hit));
                }
            });
        }
        // gpui counts clicks: the second of a pair is a double-click.
        if props.listens("dblclick") && !disabled && !no_pointer {
            let (bridge, reported) = (self.bridge.clone(), self.reported.clone());
            el = el.on_click(move |e, window, cx| {
                if e.click_count() == 2 && e.standard_click() && !reported.ext_up.get()
                    && let Some(pressed) = reported.released_press.get()
                    && !reported.dblclick.replace(true)
                {
                    let hit = Some(deepest(reported.up_target.get(), id));
                    let init = button_at(window, 0, reported.buttons.get(), 2);
                    let init = pressed_at(init, Some(pressed), hit);
                    let bridge = bridge.clone();
                    // The release's document fallback can still owe JS a click.
                    window.defer(cx, move |_, _| bridge.event(id, "dblclick", init));
                }
            });
        }
        // A DOM wheel event's deltas: positive scrolls down and right, the opposite of gpui's.
        // Cancelable: capture snapshots every container's offset before gpui scrolls (see the
        // window wheel listener in `render`), and JS's answer (before its `settled`) undoes
        // gpui's delta when a handler called `preventDefault()` — `wheel_answer`.
        // A `copy`/`cut`/`paste` listener anywhere means the fields' clipboard defaults
        // defer to JS's answers (the event target bubbles to it even from another branch).
        if props.listens("copy") || props.listens("cut") || props.listens("paste") {
            self.clipboard_listening.set(true);
        }
        if props.listens("wheel") && !no_pointer {
            self.reported.any_wheel.set(true);
            let (bridge, reported) = (self.bridge.clone(), self.reported.clone());
            el = el.on_scroll_wheel(move |e, window, _| {
                if reported.wheel.replace(true) {
                    return;
                }
                let (dx, dy, mode) = match e.delta {
                    ScrollDelta::Pixels(p) => (-f32::from(p.x), -f32::from(p.y), 0),
                    ScrollDelta::Lines(p) => (-p.x, -p.y, 1),
                };
                let mut init = at(window);
                init["deltaX"] = json!(dx);
                init["deltaY"] = json!(dy);
                init["deltaMode"] = json!(mode);
                if reported.wheel_seq.get() > 0 {
                    init["seq"] = json!(reported.wheel_seq.get());
                }
                let target = window
                    .hover_target_ignoring(crate::scrollbar::THUMB_HIT)
                    .map(|tag| tag & (PSEUDO_TEXT - 1));
                bridge.event(id, "wheel", with_hit(init, target));
            });
        }
        el
    }

    pub(super) fn wire_box_pointer<E: StatefulInteractiveElement>(&self, mut el: E, id: u64) -> E {
        let props = &self.tree.get(id).props;
        let disabled = self.tree.disabled_state(id) == Some(true);
        if props.listens("mousedown") && !disabled {
            let (bridge, reported) = (self.bridge.clone(), self.reported.clone());
            el = el.on_mouse_down(MouseButton::Left, move |e, window, _| {
                if !reported.down.replace(true) {
                    let init = button_at(window, 0, reported.buttons.get(), e.click_count);
                    let init = with_pointer_event(init, reported.pointer_event.get());
                    let target = reported.down_target.get();
                    bridge.event(id, "mousedown", pressed_at(init, target, target));
                }
            });
        }
        if self.is_editing_host(id) {
            el = self.editing_events(id, el);
        }
        if props.listens("mouseup") && !disabled {
            let (bridge, reported) = (self.bridge.clone(), self.reported.clone());
            el = el.on_mouse_up(MouseButton::Left, move |e, window, _| {
                let hit = Some(deepest(reported.up_target.get(), id));
                if reported.ext_up.get() && reported.ext_hit.get().is_none() {
                    reported.ext_hit.set(hit);
                }
                if !reported.up.replace(true) && !reported.ext_up.get() {
                    let init = button_at(window, 0, reported.buttons.get(), e.click_count);
                    let init = with_pointer_event(init, reported.pointer_event.get());
                    bridge.event(id, "mouseup", pressed_at(init, reported.released_press.get(), hit));
                }
            });
        }
        if props.listens("mousemove") {
            let (bridge, reported) = (self.bridge.clone(), self.reported.clone());
            // Bubbles from the innermost hovered element; only that one reports the move.
            el = el.on_mouse_move(move |e, window, _| {
                let hit = deepest(reported.move_target.get(), id);
                if reported.ext_move.get() && reported.ext_hit.get().is_none() {
                    reported.ext_hit.set(Some(hit));
                }
                if !reported.moved.replace(true) && !reported.ext_move.get() {
                    let init = move_at(window, reported.buttons.get(), e.pressed_button);
                    bridge.event(hit, "mousemove", with_hit(init, Some(hit)));
                }
            });
        }
        if props.listens("mouseenter") || props.listens("mouseleave") {
            let bridge = self.bridge.clone();
            let tracked = self.hovered.clone();
            el = el.on_hover(move |&hovered, window, _| {
                match hovered {
                    true => tracked.borrow_mut().insert(id),
                    false => tracked.borrow_mut().remove(&id),
                };
                let kind = if hovered { "mouseenter" } else { "mouseleave" };
                bridge.event(id, kind, at(window));
            });
        }
        el
    }

    /// Focus set from JS: a native input takes keyboard focus; other elements show `:focus` styles.
    pub(super) fn apply_focus(&mut self, target: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prev) = self.js_focused.take() {
            self.set_state(prev, |s| s.focused = false, cx);
        }
        let target = target.filter(|&id| {
            if self.tree.disabled_state(id) == Some(true) {
                self.bridge.event(id, "blur", json!({}));
                return false;
            }
            true
        });
        match target.and_then(|id| {
            self.inputs
                .get(&id)
                .map(|i| i.focus.clone())
                .or_else(|| self.ranges.get(&id).map(|r| r.focus.clone()))
        }) {
            Some(handle) => window.focus(&handle),
            None => {
                // An editing host takes typed text through `Root`'s input handler.
                match target.is_some_and(|id| self.is_editing_host(id)) {
                    true => window.focus(&self.edit_focus),
                    false => window.blur(),
                }
                if let Some(id) = target {
                    self.js_focused = Some(id);
                    self.set_state(id, |s| s.focused = true, cx);
                }
            }
        }
    }

    pub(super) fn set_pointer_focus(&mut self, pointer: bool, cx: &mut Context<Self>) {
        if self.reported.pointer_focus.replace(pointer) != pointer {
            self.bridge.event(HTML, "focusmodality", json!({ "pointerFocus": pointer }));
            cx.notify();
        }
    }

    pub(super) fn document_events(&self) -> gpui::Canvas<()> {
        let (down, up, pressed, moved, wheel) = (
            self.reported.clone(),
            self.reported.clone(),
            self.reported.clone(),
            self.reported.clone(),
            self.reported.clone(),
        );
        let (this, bridge) = (self.this.clone(), self.bridge.clone());
        let css_hover = self.has_css_hover();
        let (wheel_pending_cap, scrolls_cap) = (self.wheel_pending.clone(), self.scrolls.clone());
        let (bridge_up, bridge_move) = (self.bridge.clone(), self.bridge.clone());
        let (drag_move, drag_up) = (self.this.clone(), self.this.clone());
        let bridge_present = self.bridge.clone();
        // `document`'s view of the mouse: window-level listeners, so boxes that block the pointer
        // (overlays) can't hide events from it. Registered first, they see every event first in
        // the capture phase and last in the bubble phase.
        // A focused editing host's typed and composed text comes to `Root` (see `EntityInputHandler`).
        let typing = self
            .js_focused
            .filter(|&id| self.is_editing_host(id))
            .and_then(|_| self.this.upgrade())
            .map(|root| (self.edit_focus.clone(), root));
        let document = canvas(
            |_, _, _, _| {},
            move |bounds, _, window, cx| {
                if let Some((focus, root)) = typing {
                    window.handle_input(&focus, gpui::ElementInputHandler::new(bounds, root), cx);
                }
                if css_hover {
                    Self::install_css_hover_events(&this, window);
                }
                let (press_ended, press_interrupted) = (this.clone(), this.clone());
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| match phase {
                    DispatchPhase::Capture => {
                        if e.button == MouseButton::Left {
                            down.scrollbar_drag.take();
                            if window.hover_target().is_some_and(|tag| tag & crate::scrollbar::THUMB_HIT != 0) {
                                down.down_target.set(None);
                                return;
                            }
                        }
                        if !down.pointer_focus.get() {
                            let _ = this.update(cx, |root, cx| root.set_pointer_focus(true, cx));
                        }
                        let target = pointer_target(window);
                        let button = dom_button(e.button);
                        let buttons = down.buttons.get() | BUTTON_MASKS[button];
                        let before = down.buttons.replace(buttons);
                        let pointer = match before {
                            0 => Some("pointerdown"),
                            _ if before != buttons => Some("pointermove"),
                            _ => None,
                        };
                        down.pointer_event.set(pointer);
                        if e.button != MouseButton::Left {
                            let target = target.unwrap_or(BODY);
                            down.secondary_targets[button].set(Some(target));
                            let init = button_at(window, button, buttons, e.click_count);
                            bridge.event(target, "mousedown", with_pointer_event(init, pointer));
                            // A right press opens a context menu even if the up event goes to it.
                            if e.button == MouseButton::Right {
                                bridge.event(target, "contextmenu", button_at(window, button, buttons, 0));
                            }
                            return;
                        }
                        down.down.set(false);
                        let target = Some(target.unwrap_or(BODY));
                        let previous = down.down_target.replace(target);
                        let _ = this.update(cx, |root, cx| {
                            if root.svg_press_changes_overflow(target) || root.svg_press_changes_overflow(previous) {
                                cx.notify();
                            }
                        });
                        down.on_select.set(false);
                        down.region.set(false);
                        down.editing.set(false);
                        // `document` hears every press (Radix dismisses on outside presses). JS
                        // tells it right after an element's own events; ones no element reported
                        // are sent here once the press has gone everywhere.
                        let (down, bridge, count) = (down.clone(), bridge.clone(), e.click_count);
                        window.defer(cx, move |window, _| {
                            if !down.down.get() {
                                let target = down.down_target.get();
                                let init = button_at(window, 0, buttons, count);
                                let init = with_pointer_event(init, pointer);
                                bridge.document_from(init, target, target, &["pointerdown", "mousedown"]);
                            }
                        });
                    }
                    // A press that gets here missed every input. As a browser does, it focuses
                    // the nearest focusable element it landed on (a button, a link, a tabindex
                    // box) and blurs what had focus; off anything focusable, focus drops to the
                    // document. Native fields blur through `window.blur()` either way, so the
                    // keygrab leaves whichever input had it.
                    DispatchPhase::Bubble => {
                        if e.button != MouseButton::Left || pressed.editing.get() {
                            return;
                        }
                        window.blur();
                        let _ = this.update(cx, |root, cx| {
                            let focus = pressed.down_target.get().and_then(|id| root.tree.click_focusable(id));
                            let keep = root.js_focused.filter(|&focused| {
                                std::iter::successors(pressed.down_target.get(), |id| {
                                    root.tree.nodes.get(id).and_then(|node| node.parent)
                                })
                                .any(|id| id == focused)
                            });
                            let target = focus.or(keep);
                            root.blur_inputs(target, cx);
                            // Report only the net change and let JavaScript pair blur and focus
                            // itself: dispatched there, the two events carry each other as their
                            // `relatedTarget`, as a browser's do. A focus report for the new
                            // element blurs the previous one implicitly; a blur report only goes
                            // out when focus drops to the document altogether.
                            if root.js_focused != target
                                && let Some(id) = root.js_focused.take()
                            {
                                root.set_state(id, |s| s.focused = false, cx);
                                if target.is_none() {
                                    root.bridge.event(id, "blur", json!({}));
                                }
                            }
                            if let Some(id) = target.filter(|&id| root.js_focused != Some(id)) {
                                root.js_focused = Some(id);
                                root.set_state(id, |s| s.focused = true, cx);
                                root.bridge.event(id, "focus", json!({}));
                            }
                            // A press outside an open select's list dismisses it.
                            if !pressed.on_select.get() && root.open_select.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                });
                let bridge = bridge_up;
                window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if e.button == MouseButton::Left && let Some(drag) = up.scrollbar_drag.take() {
                        if drag.update(e.position) {
                            let _ = drag_up.update(cx, |_, cx| cx.notify());
                        }
                        cx.stop_propagation();
                        return;
                    }
                    let hit = pointer_target(window);
                    let button = dom_button(e.button);
                    let buttons = up.buttons.get() & !BUTTON_MASKS[button];
                    let before = up.buttons.replace(buttons);
                    let pointer = match buttons {
                        _ if before == buttons => None,
                        0 => Some("pointerup"),
                        _ => Some("pointermove"),
                    };
                    up.pointer_event.set(pointer);
                    if e.button != MouseButton::Left {
                        let target = hit.unwrap_or(BODY);
                        let init = button_at(window, button, buttons, e.click_count);
                        bridge.event(target, "mouseup", with_pointer_event(init.clone(), pointer));
                        if let Some(pressed) = up.secondary_targets[button].take() {
                            bridge.event(target, "auxclick", pressed_at(init, Some(pressed), Some(target)));
                        }
                        return;
                    }
                    up.up.set(false);
                    up.up_target.set(hit);
                    let pressed = up.down_target.take();
                    let _ = press_ended.update(cx, |root, cx| {
                        if root.svg_press_changes_overflow(pressed) {
                            cx.notify();
                        }
                    });
                    up.released_press.set(pressed);
                    up.click.set(false);
                    up.dblclick.set(false);
                    // gpui's synthetic release for an OS file drop: snapshot the
                    // paths now (dispatch clears the active drag when it ends)
                    // and report a `filedrop` submit instead of a release/click.
                    let ext_paths = cx.active_external_paths();
                    up.ext_up.set(ext_paths.is_some());
                    up.ext_hit.set(None);
                    if let Some(paths) = &ext_paths {
                        up.ext_paths.borrow_mut().replace(paths.clone());
                    }
                    let (up, bridge, count) = (up.clone(), bridge.clone(), e.click_count);
                    window.defer(cx, move |window, _| {
                        if up.ext_up.get() {
                            let paths = up.ext_paths.borrow().clone().unwrap_or_default();
                            bridge.filedrop(window, "submit", &paths, up.ext_hit.get().or_else(|| up.up_target.get()));
                            up.ext_entered.set(false);
                            up.ext_paths.borrow_mut().take();
                            return;
                        }
                        let mut events = Vec::new();
                        if !up.up.get() {
                            events.extend(["pointerup", "mouseup"]);
                        }
                        // A release no element turned into a click still clicks `document`
                        // (dismiss logic listens there), even after a drag off the pressed box.
                        if pressed.is_some() && !up.click.get() {
                            events.push("click");
                        }
                        // From the pressed box, with `hit` where the release actually landed:
                        // JS targets that click at their nearest common ancestor, as a browser
                        // does, so a drag off a submit button clicks the shared ancestor and
                        // does not submit, while a click there may still check a box or its
                        // label's radio when press and release share the label.
                        if !events.is_empty() {
                            let init = button_at(window, 0, buttons, count);
                            let init = with_pointer_event(init, pointer);
                            bridge.document_from(init, pressed, up.up_target.get(), &events);
                        }
                    });
                });
                // `document` tracks the pointer too (Radix keeps a tooltip open while the pointer
                // travels from its trigger to it). Moves no element reported are sent here, and
                // the flag is cleared for the next one.
                let bridge = bridge_move.clone();
                let moved_exit = moved.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    match phase {
                        // Save the native hit before any element reports this move.
                        DispatchPhase::Capture => {
                            if e.pressed_button == Some(MouseButton::Left) {
                                if let Some(drag) = moved.scrollbar_drag.borrow().as_ref() {
                                    if drag.update(e.position) {
                                        let _ = drag_move.update(cx, |_, cx| cx.notify());
                                    }
                                    cx.stop_propagation();
                                    return;
                                }
                            } else {
                                moved.scrollbar_drag.take();
                            }
                            // A menu or another window may have received the release.
                            if let Some(held) = e.pressed_button {
                                moved.buttons.set(moved.buttons.get() | BUTTON_MASKS[dom_button(held)]);
                            } else if moved.buttons.replace(0) != 0 {
                                let pressed = moved.down_target.take();
                                let _ = press_interrupted.update(cx, |root, cx| {
                                    if root.svg_press_changes_overflow(pressed) {
                                        cx.notify();
                                    }
                                });
                                for target in &moved.secondary_targets {
                                    target.set(None);
                                }
                            }
                            moved.move_target.set(pointer_target(window));
                            moved.ext_hit.set(None);
                            // gpui's synthetic move for an OS file drag: snapshot
                            // its paths, and report a `filedrop` step once the
                            // recorders have named the deepest hit (deferred,
                            // like the release's document fallback above).
                            let ext_paths = cx.active_external_paths();
                            moved.ext_move.set(ext_paths.is_some());
                            if let Some(paths) = &ext_paths {
                                moved.ext_paths.borrow_mut().replace(paths.clone());
                            }
                            if ext_paths.is_some() {
                                let (moved2, bridge2) = (moved.clone(), bridge.clone());
                                window.defer(cx, move |window, _| {
                                    let paths = moved2.ext_paths.borrow().clone().unwrap_or_default();
                                    let phase = if moved2.ext_entered.replace(true) { "pending" } else { "entered" };
                                    bridge2.filedrop(window, phase, &paths, moved2.ext_hit.get().or_else(|| moved2.move_target.get()));
                                });
                            }
                        }
                        DispatchPhase::Bubble => {
                            if !moved.moved.replace(false) && !moved.ext_move.get() {
                                let target = moved.move_target.get();
                                let init = move_at(window, moved.buttons.get(), e.pressed_button);
                                bridge.document_from(init, target, target, &["pointermove", "mousemove"]);
                            }
                        }
                    }
                });
                // The one file-drop step gpui does not turn into a mouse event:
                // leaving the window (`Exited`). Its active drag is already
                // cleared, so just end JS's session. (Entered/Pending/Submit
                // reach the move/release listeners above instead.)
                let bridge = bridge_move.clone();
                window.on_mouse_event(move |_: &FileDropEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let (moved, bridge) = (moved_exit.clone(), bridge.clone());
                    window.defer(cx, move |window, _| {
                        let was = moved.ext_entered.replace(false);
                        moved.ext_paths.borrow_mut().take();
                        if was {
                            bridge.filedrop(window, "exited", &[], None);
                        }
                    });
                });
                let wheel = wheel.clone();
                let (wheel_pending, scrolls_cap) = (wheel_pending_cap.clone(), scrolls_cap.clone());
                window.on_mouse_event(move |_: &ScrollWheelEvent, phase, _, _| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    wheel.wheel.set(false);
                    // Snapshot before gpui's bubble-phase scroll listeners move anything:
                    // if JS cancels this wheel, the host subtracts gpui's delta again
                    // (`wheel_answer`). Only when something listens for `wheel` — otherwise
                    // no JS answer comes and scrolling must not wait on one.
                    if wheel.any_wheel.get() {
                        let seq = wheel.wheel_seq.get() + 1;
                        wheel.wheel_seq.set(seq);
                        let before = scrolls_cap
                            .borrow()
                            .iter()
                            .map(|(&id, (handle, _))| (id, handle.clone(), handle.offset()))
                            .collect();
                        let mut pending = wheel_pending.borrow_mut();
                        pending.push_back(WheelPending { seq, before });
                        while pending.len() > 128 {
                            pending.pop_front();
                        }
                    }
                });
                present_after::<MouseDownEvent>(window, &bridge_present);
                present_after::<MouseUpEvent>(window, &bridge_present);
                present_after::<MouseMoveEvent>(window, &bridge_present);
                present_after::<ScrollWheelEvent>(window, &bridge_present);
                present_after::<FileDropEvent>(window, &bridge_present);
            },
        );
        document
    }
}

#[cfg(test)]
mod tests {
    use gpui::Modifiers;

    use super::*;

    #[test]
    fn pointer_payloads_carry_modifiers_and_the_deepest_hit() {
        // The host shape JS reads for drag negotiation / ordinary handlers.
        let mods = Modifiers { control: true, shift: true, alt: false, platform: true, function: false };
        assert_eq!(modifiers_json(&mods), serde_json::json!({ "ctrlKey": true, "metaKey": true, "shiftKey": true, "altKey": false }));
        assert_eq!(modifiers_json(&Modifiers::default()), serde_json::json!({ "ctrlKey": false, "metaKey": false, "shiftKey": false, "altKey": false }));
        // `hit` is present only when a recorder saw an element under the pointer,
        // and a wired reporter falls back to itself when none did.
        assert_eq!(with_hit(serde_json::json!({ "clientX": 1 }), Some(7))["hit"], serde_json::json!(7));
        assert!(with_hit(serde_json::json!({}), None).get("hit").is_none());
        assert_eq!(deepest(Some(7), 3), 7);
        assert_eq!(deepest(None, 3), 3);
    }

    #[test]
    fn a_canceled_wheel_undoes_only_its_own_scroll() {
        use gpui::ScrollHandle;
        use std::collections::VecDeque;
        // gpui offsets are negative down/right; a container scrolled −100 then −50 more.
        let handle = ScrollHandle::new();
        let off = |y: f32| gpui::point(px(0.), px(y));
        let mut pending: VecDeque<WheelPending> = VecDeque::new();
        pending.push_back(WheelPending { seq: 1, before: vec![(9, handle.clone(), off(0.))] });
        handle.set_offset(off(-100.));
        pending.push_back(WheelPending { seq: 2, before: vec![(9, handle.clone(), off(-100.))] });
        handle.set_offset(off(-150.));
        // Cancel the first: its −100 comes back out of the live offset, the second stands.
        wheel_answer(&mut pending, 1, true);
        assert_eq!(handle.offset(), off(-50.));
        // Cancel the second too: the first cancel shifted its snapshot, so exactly its
        // −50 is undone and the container is back at the top.
        wheel_answer(&mut pending, 2, true);
        assert_eq!(handle.offset(), off(0.));
        assert!(pending.is_empty());
        // An uncanceled wheel stands, and answering an unknown seq is a no-op.
        pending.push_back(WheelPending { seq: 3, before: vec![(9, handle.clone(), off(0.))] });
        handle.set_offset(off(-30.));
        wheel_answer(&mut pending, 99, true);
        assert_eq!(handle.offset(), off(-30.));
        wheel_answer(&mut pending, 3, false);
        assert_eq!(handle.offset(), off(-30.));
        assert!(pending.is_empty());
        // An unreported wheel ahead of the canceled one (JS never answers it, so its
        // snapshot is still queued): canceling a later wheel must end at that wheel's
        // own successor snapshot, not at the older queued one, or the undo subtracts
        // the wrong delta and scrolls farther instead of restoring.
        pending.push_back(WheelPending { seq: 4, before: vec![(9, handle.clone(), off(-30.))] });
        handle.set_offset(off(-130.));
        pending.push_back(WheelPending { seq: 5, before: vec![(9, handle.clone(), off(-130.))] });
        handle.set_offset(off(-180.));
        pending.push_back(WheelPending { seq: 6, before: vec![(9, handle.clone(), off(-180.))] });
        handle.set_offset(off(-210.));
        wheel_answer(&mut pending, 5, true);
        assert_eq!(handle.offset(), off(-160.));
        // The later snapshot shifted by the same -50, so canceling it undoes exactly
        // its own -30 and the unreported wheel's -100 stands.
        wheel_answer(&mut pending, 6, true);
        assert_eq!(handle.offset(), off(-130.));
        assert!(pending.is_empty());
    }
}
