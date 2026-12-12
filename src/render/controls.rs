use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AbsoluteLength, AnyElement, AppContext, Context, DefiniteLength, Div, Entity, FocusHandle,
    Focusable, ImageSource, InteractiveElement, IntoElement, Length, MouseButton, ObjectFit, ParentElement,
    Rgba, StatefulInteractiveElement, Styled, StyledImage, StyledText, Subscription,
    Window, div, img, point, px,
};
use serde_json::json;

use crate::css::cascade::Computed;
use crate::input::{RangeInput, TextInput};
use crate::protocol::Props;

use super::Root;
use super::images::{bg_image, css_image, mask_image, natural_size};

struct SelectOption {
    id: u64,
    value: String,
    label: String,
    disabled: bool,
}

/// Whether a node's `type` attribute is `expected`: HTML enumerated types are ASCII
/// case-insensitive (`type="Range"` is a slider, `type="SUBMIT"` a submit button), so
/// every host-side type check goes through this one normalization.
pub(super) fn type_is(props: &Props, expected: &str) -> bool {
    props.attrs.get("type").is_some_and(|t| t.trim().eq_ignore_ascii_case(expected))
}

/// Whether a JS selection write can be applied to a field's native entity right away: the
/// entity exists and was synced from the tree's current props. A field mounted by the commit
/// just before the write (no entity yet), or one whose value that commit changed (the entity
/// still holds the old text `sync_inputs` will replace at the next render), is not current:
/// applying then would drop the write or clamp it against stale text.
pub(super) fn selection_applies_now(entity_props: Option<&Props>, tree_props: Option<&Props>) -> bool {
    matches!((entity_props, tree_props), (Some(a), Some(b)) if a == b)
}

pub(super) struct Input {
    pub(super) entity: Entity<TextInput>,
    pub(super) focus: FocusHandle,
    /// The field's `inert` (see `TextInput`).
    pub(super) inert: Rc<Cell<bool>>,
    pub(super) placeholder_style: Rc<RefCell<Option<crate::css::cascade::PlaceholderStyle>>>,
    pub(super) selection_style: Rc<Cell<Option<(Option<gpui::Hsla>, Option<gpui::Hsla>)>>>,
    pub(super) caret_color: Rc<Cell<Option<gpui::Hsla>>>,
    pub(super) grows: Rc<Cell<bool>>,
    /// `resize`, set likewise.
    pub(super) resize: Rc<Cell<Option<lightningcss::properties::ui::Resize>>>,
    /// Whether native control chrome survives `appearance`, set likewise.
    pub(super) native_appearance: Rc<Cell<bool>>,
    _subscription: Subscription,
}

/// A native `<input type=range>` entity (see `RangeInput`), kept like `Input`.
pub(super) struct RangeEntry {
    pub(super) entity: Entity<RangeInput>,
    pub(super) focus: FocusHandle,
    pub(super) accent: Rc<Cell<Option<gpui::Hsla>>>,
    pub(super) native_appearance: Rc<Cell<bool>>,
    pub(super) inert: Rc<Cell<bool>>,
    _subscription: Subscription,
}

/// The native `<select>` chevron, tinted with the text color (dimmed when disabled).
/// It is host-drawn because a browser's arrow is not CSS: an author's `background`
/// shorthand must not erase it, while `appearance: none` still removes it.
fn select_chevron(c: &Computed, disabled: bool) -> Option<gpui::Img> {
    if !c.native_appearance || c.mask_image.is_some() || c.bg_image.is_some() {
        return None;
    }
    let ink = if disabled { c.color.opacity(0.3) } else { c.color };
    let rgba = Rgba::from(ink);
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (r, g, b) = (channel(rgba.r), channel(rgba.g), channel(rgba.b));
    let alpha = rgba.a.clamp(0.0, 1.0);
    let url = format!("data:image/svg+xml,%3csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 20 20'%3e%3cpath d='M6.5 8.5l3.5 3.5 3.5-3.5' fill='none' stroke='%23{r:02x}{g:02x}{b:02x}' stroke-opacity='{alpha:.2}' stroke-width='1.5' stroke-linecap='round' stroke-linejoin='round'/%3e%3c/svg%3e");
    let mut layer = img(css_image(&url)?)
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .object_fit(ObjectFit::Contain)
        .object_position(point(1.0, 0.5));
    layer.style().corner_radii = c.base.corner_radii.clone();
    Some(layer)
}

/// A progress, meter or range track: `height` of the box tall, centered, fully rounded, clipping
/// what fills it.
fn gauge_track(height: f32) -> Div {
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(gpui::relative((1.0 - height) / 2.0))
        .h(gpui::relative(height))
        .rounded_full()
        .overflow_hidden()
        .bg(gpui::rgb(0xefefef))
        .border(px(0.5))
        .border_color(gpui::rgb(0xb2b2b2))
}

impl Root {
    /// Keeps one native input entity per `<input>` node, pushing new props into it.
    pub(super) fn sync_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tree = &self.tree;
        // A field whose `type` flipped to a checkable/range kind in place stops being a text
        // field: its entity goes (the slider sync gives it a range entity instead).
        self.inputs.retain(|id, _| {
            tree.nodes.get(id).is_some_and(|node| {
                node.tag != "input"
                    || !(type_is(&node.props, "checkbox") || type_is(&node.props, "radio") || type_is(&node.props, "range"))
            })
        });
        self.states.retain(|id, _| tree.nodes.contains_key(id));
        self.animation_clocks
            .borrow_mut()
            .retain(|id, _| tree.nodes.contains_key(id));
        self.measured
            .borrow_mut()
            .retain(|id, _| tree.nodes.contains_key(id));
        self.hovered
            .borrow_mut()
            .retain(|id| tree.nodes.contains_key(id));
        // Inputs there were, and new ones: those among the nodes attached since the last restyle.
        let mut ids: Vec<u64> = self.inputs.keys().copied().collect();
        let mut stack = self.changes.attached.clone();
        while let Some(n) = stack.pop() {
            let Some(node) = tree.nodes.get(&n) else {
                continue;
            };
            // Checkboxes and radios are boxes; JS toggles them on click.
            let checkable = type_is(&node.props, "checkbox") || type_is(&node.props, "radio") || type_is(&node.props, "range");
            if matches!(node.tag.as_str(), "input" | "textarea")
                && !checkable
                && !self.inputs.contains_key(&n)
            {
                ids.push(n);
            }
            stack.extend(&node.children);
        }
        for id in ids {
            let mut props = tree.get(id).props.clone();
            props.disabled = tree.disabled_state(id) == Some(true);
            match self.inputs.get(&id) {
                Some(input) => input
                    .entity
                    .update(cx, |input, cx| input.set_props(props, cx)),
                None => {
                    let bridge = self.bridge.clone();
                    let multiline = tree.get(id).tag == "textarea";
                    let entity = cx.new(|cx| TextInput::new(id, props, multiline, bridge, cx));
                    {
                        let cell = self.clipboard_listening.clone();
                        entity.update(cx, |input, _| input.clipboard_listening = cell);
                    }
                    let (focus, inert) = (entity.read(cx).focus_handle(cx), entity.read(cx).inert.clone());
                    let placeholder_style = entity.read(cx).placeholder_style.clone();
                    let selection_style = entity.read(cx).selection_style.clone();
                    let caret_color = entity.read(cx).caret_color.clone();
                    let grows = entity.read(cx).grows.clone();
                    let resize = entity.read(cx).resize.clone();
                    let native_appearance = entity.read(cx).native_appearance.clone();
                    let _subscription = observe_control_focus(id, &focus, window, cx);
                    self.inputs.insert(
                        id,
                        Input {
                            entity,
                            focus,
                            inert,
                            placeholder_style,
                            selection_style,
                            caret_color,
                            grows,
                            resize,
                            native_appearance,
                            _subscription,
                        },
                    );
                }
            }
        }
    }

    /// Keeps one native slider entity per `<input type=range>` node, pushing new props into
    /// it (see `RangeInput`). Ranges discovered from newly attached subtrees and from props
    /// changes, so a `type` flipped to `range` in place gets one too.
    pub(super) fn sync_ranges(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tree = &self.tree;
        let is_range = |id: u64| {
            let node = tree.nodes.get(&id);
            node.is_some_and(|n| n.tag == "input" && type_is(&n.props, "range"))
        };
        self.ranges.retain(|id, _| is_range(*id));
        let mut ids: Vec<u64> = self.ranges.keys().copied().collect();
        let mut stack = self.changes.attached.clone();
        stack.extend(self.changes.props.iter().copied());
        while let Some(n) = stack.pop() {
            if is_range(n) && !ids.contains(&n) {
                ids.push(n);
            }
            if let Some(node) = tree.nodes.get(&n) {
                stack.extend(&node.children);
            }
        }
        for id in ids {
            let mut props = tree.get(id).props.clone();
            props.disabled = tree.disabled_state(id) == Some(true);
            match self.ranges.get(&id) {
                Some(range) => range.entity.update(cx, |range, cx| range.set_props(props, cx)),
                None => {
                    let bridge = self.bridge.clone();
                    let entity = cx.new(|cx| RangeInput::new(id, props, bridge, cx));
                    let (focus, accent, native_appearance, inert) = (
                        entity.read(cx).focus_handle(cx),
                        entity.read(cx).accent.clone(),
                        entity.read(cx).native_appearance.clone(),
                        entity.read(cx).inert.clone(),
                    );
                    let _subscription = observe_control_focus(id, &focus, window, cx);
                    self.ranges.insert(id, RangeEntry { entity, focus, accent, native_appearance, inert, _subscription });
                }
            }
        }
    }

    /// Applies selection writes deferred by `Msg::SetSelection` (see `pending_selections`):
    /// called right after `sync_inputs`, so each write clamps against the field's current
    /// text and lands before this frame builds (and before any following keystroke edits).
    pub(super) fn apply_pending_selections(&mut self, cx: &mut Context<Self>) {
        if self.pending_selections.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_selections);
        for (id, (start, end, backward)) in pending {
            // A field removed (or turned into a non-text control) since the write has no
            // entity to apply it to; the write goes with it.
            if let Some(input) = self.inputs.get(&id) {
                let entity = input.entity.clone();
                entity.update(cx, |input, cx| input.set_selection_utf16(start, end, backward, cx));
            }
        }
    }

    /// A `<progress>` or `<meter>`: its track filled to its value, in Chrome's colors; the fallback
    /// content inside isn't shown. An indeterminate progress shows the empty track.
    pub(super) fn gauge(&self, id: u64, c: &Computed) -> AnyElement {
        let node = self.tree.get(id);
        let num = |v: Option<&String>| v.and_then(|v| v.trim().parse::<f32>().ok());
        let attr = |k: &str| num(node.props.attrs.get(k));
        let meter = node.tag == "meter";
        let min = if meter { attr("min").unwrap_or(0.0) } else { 0.0 };
        let max = attr("max").filter(|m| *m > min).unwrap_or(min + 1.0);
        let value = num(node.props.value.as_ref()).map(|v| v.clamp(min, max));
        let el = self.boxed(id, c);
        let Some(value) = value else {
            return el.child(gauge_track(if meter { 0.3 } else { 0.4 })).into_any_element();
        };
        let color: gpui::Hsla = match meter {
            false => c.accent.unwrap_or_else(|| gpui::rgb(0x0075ff).into()),
            // The spec's regions: optimum, suboptimum, and even less good.
            true => {
                let low = attr("low").map_or(min, |l| l.clamp(min, max));
                let high = attr("high").map_or(max, |h| h.clamp(low, max));
                let optimum = attr("optimum").map_or((min + max) / 2.0, |o| o.clamp(min, max));
                let region = |v: f32| if v < low { 0u8 } else if v > high { 2 } else { 1 };
                let rgb = match region(optimum).abs_diff(region(value)) {
                    0 => 0x107c10,
                    1 => 0xffb900,
                    _ => 0xd83b01,
                };
                gpui::rgb(rgb).into()
            }
        };
        let bar = div().h_full().w(gpui::relative((value - min) / (max - min))).bg(color);
        el.child(gauge_track(if meter { 0.3 } else { 0.4 }).child(bar)).into_any_element()
    }

    /// A `<canvas>`: the pixels JS last drew, stretched over its box (`object-fit` applies), which
    /// is its `width` × `height` attributes in CSS px unless styled.
    pub(super) fn canvas(&self, id: u64, c: &Computed) -> AnyElement {
        let attrs = &self.tree.get(id).props.attrs;
        let attr = |k: &str, default| attrs.get(k).and_then(|v| v.trim().parse().ok()).unwrap_or(default);
        let mut el = self.boxed(id, c);
        natural_size(el.style(), (attr("width", 300.0), attr("height", 150.0)));
        match self.canvases.get(&id) {
            Some(image) => {
                let pixels = img(ImageSource::Render(image.clone())).object_fit(c.image.fit).size_full();
                el.child(pixels).into_any_element()
            }
            None => el.into_any_element(),
        }
    }

    /// A frame provider supplies pixels; the host never navigates or parses this element.
    pub(super) fn iframe(&self, id: u64, c: &Computed) -> AnyElement {
        let attrs = &self.tree.get(id).props.attrs;
        let attr = |key: &str, fallback: f32| {
            attrs
                .get(key)
                .and_then(|value| value.trim().parse::<u32>().ok())
                .map_or(fallback, |size| size as f32)
        };
        let mut el = self.boxed(id, c);
        let size = &mut el.style().size;
        for (dimension, fallback_size) in [
            (&mut size.width, attr("width", 300.0)),
            (&mut size.height, attr("height", 150.0)),
        ] {
            if matches!(dimension, None | Some(Length::Auto)) {
                *dimension = Some(px(fallback_size).into());
            }
        }
        if let Some(image) = self.canvases.get(&id) {
            el = el.child(
                img(ImageSource::Render(image.clone()))
                    .object_fit(ObjectFit::Fill)
                    .size_full(),
            );
        }
        el.into_any_element()
    }

    /// An `<input type=range>`: its slider entity (see `RangeInput`) in the styled box, which
    /// focuses the slider on a press and keeps the root from treating it as an outside press,
    /// as with text fields. Without an entity yet (the frame that discovers the node) the box
    /// is empty; `sync_ranges` makes one before the next build.
    pub(super) fn range(&self, id: u64, c: &Computed) -> AnyElement {
        let Some(range) = self.ranges.get(&id) else {
            return self.boxed(id, c).into_any_element();
        };
        range.inert.set(c.no_pointer);
        range.accent.set(c.accent);
        range.native_appearance.set(c.native_appearance);
        let el = self.boxed(id, c).child(range.entity.clone());
        if c.no_pointer || self.tree.disabled_state(id) == Some(true) {
            return el.into_any_element();
        }
        let (focus, this) = (range.focus.clone(), self.this.clone());
        let el = el.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&focus);
            let _ = this.update(cx, |root, cx| root.set_state(id, |s| s.focused = true, cx));
            cx.stop_propagation();
        });
        el.into_any_element()
    }

    /// A native `<select>`: the box shows the chosen option; a click opens the list as an overlay
    /// and picking one reports `change`, like the browser's own popup.
    pub(super) fn select(&self, id: u64, c: &Computed) -> AnyElement {
        let node = self.tree.get(id);
        let disabled = self.tree.disabled_state(id) == Some(true);
        let options: Vec<_> = node
            .children
            .iter()
            .flat_map(|&ch| match self.tree.get(ch).tag.as_str() {
                "optgroup" => self.tree.get(ch).children.clone(),
                _ => vec![ch],
            })
            .filter(|&o| self.tree.get(o).tag == "option")
            .map(|option_id| {
                let option = self.tree.get(option_id);
                let label: String = option
                    .children
                    .iter()
                    .filter_map(|&t| self.tree.get(t).text.clone())
                    .collect();
                SelectOption {
                    id: option_id,
                    value: option.props.value.clone().unwrap_or_else(|| label.clone()),
                    label: c.case.apply(&label).into_owned(),
                    disabled: self.tree.disabled_state(option_id) == Some(true),
                }
            })
            .collect();
        let chosen = options
            .iter()
            .find(|option| Some(&option.value) == node.props.value.as_ref())
            .or_else(|| options.iter().find(|option| !option.disabled))
            .map_or(String::new(), |option| option.label.clone());
        let this = self.this.clone();
        let mut el = self.boxed(id, c);
        // An author/mask image paints as before; otherwise the native chevron is host-drawn.
        // A browser's arrow is not CSS, so an author `background` shorthand can't erase it.
        if let Some(layer) = mask_image(c).or_else(|| bg_image(c)) {
            el = el.child(layer);
        } else if let Some(layer) = select_chevron(c, disabled) {
            el = el.child(layer);
        }
        // The chosen label sits at the start, vertically centered in the box, as a browser
        // lays out a select's value (the box's own flex/block alignment would leave it at
        // the top when the box is taller than the text). Browsers also inset the value a
        // few pixels past the padding edge (their internal select text indent), so with
        // no author padding-left the text doesn't sit flush against the border.
        let author_inset = match c.base.padding.left {
            Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(p))) => f32::from(p),
            Some(DefiniteLength::Absolute(AbsoluteLength::Rems(r))) => r.0 * crate::css::props::REM,
            _ => 0.0,
        };
        let label = div()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .pl(px((4.0 - author_inset).max(0.0)))
            .child(StyledText::new(chosen));
        let mut el = el.child(label);
        el.style().justify_content = Some(gpui::JustifyContent::FlexStart);
        // The popup wrapper below is `top: 100%` of this box: keep this box a containing
        // block for it even when CSS `position: static` dropped the style's position.
        if el.style().position.is_none() {
            el.style().position = Some(gpui::Position::Relative);
        }
        if !disabled {
            // Tells the root this press is the select's own, so it doesn't close the list first.
            let reported = self.reported.clone();
            el = el.on_mouse_down(MouseButton::Left, move |_, _, _| {
                reported.on_select.set(true)
            });
            el = el.on_click(move |_, _, cx| {
                let _ = this.update(cx, |root, cx| {
                    if root.tree.disabled_state(id) == Some(false) {
                        root.open_select = (root.open_select != Some(id)).then_some(id);
                        // A browser focuses the select it opens: `document.activeElement` is it and
                        // `:focus` styles apply. It has no native input handle, so it takes the
                        // script-focus slot, which a press elsewhere already blurs.
                        if root.js_focused != Some(id) {
                            if let Some(prev) = root.js_focused.take() {
                                root.set_state(prev, |s| s.focused = false, cx);
                            }
                            root.js_focused = Some(id);
                            root.set_state(id, |s| s.focused = true, cx);
                            root.bridge.event(id, "focus", json!({}));
                        }
                        cx.notify();
                    }
                });
            });
        }
        if !disabled && self.open_select == Some(id) {
            let mut list = div()
                .id(("options", id))
                .flex()
                .flex_col()
                .min_w(px(120.0))
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(c.color.opacity(0.15))
                .bg(c.backdrop)
                .text_color(c.color)
                .shadow_md()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            for option in options {
                let SelectOption {
                    id: option_id,
                    value,
                    label,
                    disabled,
                } = option;
                let item = div().id(("option", option_id)).px_2().py_1().rounded_sm().child(label);
                if disabled {
                    list = list.child(item.text_color(c.color.opacity(0.45)));
                    continue;
                }
                let this = self.this.clone();
                let hover = c.color.opacity(0.08);
                list = list.child(item.hover(move |s| s.bg(hover)).on_click(move |_, _, cx| {
                    let _ = this.update(cx, |root, cx| {
                        if root.open_select == Some(id)
                            && root.tree.disabled_state(option_id) == Some(false)
                        {
                            root.bridge.event(id, "change", json!({ "value": value }));
                            root.open_select = None;
                            cx.notify();
                        }
                    });
                    cx.stop_propagation();
                }));
            }
            // Anchored at the select's bottom-left corner, drawn above everything, kept inside the window.
            let popup = gpui::deferred(
                gpui::anchored()
                    .snap_to_window_with_margin(px(8.))
                    .child(div().mt_1().child(list)),
            )
            .with_priority(usize::MAX);
            el = el.child(div().absolute().left_0().top_full().child(popup));
        }
        el.into_any_element()
    }

    pub(super) fn clear_disabled_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let disabled = |id| self.tree.disabled_state(id) == Some(true);
        if self.open_select.is_some_and(disabled) {
            self.open_select = None;
        }
        if self.js_focused.is_some_and(disabled)
            && let Some(id) = self.js_focused.take()
        {
            self.set_state(id, |state| state.focused = false, cx);
            self.bridge.event(id, "blur", json!({}));
        }
        if window.focused(cx).is_some() {
            let mut controls = self.inputs.iter().map(|(&id, input)| (id, &input.focus))
                .chain(self.ranges.iter().map(|(&id, range)| (id, &range.focus)));
            if controls.any(|(id, focus)| {
                focus.is_focused(window) && self.tree.disabled_state(id) == Some(true)
            }) {
                window.blur();
            }
        }
    }

    fn focus_control(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(prev) = self.js_focused.take() {
            self.set_state(prev, |s| s.focused = false, cx);
        }
        self.set_state(id, |s| s.focused = true, cx);
        self.bridge.event(id, "focus", json!({}));
    }

    pub(super) fn blur_inputs(&mut self, keep: Option<u64>, cx: &mut Context<Self>) {
        let focused: Vec<u64> = self
            .states
            .iter()
            .filter(|&(id, s)| s.focused && Some(*id) != keep)
            .map(|(&id, _)| id)
            .collect();
        for id in focused {
            self.set_state(id, |s| s.focused = false, cx);
        }
    }
}

/// DOM focus belongs to the control within its document, regardless of OS window activation.
fn observe_control_focus(
    id: u64, handle: &FocusHandle, window: &mut Window, cx: &mut Context<Root>,
) -> Subscription {
    cx.observe_focus_target(handle, window, move |root, focused, _, cx| {
        if focused {
            root.focus_control(id, cx);
        } else {
            root.bridge.event(id, "blur", json!({}));
            root.set_state(id, |s| s.focused = false, cx);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn native_controls_keep_document_focus_in_an_inactive_window(cx: &mut gpui::TestAppContext) {
        use std::time::Instant;

        use crate::bench::WindowStart;
        use crate::protocol::{Msg, Op};
        use crate::tree::BODY;
        use super::super::Bridge;

        let (host, _client) = crate::ipc::IpcStream::pair().unwrap();
        let (_tx, rx) = futures::channel::mpsc::unbounded();
        let now = Instant::now();
        let start = WindowStart { received: now, requested: now };
        let (root, cx) = cx.add_window_view(|window, cx| {
            let sink = crate::ipc::IpcStream::null().unwrap();
            Root::new(Bridge::new(host), sink, rx, window, start, cx)
        });
        let mut slider = Props::default();
        slider.attrs.insert("type".into(), "range".into());
        root.update_in(cx, |root, _, cx| {
            root.handle(Msg::Commit { ops: vec![
                Op::El(2, "input".into(), Props::default()),
                Op::Append(BODY, 2),
                Op::El(3, "input".into(), slider.clone()),
                Op::Append(BODY, 3),
            ] }, cx);
            cx.notify();
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(window.is_window_active());
            window.draw_settled(cx).clear();
            let input = root.read(cx).inputs[&2].focus.clone();
            window.focus(&input);
            window.draw_settled(cx).clear();
            assert!(root.read(cx).states[&2].focused);
        });
        cx.deactivate_window();
        cx.update(|window, cx| {
            window.draw_settled(cx).clear();
            assert!(!window.is_window_active());
            assert!(root.read(cx).states[&2].focused);

            let slider = root.read(cx).ranges[&3].focus.clone();
            window.focus(&slider);
            window.draw_settled(cx).clear();
            assert!(!root.read(cx).states[&2].focused);
            assert!(root.read(cx).states[&3].focused);
        });

        slider.disabled = true;
        root.update_in(cx, |root, _, cx| {
            root.handle(Msg::Commit { ops: vec![Op::Set(3, slider)] }, cx);
            cx.notify();
        });
        cx.update(|window, cx| {
            window.draw_settled(cx).clear();
            assert!(window.focused(cx).is_none());
            assert!(!root.read(cx).states[&3].focused);
        });
    }

    #[test]
    fn input_types_read_case_insensitively_and_selections_wait_for_a_synced_field() {
        use crate::protocol::Props;
        let with_type = |t: &str| Props {
            attrs: [("type".to_string(), t.to_string())].into(),
            ..Default::default()
        };
        // HTML enumerated types are ASCII case-insensitive, everywhere they are checked.
        assert!(type_is(&with_type("range"), "range"));
        assert!(type_is(&with_type("Range"), "range"));
        assert!(type_is(&with_type(" RANGE "), "range"));
        assert!(type_is(&with_type("Checkbox"), "checkbox"));
        assert!(type_is(&with_type("SUBMIT"), "submit"));
        assert!(!type_is(&with_type("text"), "range"));
        assert!(!type_is(&Props::default(), "range"));

        // A selection write applies at once only to an entity synced from the tree's
        // current props: a newly mounted field (no entity) and a field whose value a
        // just-arrived commit changed (stale entity) must wait for `sync_inputs`.
        let fresh = Props { value: Some("new".into()), ..with_type("text") };
        let stale = Props { value: Some("old".into()), ..with_type("text") };
        assert!(selection_applies_now(Some(&fresh), Some(&fresh)));
        assert!(!selection_applies_now(Some(&stale), Some(&fresh)), "stale text would clamp the write wrongly");
        assert!(!selection_applies_now(None, Some(&fresh)), "a newly mounted field has no entity yet");
        assert!(!selection_applies_now(Some(&fresh), None));
    }
}
