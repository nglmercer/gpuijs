use std::cell::Cell;
use std::rc::Rc;

use gpui::actions;
use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, CursorStyle, FocusHandle, Focusable, Hsla, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Window, div, px, relative,
};
use serde_json::json;

use crate::protocol::Props;
use crate::render::Bridge;

use super::accepts_value;

actions!(
    range_input,
    [
        RangeStepBack,
        RangeStepForward,
        RangeHome,
        RangeEnd,
        RangePageBack,
        RangePageForward,
    ]
);

const RANGE_CONTEXT: &str = "RangeInput";

/// Keys for a native `<input type=range>`: arrows step, Home/End jump to the ends, and the
/// page keys step by ten, as browsers' sliders do.
pub fn range_bindings() -> Vec<KeyBinding> {
    let ctx = Some(RANGE_CONTEXT);
    vec![
        KeyBinding::new("left", RangeStepBack, ctx),
        KeyBinding::new("down", RangeStepBack, ctx),
        KeyBinding::new("right", RangeStepForward, ctx),
        KeyBinding::new("up", RangeStepForward, ctx),
        KeyBinding::new("home", RangeHome, ctx),
        KeyBinding::new("end", RangeEnd, ctx),
        KeyBinding::new("pageup", RangePageForward, ctx),
        KeyBinding::new("pagedown", RangePageBack, ctx),
    ]
}

/// A range's limits and step: browsers' defaults (0, 100, 1), an unparsable or non-positive
/// step is 1, and `step="any"` disables snapping (`None`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeSpec {
    pub min: f64,
    pub max: f64,
    pub step: Option<f64>,
}

fn range_spec(props: &Props) -> RangeSpec {
    let num = |k: &str| props.attrs.get(k).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
    let min = num("min").unwrap_or(0.0);
    let max = num("max").filter(|m| *m >= min).unwrap_or_else(|| if num("max").is_some() { min } else { 100.0 }.max(min));
    let step = match props.attrs.get("step").map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("any") => None,
        Some(raw) => raw.parse::<f64>().ok().filter(|s| *s > 0.0 && s.is_finite()).or(Some(1.0)),
        None => Some(1.0),
    };
    RangeSpec { min, max, step }
}

/// A range value clamped to [min, max] and snapped to the step grid anchored at min. An
/// off-lattice maximum is not an allowed value: past the end the largest in-range grid point
/// is used (`min=0 max=10 step=3` gives 9).
fn sanitize_range(spec: RangeSpec, value: f64) -> f64 {
    let value = if value.is_finite() { value } else { (spec.min + spec.max) / 2.0 };
    let clamped = value.clamp(spec.min, spec.max);
    match spec.step {
        Some(step) if step > 0.0 => {
            let mut snapped = spec.min + ((clamped - spec.min) / step).round() * step;
            if snapped > spec.max {
                snapped = spec.min + ((spec.max - spec.min) / step).floor() * step;
            }
            snapped.max(spec.min)
        }
        _ => clamped,
    }
}

/// The sanitized value a range field shows for a raw `value` prop: an unparsable value is the
/// midpoint (snapped), as in a browser.
/// A keyboard step on a range: the next lattice point in the step direction, then any
/// further steps, with the ends clamped to lattice points. Unlike value sanitization this
/// never stops on an off-lattice maximum (`min=0 max=10 step=3` steps end at 9).
fn stepped_range_value(spec: RangeSpec, value: f64, steps: f64) -> f64 {
    let Some(step) = spec.step.filter(|step| *step > 0.0) else {
        return (value + steps).clamp(spec.min, spec.max);
    };
    if steps == 0.0 {
        return value.clamp(spec.min, spec.max);
    }
    let quotient = (value - spec.min) / step;
    let near = quotient.round();
    let integral = if (quotient - near).abs() < 1e-9 {
        near
    } else if steps > 0.0 {
        quotient.floor()
    } else {
        quotient.ceil()
    };
    let mut target = spec.min + (integral + steps) * step;
    if target > spec.max {
        target = spec.min + ((spec.max - spec.min) / step).floor() * step;
    }
    if target < spec.min {
        target = spec.min;
    }
    target.clamp(spec.min, spec.max)
}

fn sanitize_range_value(props: &Props, raw: Option<&str>) -> f64 {
    let spec = range_spec(props);
    let parsed = raw.and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite());
    sanitize_range(spec, parsed.unwrap_or((spec.min + spec.max) / 2.0))
}

/// A range value as its string form: an integer when whole, otherwise the shortest decimal
/// (step arithmetic dust like 0.30000000000004 is rounded away at 10 decimal places).
fn format_range_value(value: f64) -> String {
    let rounded = (value * 1e10).round() / 1e10;
    if rounded == 0.0 {
        return "0".into();
    }
    if rounded == rounded.trunc() && rounded.abs() < 9e15 {
        return format!("{}", rounded as i64);
    }
    let fixed = format!("{rounded:.10}");
    fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The value a slider shows after new props arrive: a fresh JS value overtakes the shown one
/// (the `accepts_value` rule), and a limits/step change re-derives the shown value from that
/// same (unchanged) controlled value under the new limits. Re-sanitizing the shown value
/// instead would lose it: tightened limits clamp the thumb, and relaxed limits would then
/// leave it clamped while JS's value getter — which sanitizes the controlled value under the
/// current limits on every read — reports the original. A render older than the last step
/// reported (`seq` behind) is stale and never re-derives, so a drag awaiting JS is kept
/// (re-sanitized, as before). With no value at all and nothing reported yet, the shown value
/// is the midpoint, which likewise re-derives under the new limits.
fn range_value_after_props(old: &Props, new: &Props, sent_seq: u64, shown: f64) -> f64 {
    if accepts_value(old, new, sent_seq, &format_range_value(shown)) {
        return sanitize_range_value(new, new.value.as_deref());
    }
    if new.seq.unwrap_or(0) >= sent_seq && range_spec(old) != range_spec(new) {
        match &new.value {
            Some(_) => return sanitize_range_value(new, new.value.as_deref()),
            None if sent_seq == 0 => return sanitize_range_value(new, None),
            None => {}
        }
    }
    sanitize_range(range_spec(new), shown)
}

/// The thumb's width in px: its center travels the track less this much, as in Chrome's slider.
const RANGE_THUMB: f32 = 14.5;

/// A native `<input type=range>`: a slider the host paints and moves itself, so dragging and
/// the arrow keys never wait on JS (a stepped `change`, with the new value and seq, is all JS
/// hears). State is persistent across rebuilds: a controlled slider re-rendering mid-drag
/// keeps its drag, which closures rebuilt per frame would lose.
pub struct RangeInput {
    id: u64,
    bridge: Bridge,
    props: Props,
    seq: u64,
    focus: FocusHandle,
    /// The sanitized value shown (see `sanitize_range`); the string form is what JS reads.
    value: f64,
    dragging: bool,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// `accent-color`, set by the root as it builds the field's box.
    pub accent: Rc<Cell<Option<Hsla>>>,
    /// Whether `appearance` leaves the native track visible (the thumb still is).
    pub native_appearance: Rc<Cell<bool>>,
    /// `pointer-events: none`, set likewise.
    pub inert: Rc<Cell<bool>>,
}

impl RangeInput {
    pub fn new(id: u64, props: Props, bridge: Bridge, cx: &mut Context<Self>) -> Self {
        let value = sanitize_range_value(&props, props.value.as_deref());
        RangeInput {
            id,
            bridge,
            value,
            props,
            seq: 0,
            focus: cx.focus_handle(),
            dragging: false,
            bounds: Rc::default(),
            accent: Rc::default(),
            native_appearance: Rc::new(Cell::new(true)),
            inert: Rc::default(),
        }
    }

    pub fn set_props(&mut self, props: Props, cx: &mut Context<Self>) {
        // See `range_value_after_props`: fresh values and limits changes track the controlled
        // value under the current limits; only a stale render keeps (re-sanitized) shown value.
        let next = range_value_after_props(&self.props, &props, self.seq, self.value);
        if next != self.value {
            self.value = next;
            cx.notify();
        }
        self.props = props;
    }

    fn spec(&self) -> RangeSpec {
        range_spec(&self.props)
    }

    fn readonly(&self) -> bool {
        // Boolean HTML attribute: presence alone makes the control readonly.
        self.props.attrs.contains_key("readonly")
    }

    /// Whether a press or key may change the value: not disabled (unfocusable), not readonly
    /// (focusable, but arrows and drags do nothing).
    fn interactive(&self) -> bool {
        !self.props.disabled && !self.readonly()
    }

    fn edited(&mut self) {
        self.seq += 1;
        self.bridge.event(
            self.id,
            "change",
            json!({ "value": format_range_value(self.value), "seq": self.seq }),
        );
    }

    fn set_value(&mut self, value: f64, cx: &mut Context<Self>) {
        if !self.interactive() {
            return;
        }
        let value = sanitize_range(self.spec(), value);
        if value != self.value {
            self.value = value;
            self.edited();
            cx.notify();
        }
    }

    fn step(&mut self, steps: f64, cx: &mut Context<Self>) {
        // With `step="any"` the arrows still move by 1, as in a browser.
        self.set_value(stepped_range_value(self.spec(), self.value, steps), cx);
    }

    fn step_back(&mut self, _: &RangeStepBack, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1.0, cx)
    }

    fn step_forward(&mut self, _: &RangeStepForward, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1.0, cx)
    }

    fn page_back(&mut self, _: &RangePageBack, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-10.0, cx)
    }

    fn page_forward(&mut self, _: &RangePageForward, _: &mut Window, cx: &mut Context<Self>) {
        self.step(10.0, cx)
    }

    fn home(&mut self, _: &RangeHome, _: &mut Window, cx: &mut Context<Self>) {
        let min = self.spec().min;
        self.set_value(min, cx)
    }

    fn end(&mut self, _: &RangeEnd, _: &mut Window, cx: &mut Context<Self>) {
        let max = self.spec().max;
        self.set_value(max, cx)
    }

    /// The value at window x: the thumb's center travels the track less its own width.
    fn value_at(&self, x: Pixels) -> Option<f64> {
        let bounds = self.bounds.get()?;
        let spec = self.spec();
        let f = ((x - bounds.left() - px(RANGE_THUMB) / 2.0) / (bounds.size.width - px(RANGE_THUMB)).max(px(1.0)))
            .clamp(0.0, 1.0);
        Some(spec.min + f64::from(f) * (spec.max - spec.min))
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        if !self.interactive() {
            return;
        }
        self.dragging = true;
        if let Some(value) = self.value_at(event.position.x) {
            self.set_value(value, cx);
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging
            && let Some(value) = self.value_at(event.position.x)
        {
            self.set_value(value, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.dragging = false;
    }
}

impl Render for RangeInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = self.spec();
        let at = if spec.max > spec.min {
            ((self.value - spec.min) / (spec.max - spec.min)).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let disabled = self.props.disabled;
        let ink: Hsla = if disabled {
            gpui::rgb(0xbdbdbd).into()
        } else {
            self.accent.get().unwrap_or_else(|| gpui::rgb(0x0075ff).into())
        };
        let thumb = px(RANGE_THUMB);
        let track = div()
            .absolute()
            .left_0()
            .right_0()
            .top(relative((1.0 - 0.47) / 2.0))
            .h(relative(0.47))
            .rounded_full()
            .overflow_hidden()
            .bg(gpui::rgb(0xefefef))
            .border(px(0.5))
            .border_color(gpui::rgb(0xb2b2b2))
            .child(div().h_full().w(relative(at)).bg(ink));
        let knob = div()
            .absolute()
            .top(relative(0.5))
            .mt(-thumb / 2.0)
            .left(relative(at))
            .ml(-thumb * at)
            .size(thumb)
            .rounded_full()
            .bg(ink)
            .border(px(0.5))
            .border_color(gpui::rgba(0x00000033));
        let bounds = self.bounds.clone();
        let drawn = div()
            .relative()
            .size_full()
            .children(self.native_appearance.get().then_some(track))
            .child(knob)
            .child(gpui::canvas(move |b, _, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full());
        if disabled {
            return div().size_full().child(drawn);
        }
        let control = div()
            .size_full()
            .key_context(RANGE_CONTEXT)
            .on_action(cx.listener(Self::step_back))
            .on_action(cx.listener(Self::step_forward))
            .on_action(cx.listener(Self::page_back))
            .on_action(cx.listener(Self::page_forward))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end));
        if self.inert.get() {
            // Register keyboard focus without Div's automatic focus-on-press hitbox.
            let focus = self.focus.clone();
            return control
                .on_children_prepainted(move |_, window, cx| window.set_focus_handle(&focus, cx))
                .child(drawn);
        }
        control
            .track_focus(&self.focus)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .cursor(CursorStyle::PointingHand)
            .child(drawn)
    }
}

impl Focusable for RangeInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_values_sanitize_and_format() {
        let spec = |min: f64, max: f64, step: Option<f64>| RangeSpec { min, max, step };
        // Defaults and midpoint.
        let plain = Props::default();
        assert_eq!(sanitize_range_value(&plain, None), 50.0);
        assert_eq!(sanitize_range_value(&plain, Some("abc")), 50.0);
        assert_eq!(sanitize_range_value(&plain, Some("250")), 100.0, "clamped to max");
        assert_eq!(sanitize_range_value(&plain, Some("-5")), 0.0, "clamped to min");
        // Snapping to a step grid anchored at min; an off-lattice maximum is not allowed.
        assert_eq!(sanitize_range(spec(0.0, 100.0, Some(3.0)), 10.0), 9.0);
        assert_eq!(sanitize_range(spec(0.0, 10.0, Some(6.0)), 10.0), 6.0, "an off-lattice max snaps down the grid");
        assert_eq!(sanitize_range(spec(0.0, 10.0, Some(3.0)), 10.0), 9.0, "max itself must still fit the grid");
        assert_eq!(sanitize_range(spec(0.0, 10.0, Some(3.0)), 250.0), 9.0, "past max clamps to the last grid point");
        assert_eq!(sanitize_range(spec(0.0, 5.0, Some(3.0)), 4.6), 3.0, "a nearest point past max is not allowed");
        assert_eq!(sanitize_range(spec(10.0, 90.0, Some(5.0)), 32.0), 30.0);
        assert_eq!(sanitize_range(spec(0.0, 1.0, None), 0.37), 0.37, "step=any does not snap");
        // Attrs drive the spec: step=any, a bad step is 1, max below min collapses to min.
        let attrs = |pairs: &[(&str, &str)]| Props {
            attrs: pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ..Default::default()
        };
        assert_eq!(range_spec(&attrs(&[("step", "any")])).step, None);
        assert_eq!(range_spec(&attrs(&[("step", "0")])).step, Some(1.0));
        assert_eq!(range_spec(&attrs(&[("step", "x")])).step, Some(1.0));
        assert_eq!(range_spec(&attrs(&[("min", "50"), ("max", "10")])).max, 50.0);
        assert_eq!(sanitize_range_value(&attrs(&[("min", "10"), ("max", "90"), ("step", "5")]), Some("32")), 30.0);
        // String forms: integers bare, fractions without float dust.
        assert_eq!(format_range_value(50.0), "50");
        assert_eq!(format_range_value(-0.0), "0");
        assert_eq!(format_range_value(0.30000000000000004), "0.3");
        assert_eq!(format_range_value(2.5), "2.5");
        assert_eq!(format_range_value(sanitize_range(spec(0.0, 1.0, Some(0.1)), 0.37)), "0.4");
    }

    #[test]
    fn range_keys_step_to_directional_lattice_points() {
        let spec = RangeSpec { min: 0.0, max: 10.0, step: Some(3.0) };
        assert_eq!(stepped_range_value(spec, 1.0, 1.0), 3.0);
        assert_eq!(stepped_range_value(spec, 2.0, -1.0), 0.0);
        assert_eq!(stepped_range_value(spec, 4.0, 1.0), 6.0);
        assert_eq!(stepped_range_value(spec, 4.0, -1.0), 3.0);
        assert_eq!(stepped_range_value(spec, 6.0, 1.0), 9.0);
        assert_eq!(stepped_range_value(spec, 9.0, 1.0), 9.0, "the off-lattice max is not a step");
        assert_eq!(stepped_range_value(spec, 9.0, -1.0), 6.0);
        let any = RangeSpec { step: None, ..spec };
        assert_eq!(stepped_range_value(any, 4.25, 1.0), 5.25);
    }

    #[test]
    fn slider_limits_tighten_then_relax_track_the_controlled_value() {
        // A controlled slider at 80 under max=100: tightening max to 50 clamps the shown
        // value, but relaxing it again must restore the controlled value — the thumb tracks
        // what JS's value getter (sanitizing the controlled value under current limits)
        // reports, in both directions.
        let slider = |value: Option<&str>, max: f64, step: Option<f64>, seq: u64| {
            let mut attrs: Vec<(String, String)> = vec![
                ("type".into(), "range".into()),
                ("max".into(), max.to_string()),
            ];
            if let Some(step) = step {
                attrs.push(("step".into(), step.to_string()));
            }
            Props {
                attrs: attrs.into_iter().collect(),
                value: value.map(Into::into),
                seq: Some(seq),
                ..Default::default()
            }
        };
        let wide = slider(Some("80"), 100.0, None, 0);
        let shown = sanitize_range_value(&wide, wide.value.as_deref());
        assert_eq!(shown, 80.0);
        let tight = slider(Some("80"), 50.0, None, 0);
        let shown = range_value_after_props(&wide, &tight, 0, shown);
        assert_eq!(shown, 50.0, "tightened limits clamp the thumb");
        let relaxed = slider(Some("80"), 100.0, None, 0);
        assert_eq!(
            range_value_after_props(&tight, &relaxed, 0, shown),
            80.0,
            "relaxed limits restore the controlled value, not the clamped thumb position"
        );
        // A step change re-snaps the controlled value under the new grid.
        let stepped = slider(Some("83"), 100.0, Some(10.0), 0);
        assert_eq!(range_value_after_props(&wide, &stepped, 0, 83.0), 80.0);
        // A stale render (its seq is behind the last step reported) never re-derives: a
        // drag awaiting JS keeps its value, only re-sanitized under the new limits.
        assert_eq!(range_value_after_props(&tight, &relaxed, 3, 60.0), 60.0);
        assert_eq!(range_value_after_props(&wide, &tight, 3, 60.0), 50.0);
        // No controlled value and nothing reported yet: the midpoint tracks the limits.
        let none_wide = slider(None, 100.0, None, 0);
        let none_tight = slider(None, 50.0, None, 0);
        let mid = range_value_after_props(&none_wide, &none_tight, 0, 50.0);
        assert_eq!(mid, 25.0);
        assert_eq!(range_value_after_props(&none_tight, &none_wide, 0, mid), 50.0);
        // No controlled value after the user moved it: the native value stays authoritative.
        assert_eq!(range_value_after_props(&slider(None, 50.0, None, 2), &slider(None, 100.0, None, 2), 2, 25.0), 25.0);
    }
}
