use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    WordBreak,
    App, Bounds, Context, CursorStyle, ElementId, ElementInputHandler, Entity, Focusable,
    GlobalElementId, LayoutId, MouseButton, PaintQuad, Pixels, Point, Refineable, SharedString,
    Style, TextAlign, TextRun, TransformationMatrix, UnderlineStyle, Window, WrappedLine, div, fill, point, px, relative,
    size,
};

use crate::editing::clamp_range_to_text;

use super::{CONTEXT, TextInput, display_offset_for_content, is_button_input, is_color, is_file, is_number, masked_text, picker};

/// The label a button input draws. Empty submit/reset values fall back to Chrome's default
/// labels; `button` has none.
fn button_label(input: &TextInput) -> Option<SharedString> {
    if !is_button_input(&input.props) {
        return None;
    }
    let kind = input.props.attrs.get("type")?.trim().to_ascii_lowercase();
    Some(if !input.content.is_empty() {
        input.content.clone()
    } else if input.props.value.is_none() {
        SharedString::from(match kind.as_str() {
            "submit" => "Submit",
            "reset" => "Reset",
            _ => "",
        })
    } else {
        SharedString::from("")
    })
}

/// The shaped text: one wrapped line per `\n`-separated line, with its byte offset and top.
#[derive(Clone)]
pub(super) struct Layout {
    lines: Vec<(usize, Pixels, WrappedLine)>,
    pub(super) line_height: Pixels,
}

impl Layout {
    fn line_of(&self, ix: usize) -> Option<&(usize, Pixels, WrappedLine)> {
        self.lines.iter().rev().find(|(start, ..)| *start <= ix)
    }

    /// The top left of the caret before byte `ix`.
    pub(super) fn position(&self, ix: usize) -> Point<Pixels> {
        let Some((start, top, line)) = self.line_of(ix) else {
            return Point::default();
        };
        let at = line.position_for_index(ix - start, self.line_height).unwrap_or_default();
        point(at.x, at.y + *top)
    }

    /// The byte offset closest to `p`.
    pub(super) fn index(&self, p: Point<Pixels>) -> usize {
        let Some((start, top, line)) =
            self.lines.iter().rev().find(|(_, top, _)| *top <= p.y).or(self.lines.first())
        else {
            return 0;
        };
        let height = line.size(self.line_height).height;
        let y = (p.y - *top).clamp(px(0.0), (height - px(1.0)).max(px(0.0)));
        start + line.closest_index_for_position(point(p.x, y), self.line_height).unwrap_or_else(|ix| ix)
    }
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    layout: Option<Layout>,
    cursor: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
    transform: Option<TransformationMatrix>,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let mut style = Style::default();
        // The box's size when it has one; else the field's own, as browsers size them.
        style.size.width = relative(1.).into();
        style.size.height = match input.multiline {
            true => relative(1.).into(),
            false => window.line_height().into(),
        };
        let attr = |k: &str, default: f32| {
            input.props.attrs.get(k).and_then(|v| v.trim().parse::<f32>().ok()).filter(|n| *n > 0.0).unwrap_or(default)
        };
        let text = window.text_style();
        let font_size = text.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        // shortcut: average character widths, 0.55em (sans) and 0.6em (monospace), not the font's.
        let width = match input.multiline {
            // Chrome counts a scrollbar's width in.
            true => font_size * 0.6 * attr("cols", 20.0) + px(15.0),
            // Chrome's size=20 text field is 8px wider per character plus its fixed inner
            // control padding. (File inputs ignore `size`; their fixed intrinsic width is in the UA sheet.)
            false => font_size * 0.6 * attr("size", 20.0) + px(10.5) - if is_number(&input.props) && input.native_appearance.get() { px(15.0) } else { px(0.0) },
        };
        let rows = attr("rows", 2.0);
        let (multiline, grows) = (input.multiline, input.grows.get());
        let content = input.content.clone();
        let measured_content = button_label(input).unwrap_or_else(|| content.clone());
        let run = text.to_run(measured_content.len());
        let button = is_button_input(&input.props);
        let layout = window.request_measured_layout(style, move |known, _, window, _| {
            let width = known.width.unwrap_or_else(|| {
                if button {
                    window
                        .text_system()
                        .shape_text(measured_content.clone(), font_size, std::slice::from_ref(&run), None, None)
                        .ok()
                        .and_then(|lines| lines.first().map(|line| line.width()))
                        .unwrap_or(width)
                        + px(6.0)
                } else {
                    width
                }
            });
            let height = known.height.unwrap_or_else(|| match (multiline, grows) {
                (false, _) => line_height,
                (true, false) => line_height * rows,
                (true, true) => {
                    let lines = window
                        .text_system()
                        .shape_text(content.clone(), font_size, std::slice::from_ref(&run), Some(width), None)
                        .map_or(1, |l| l.iter().map(|l| l.wrap_boundaries().len() + 1).sum::<usize>());
                    line_height * lines.max(1) as f32
                }
            });
            size(width, height)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        // Ranges are kept valid against the content they were made in; sanitize the copies
        // anyway, so nothing here can split the shown text mid-char after a value change.
        let selected_range = clamp_range_to_text(&content, input.selected_range.clone());
        let marked_range = input.marked_range.as_ref().map(|m| clamp_range_to_text(&content, m.clone()));
        let cursor = input.cursor_offset();
        let style = window.text_style();

        // The shown text and its style: placeholder text (in its `::placeholder` style when a
        // rule sets one, else the field color at half opacity), bullets for a password field
        // (the value keeps the real text; only this display is masked, and offsets into it are
        // mapped by `display_offset_for_content`), else the value itself.
        let masked = input.is_masked();
        let (display_text, text_color, shown) = if is_color(&input.props) {
            (SharedString::from(""), style.color, style.clone())
        } else if let Some(label) = button_label(input) {
            (label, style.color, style.clone())
        } else if content.is_empty() && is_file(&input.props) {
            // A file input has no editable placeholder: its empty label is control text.
            (SharedString::from("No file chosen"), style.color, style.clone())
        } else if content.is_empty() {
            let placeholder = input.props.placeholder.clone().unwrap_or_default();
            let mut shown = style.clone();
            let mut color = style.color.opacity(0.5);
            if let Some(ph) = input.placeholder_style.borrow().clone() {
                if let Some(r) = &ph.text {
                    shown.refine(r);
                }
                color = ph.color.opacity(ph.opacity.unwrap_or(1.0));
            }
            (SharedString::from(placeholder), color, shown)
        } else if masked {
            (SharedString::from(masked_text(&content)), style.color, style.clone())
        } else {
            (content.clone(), style.color, style.clone())
        };
        // The marked/selected ranges in displayed-text offsets, for the runs and outlines below.
        let in_display = |r: &Range<usize>| {
            if masked {
                display_offset_for_content(&content, r.start)..display_offset_for_content(&content, r.end)
            } else {
                r.clone()
            }
        };
        let dselected = in_display(&selected_range);
        let dmarked = marked_range.as_ref().map(in_display);

        let run = TextRun {
            len: display_text.len(),
            font: shown.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
            letter_spacing: shown.letter_spacing,
            word_spacing: shown.word_spacing,
            word_break: WordBreak::Normal,
        };
        // Runs break at the marked (composing) and selected ranges: marked text is underlined,
        // selected text takes its `::selection` color when CSS sets one.
        let (sel_color, sel_bg) = input.selection_style.get().unwrap_or((None, None));
        let len = display_text.len();
        let mut cuts = vec![0, len];
        if let Some(m) = &dmarked {
            cuts.push(m.start.min(len));
            cuts.push(m.end.min(len));
        }
        if !dselected.is_empty() {
            cuts.push(dselected.start.min(len));
            cuts.push(dselected.end.min(len));
        }
        cuts.sort_unstable();
        cuts.dedup();
        let runs: Vec<TextRun> = cuts
            .windows(2)
            .filter_map(|w| {
                let (a, b) = (w[0], w[1]);
                if a >= b {
                    return None;
                }
                let in_marked = dmarked.as_ref().is_some_and(|m| a >= m.start && b <= m.end);
                let in_selected = !dselected.is_empty()
                    && a >= dselected.start
                    && b <= dselected.end;
                let color = if in_selected {
                    sel_color.unwrap_or(text_color)
                } else {
                    text_color
                };
                Some(TextRun {
                    len: b - a,
                    underline: in_marked.then(|| UnderlineStyle {
                        offset: None,
                        color: Some(color),
                        thickness: px(1.0),
                        wavy: false,
                        line_style: gpui::DecorationLineStyle::Solid,
                        overline: false,
                    }),
                    color,
                    ..run.clone()
                })
            })
            .collect();
        let runs = if runs.is_empty() { vec![run] } else { runs };

        let font_size = shown.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        // An `<input>` is one line: a newline in its value shows as a space (same byte length).
        let (text, wrap) = match input.multiline {
            true => (display_text, Some(bounds.size.width)),
            false => (display_text.replace('\n', " ").into(), None),
        };
        let shaped = window
            .text_system()
            .shape_text(text, font_size, &runs, wrap, None)
            .unwrap_or_default();
        let (mut start, mut top, mut lines) = (0, px(0.0), Vec::new());
        for line in shaped {
            let (len, height) = (line.len(), line.size(line_height).height);
            lines.push((start, top, line));
            (start, top) = (start + len + 1, top + height.max(line_height));
        }
        let layout = Layout { lines, line_height };

        let at = |ix: usize| bounds.origin + layout.position(ix);
        let (selection, cursor) = if is_file(&input.props) || is_button_input(&input.props) || is_color(&input.props) {
            (Vec::new(), None)
        } else if selected_range.is_empty() {
            let caret = Bounds::new(at(in_display(&(cursor..cursor)).start), size(px(1.), line_height));
            let caret_color = input.caret_color.get().unwrap_or(style.color);
            (Vec::new(), Some(fill(caret, caret_color)))
        } else {
            let (a, b) = (at(dselected.start), at(dselected.end));
            let highlight: gpui::Hsla = sel_bg.unwrap_or_else(|| gpui::rgba(0x3b82f640).into());
            let row = |y: Pixels, from: Pixels, to: Pixels| {
                fill(Bounds::from_corners(point(from, y), point(to, y + line_height)), highlight)
            };
            let mut rows = vec![];
            if a.y == b.y {
                rows.push(row(a.y, a.x, b.x));
            } else {
                rows.push(row(a.y, a.x, bounds.right()));
                let mut y = a.y + line_height;
                while y < b.y {
                    rows.push(row(y, bounds.left(), bounds.right()));
                    y += line_height;
                }
                rows.push(row(b.y, bounds.left(), b.x));
            }
            (rows, None)
        };
        PrepaintState {
            layout: Some(layout),
            cursor,
            selection,
            transform: window.prepaint_transform(),
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let resizing = self.input.read(cx).resizing.is_some();
        if resizing {
            let input = self.input.clone();
            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    input.update(cx, |input, cx| input.on_mouse_move(event, window, cx));
                }
            });
            let input = self.input.clone();
            window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    input.update(cx, |input, cx| input.on_mouse_up(event, window, cx));
                }
            });
        }
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        for selection in prepaint.selection.drain(..) {
            window.paint_quad(selection)
        }
        let layout = prepaint.layout.take().unwrap();
        for (_, top, line) in &layout.lines {
            let origin = bounds.origin + point(px(0.0), *top);
            let align = if is_button_input(&self.input.read(cx).props) { TextAlign::Center } else { TextAlign::Left };
            line.paint(origin, layout.line_height, align, None, window, cx)
                .ok();
        }

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(layout);
            input.last_bounds = Some(bounds);
            input.last_transform = prepaint.transform;
        });
    }
}

/// The browser number field's pair of step buttons. They are part of the control rather
/// than author-visible DOM: a press steps the value through the same input/change path the
/// arrow keys use, and the raw click still targets the input itself for JS.
fn number_spinner(id: u64, cx: &mut Context<TextInput>) -> impl IntoElement {
    let up = cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
        if !this.props.disabled {
            window.focus(&this.focus_handle);
            this.step_number(1.0, cx);
        }
        cx.stop_propagation();
    });
    let down = cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
        if !this.props.disabled {
            window.focus(&this.focus_handle);
            this.step_number(-1.0, cx);
        }
        cx.stop_propagation();
    });
    let button = |id, glyph: &'static str| {
        div()
            .id(id)
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::Arrow)
            .text_size(px(7.0))
            .text_color(gpui::rgba(0x00000099))
            .child(glyph)
    };
    div()
        .absolute()
        .top(px(1.0))
        .bottom(px(1.0))
        .right(px(1.0))
        .w(px(14.0))
        .flex()
        .flex_col()
        .overflow_hidden()
        .border_l_1()
        .border_color(gpui::rgba(0x00000026))
        .bg(gpui::rgba(0xf5f5f5cc))
        .child(button(("number-spin-up", id), "▲").on_mouse_down(MouseButton::Left, up))
        .child(div().h(px(1.0)).bg(gpui::rgba(0x00000026)))
        .child(button(("number-spin-down", id), "▼").on_mouse_down(MouseButton::Left, down))
}

/// The file input's control chrome. It is visual only: activation still goes through the
/// input's ordinary click path, so scripts see the same single click target as in a browser.
fn file_chrome() -> impl IntoElement {
    div()
        .flex_none()
        .mr(px(6.0))
        .px(px(7.0))
        .py(px(1.0))
        .rounded_sm()
        .border_1()
        .border_color(gpui::rgba(0x0000003a))
        .bg(gpui::rgb(0xf0f0f0))
        .text_size(px(11.0))
        .text_color(gpui::rgb(0x111111))
        .child("Choose File")
}

/// The textarea resize grip. Its diagonal lines are host chrome; pressing it drives the
/// resize gesture rather than placing a text caret.
fn resize_grip(input: &TextInput, cx: &mut Context<TextInput>) -> Option<impl IntoElement> {
    let mode = input.resize_mode()?;
    let cursor = match mode {
        lightningcss::properties::ui::Resize::Horizontal | lightningcss::properties::ui::Resize::Inline => CursorStyle::ResizeLeftRight,
        lightningcss::properties::ui::Resize::Vertical | lightningcss::properties::ui::Resize::Block => CursorStyle::ResizeUpDown,
        _ => CursorStyle::ResizeUpRightDownLeft,
    };
    let lines = gpui::canvas(
        |_, _, _, _| {},
        |bounds, _, window, _| {
            for offset in [3.0, 6.0, 9.0] {
                let mut path = gpui::PathBuilder::stroke(px(1.0));
                path.move_to(point(bounds.right() - px(1.5), bounds.bottom() - px(offset)));
                path.line_to(point(bounds.right() - px(offset), bounds.bottom() - px(1.5)));
                if let Ok(path) = path.build() {
                    window.paint_path(path, gpui::rgba(0x00000059));
                }
            }
        },
    );
    Some(
        div()
            .id(("textarea-resize", input.id))
            .absolute()
            .bottom(px(1.0))
            .right(px(1.0))
            .size(px(12.0))
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event, window, cx| this.start_resize(event, window, cx)))
            .on_mouse_move(cx.listener(|this, event, window, cx| this.on_mouse_move(event, window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, event, window, cx| this.on_mouse_up(event, window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, event, window, cx| this.on_mouse_up(event, window, cx)))
            .child(lines.absolute().size_full()),
    )
}

fn hex_color(text: &str) -> gpui::Rgba {
    let value = text
        .strip_prefix('#')
        .filter(|hex| hex.len() == 6)
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .unwrap_or(0);
    gpui::rgb(value)
}

/// The filled swatch of a color input, inset inside the control as Chrome's is.
fn color_swatch(input: &TextInput) -> impl IntoElement {
    let color = hex_color(&input.content);
    gpui::canvas(
        |_, _, _, _| {},
        move |bounds, _, window, _| {
            let inset = Bounds {
                origin: bounds.origin + point(px(3.0), px(3.0)),
                size: size(
                    (bounds.size.width - px(6.0)).max(px(0.0)),
                    (bounds.size.height - px(6.0)).max(px(0.0)),
                ),
            };
            window.paint_quad(
                fill(inset, color)
                    .border_widths(px(1.0))
                    .border_color(gpui::rgba(0x00000033)),
            );
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The dropdown indicator of date/time/datetime-local inputs, like the calendar and clock
/// icons Chrome shows at the control's trailing edge. Pressing it toggles the picker popup.
fn picker_indicator(input: &TextInput, cx: &mut Context<TextInput>) -> Option<impl IntoElement> {
    if input.props.disabled || !input.has_picker() || is_color(&input.props) {
        return None;
    }
    Some(
        div()
            .id(("picker-indicator", input.id))
            .absolute()
            .top(px(1.0))
            .bottom(px(1.0))
            .right(px(1.0))
            .w(px(16.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::Arrow)
            .text_size(px(8.0))
            .text_color(gpui::rgba(0x00000099))
            .child(if input.picker_open { "▴" } else { "▾" })
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                if !this.props.disabled {
                    window.focus(&this.focus_handle);
                    this.toggle_picker(cx);
                }
                cx.stop_propagation();
            })),
    )
}

/// Adds the text element and any control-internal chrome. The number trailing padding keeps
/// the value from painting underneath the spinner buttons.
fn finish_text_input<E: ParentElement>(el: E, input: &TextInput, spinner_visible: bool, cx: &mut Context<TextInput>) -> E {
    let el = if is_file(&input.props) { el.child(file_chrome()) } else { el };
    let el = if is_color(&input.props) { el.child(color_swatch(input)) } else { el };
    let el = el.child(TextElement { input: cx.entity() });
    let el = if let Some(indicator) = picker_indicator(input, cx) { el.child(indicator) } else { el };
    let el = if let Some(popup) = picker::picker_popup(input, cx) { el.child(popup) } else { el };
    if let Some(grip) = resize_grip(input, cx) {
        return el.child(grip);
    }
    if spinner_visible {
        return el.child(number_spinner(input.id, cx));
    }
    el
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The picker is chrome of the focused control: clicking anywhere else in the page blurs
        // the input, and the popup closes with it, as browser pickers do.
        if self.picker_open && !self.focus_handle.is_focused(window) {
            self.close_picker(cx);
        }
        let el = div().size_full().flex().relative().key_context(CONTEXT);
        let el = if self.multiline { el.items_start() } else { el.items_center() };
        let number = !self.multiline && is_number(&self.props) && self.native_appearance.get();
        let el = if number { el.pr(px(15.0)) } else { el };
        let has_indicator = !self.multiline && !self.props.disabled && self.has_picker() && !is_color(&self.props);
        let el = if has_indicator { el.pr(px(16.0)) } else { el };
        let spinner_visible = number && self.focus_handle.is_focused(window);
        if self.props.disabled {
            return finish_text_input(el, self, spinner_visible, cx);
        }
        let el = el
            .track_focus(&self.focus_handle(cx))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up));
        if self.inert.get() {
            return finish_text_input(el, self, spinner_visible, cx);
        }
        let el = el.cursor(if is_file(&self.props) || is_button_input(&self.props) || is_color(&self.props) { CursorStyle::Arrow } else { CursorStyle::IBeam })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move));
        finish_text_input(el, self, spinner_visible, cx)
    }
}
