//! Internal picker popups for color, date, time and datetime-local inputs. Browser-native
//! pickers are host chrome rather than page DOM: these panels are anchored below their input,
//! commit through the same `change` report typing uses, and close on blur, Escape or selection.

use std::rc::Rc;

use gpui::prelude::*;

use gpui::{
    Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, div, fill, linear_gradient,
    linear_color_stop, linear_gradient_stops, point, px, rgb, rgba, size,
};
use gpui::Bounds;

use super::{PickerDrag, TextInput};

/// The input types that open an internal picker from their indicator (or anywhere, for color).
pub fn picker_type(props: &crate::protocol::Props) -> Option<&'static str> {
    let t = props.attrs.get("type")?.trim();
    for kind in ["color", "date", "time", "datetime-local"] {
        if t.eq_ignore_ascii_case(kind) {
            return Some(kind);
        }
    }
    None
}

// --- color math ---

/// HSV (h 0..360, s/v 0..1) to 8-bit RGB.
pub fn hsv_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8,
    )
}

/// 8-bit RGB to HSV (h 0..360, s/v 0..1); hue is 0 for grays.
pub fn rgb_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h.rem_euclid(360.0), if max == 0.0 { 0.0 } else { d / max }, max)
}

pub fn parse_hex(text: &str) -> Option<(u8, u8, u8)> {
    let hex = text.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some(((value >> 16) as u8, (value >> 8) as u8, value as u8))
}

pub fn hex_of(rgb: (u8, u8, u8)) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb.0, rgb.1, rgb.2)
}

fn packed(rgb: (u8, u8, u8)) -> u32 {
    (rgb.0 as u32) << 16 | (rgb.1 as u32) << 8 | rgb.2 as u32
}

fn hue_hsla(h: f32) -> Hsla {
    gpui::hsla(h.rem_euclid(360.0) / 360.0, 1.0, 0.5, 1.0)
}

// --- date math (proleptic Gregorian, as HTML date values) ---

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => 30,
    }
}

/// Days since the civil epoch 1970-01-01 (Howard Hinnant's algorithm).
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The civil date some days after the epoch.
pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    ((if m <= 2 { y + 1 } else { y }) as i32, m, d)
}

/// 0 = Sunday … 6 = Saturday.
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    (days_from_civil(year, month, day) + 4).rem_euclid(7) as u32
}

/// Today's civil date from the system clock.
pub fn today() -> (i32, u32, u32) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    civil_from_days(secs.div_euclid(86400))
}

pub fn parse_date(text: &str) -> Option<(i32, u32, u32)> {
    let mut parts = text.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some((year, month, day))
}

pub fn parse_time(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.split(':');
    let hour: u32 = parts.next()?.parse().ok()?;
    let minute: u32 = parts.next()?.parse().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Some((hour, minute))
}

// --- rendering ---

const PANEL_BORDER: u32 = 0x00000026;

fn panel() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(rgba(PANEL_BORDER))
        .bg(rgb(0xffffff))
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The saturation/value square: white→hue horizontally, transparent→black vertically, with a
/// ring at the current position. Pressing or dragging updates the color live, as Chrome does.
fn sv_square(input: &TextInput, cx: &mut Context<TextInput>) -> gpui::Stateful<gpui::Div> {
    let hue = input.picker_hue;
    let rgb_now = parse_hex(&input.content).unwrap_or((0, 0, 0));
    let (_, sat, val) = rgb_hsv(rgb_now.0, rgb_now.1, rgb_now.2);
    let paint_cell = input.sv_bounds.clone();
    let indicator = gpui::canvas(
        move |bounds, _, _, _| {
            *paint_cell.borrow_mut() = Some(bounds);
        },
        move |bounds, _, window, _| {
            let x = bounds.origin.x + bounds.size.width * sat;
            let y = bounds.origin.y + bounds.size.height * (1.0 - val);
            for (radius, color) in [(px(6.0), rgba(0xffffffff)), (px(5.0), rgba(0x000000ff))] {
                let ring = Bounds {
                    origin: point(x - radius, y - radius),
                    size: size(radius * 2.0, radius * 2.0),
                };
                window.paint_quad(fill(ring, color).corner_radii(radius));
            }
            let inner = Bounds {
                origin: point(x - px(4.0), y - px(4.0)),
                size: size(px(8.0), px(8.0)),
            };
            window.paint_quad(fill(inner, rgb(packed(rgb_now))).corner_radii(px(4.0)));
        },
    )
    .absolute()
    .size_full();
    div()
        .id(("picker-sv", input.id))
        .relative()
        .h(px(110.0))
        .w_full()
        .rounded_sm()
        .overflow_hidden()
        .bg(linear_gradient(
            90.0,
            linear_color_stop(gpui::hsla(0.0, 0.0, 1.0, 1.0), 0.0),
            linear_color_stop(hue_hsla(hue), 1.0),
        ))
        .child(
            div()
                .absolute()
                .size_full()
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(rgba(0x00000000), 0.0),
                    linear_color_stop(rgb(0x000000), 1.0),
                )),
        )
        .child(indicator)
        .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| {
            this.picker_drag = Some(PickerDrag::Sv);
            this.pick_sv(event.position, cx);
            cx.stop_propagation();
        }))
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
            if this.picker_drag == Some(PickerDrag::Sv) {
                this.pick_sv(event.position, cx);
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.picker_drag == Some(PickerDrag::Sv) {
                this.picker_drag = None;
                cx.notify();
            }
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.picker_drag == Some(PickerDrag::Sv) {
                this.picker_drag = None;
                cx.notify();
            }
        }))
}

/// The hue strip: the rainbow gradient with a marker at the current hue.
fn hue_strip(input: &TextInput, cx: &mut Context<TextInput>) -> gpui::Stateful<gpui::Div> {
    let stops: Vec<_> = (0..=6).map(|i| linear_color_stop(hue_hsla(i as f32 * 60.0), i as f32 / 6.0)).collect();
    let paint_cell = input.hue_bounds.clone();
    let hue = input.picker_hue;
    let marker = gpui::canvas(
        move |bounds, _, _, _| {
            *paint_cell.borrow_mut() = Some(bounds);
        },
        move |bounds, _, window, _| {
            let x = bounds.origin.x + bounds.size.width * (hue / 360.0).clamp(0.0, 1.0);
            let strip = Bounds {
                origin: point(x - px(2.0), bounds.origin.y - px(1.0)),
                size: size(px(4.0), bounds.size.height + px(2.0)),
            };
            window.paint_quad(fill(strip, rgba(0xffffffff)).border_widths(px(1.0)).border_color(rgba(0x00000088)));
        },
    )
    .absolute()
    .size_full();
    div()
        .id(("picker-hue", input.id))
        .relative()
        .mt_2()
        .h(px(12.0))
        .w_full()
        .rounded_sm()
        .bg(linear_gradient_stops(90.0, &stops))
        .child(marker)
        .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| {
            this.picker_drag = Some(PickerDrag::Hue);
            this.pick_hue(event.position, cx);
            cx.stop_propagation();
        }))
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
            if this.picker_drag == Some(PickerDrag::Hue) {
                this.pick_hue(event.position, cx);
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.picker_drag == Some(PickerDrag::Hue) {
                this.picker_drag = None;
                cx.notify();
            }
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.picker_drag == Some(PickerDrag::Hue) {
                this.picker_drag = None;
                cx.notify();
            }
        }))
}

fn color_popup(input: &TextInput, cx: &mut Context<TextInput>) -> gpui::Div {
    let rgb_now = parse_hex(&input.content).unwrap_or((0, 0, 0));
    let hex = hex_of(rgb_now);
    let swatch = div()
        .size(px(20.0))
        .rounded_sm()
        .border_1()
        .border_color(rgba(PANEL_BORDER))
        .bg(rgb(packed(rgb_now)));
    panel()
        .w(px(190.0))
        .child(sv_square(input, cx))
        .child(hue_strip(input, cx))
        .child(
            div()
                .mt_2()
                .flex()
                .items_center()
                .gap_2()
                .child(swatch)
                .child(div().text_size(px(12.0)).text_color(rgb(0x111111)).child(hex)),
        )
}

/// A small clickable popup button.
fn picker_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    active: bool,
    cx: &mut Context<TextInput>,
    on_click: impl Fn(&mut TextInput, &mut Context<TextInput>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let mut item = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .cursor(gpui::CursorStyle::Arrow)
        .text_size(px(11.0))
        .text_color(rgb(0x111111))
        .child(label.into());
    if active {
        item = item.bg(rgb(0x1a73e8)).text_color(rgb(0xffffff));
    }
    item.hover(move |s| if active { s } else { s.bg(rgba(0x00000010)) })
        .on_mouse_down(MouseButton::Left, move |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, _, cx| {
            on_click(this, cx);
            cx.stop_propagation();
        }))
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];

/// One month calendar grid. `datetime` selects whether the committed value keeps a time part.
fn calendar(input: &TextInput, datetime: bool, cx: &mut Context<TextInput>) -> gpui::Div {
    let (view_year, view_month) = input.picker_view;
    let selected = if datetime {
        input.content.split('T').next().and_then(parse_date)
    } else {
        parse_date(&input.content)
    };
    let now = today();
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            picker_button(("picker-prev", input.id), "‹", false, cx, |this, cx| {
                if this.picker_view.1 == 1 {
                    this.picker_view = (this.picker_view.0 - 1, 12);
                } else {
                    this.picker_view.1 -= 1;
                }
                cx.notify();
            })
            .w(px(22.0))
            .h(px(20.0)),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(0x111111))
                .child(format!("{} {}", MONTHS[(view_month - 1) as usize], view_year)),
        )
        .child(
            picker_button(("picker-next", input.id), "›", false, cx, |this, cx| {
                if this.picker_view.1 == 12 {
                    this.picker_view = (this.picker_view.0 + 1, 1);
                } else {
                    this.picker_view.1 += 1;
                }
                cx.notify();
            })
            .w(px(22.0))
            .h(px(20.0)),
        );
    let mut grid = div().mt_1().flex().flex_col().gap(px(2.0));
    let mut week = div().flex().gap(px(2.0));
    for day in ["S", "M", "T", "W", "T", "F", "S"] {
        week = week.child(
            div()
                .w(px(24.0))
                .h(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.0))
                .text_color(rgba(0x00000088))
                .child(day),
        );
    }
    grid = grid.child(week);
    let first = weekday(view_year, view_month, 1);
    let count = days_in_month(view_year, view_month);
    let mut day = 1u32;
    for row in 0..6 {
        if day > count {
            break;
        }
        let mut week = div().flex().gap(px(2.0));
        for col in 0..7u32 {
            if (row == 0 && col < first) || day > count {
                week = week.child(div().w(px(24.0)).h(px(20.0)));
                continue;
            }
            let d = day;
            day += 1;
            let is_selected = selected == Some((view_year, view_month, d));
            let is_today = now == (view_year, view_month, d);
            let cell = picker_button(
                gpui::ElementId::named_usize("picker-day", (input.id * 64 + d as u64) as usize),
                format!("{d}"),
                is_selected,
                cx,
                move |this, cx| {
                    this.pick_day(view_year, view_month, d, cx);
                },
            )
            .w(px(24.0))
            .h(px(20.0));
            week = week.child(if is_today && !is_selected { cell.border_1().border_color(rgb(0x1a73e8)) } else { cell });
        }
        grid = grid.child(week);
    }
    div().flex().flex_col().child(header).child(grid)
}

/// Hour/minute stepper rows, committing each step live as browser pickers do.
fn time_rows(input: &TextInput, cx: &mut Context<TextInput>) -> gpui::Div {
    let (hour, minute) = input.picker_time;
    let mut rows = div().mt_1().flex().flex_col().gap_1();
    for (label, value, max, hour_row) in [("Hour", hour, 23u32, true), ("Minute", minute, 59, false)] {
        let step = Rc::new(move |this: &mut TextInput, delta: i64, cx: &mut Context<TextInput>| {
            let range = (max + 1) as i64;
            let current = if hour_row { this.picker_time.0 } else { this.picker_time.1 } as i64;
            let next = (current + delta).rem_euclid(range) as u32;
            if hour_row {
                this.picker_time.0 = next;
            } else {
                this.picker_time.1 = next;
            }
            this.commit_picker_time(cx);
        });
        let dec = step.clone();
        let inc = step.clone();
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().w(px(44.0)).text_size(px(11.0)).text_color(rgba(0x000000aa)).child(label))
                .child(
                    picker_button(
                        gpui::ElementId::named_usize("picker-dec", (input.id * 2 + hour_row as u64) as usize),
                        "−",
                        false,
                        cx,
                        move |this, cx| dec(this, -1, cx),
                    )
                    .w(px(20.0))
                    .h(px(18.0)),
                )
                .child(
                    div()
                        .w(px(28.0))
                        .flex()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(rgb(0x111111))
                        .child(format!("{value:02}")),
                )
                .child(
                    picker_button(
                        gpui::ElementId::named_usize("picker-inc", (input.id * 2 + hour_row as u64) as usize),
                        "+",
                        false,
                        cx,
                        move |this, cx| inc(this, 1, cx),
                    )
                    .w(px(20.0))
                    .h(px(18.0)),
                ),
        );
    }
    rows
}

/// The popup panel for this input's picker type, or None when closed or typeless.
pub fn picker_popup(input: &TextInput, cx: &mut Context<TextInput>) -> Option<gpui::Div> {
    if !input.picker_open {
        return None;
    }
    let kind = picker_type(&input.props)?;
    let body = match kind {
        "color" => color_popup(input, cx),
        "date" => panel().child(calendar(input, false, cx)),
        "time" => panel().w(px(170.0)).child(time_rows(input, cx)),
        "datetime-local" => panel().child(calendar(input, true, cx)).child(time_rows(input, cx)),
        _ => return None,
    };
    Some(
        div().absolute().left_0().top_full().mt_1().child(
            gpui::deferred(gpui::anchored().snap_to_window_with_margin(px(8.)).child(body)).with_priority(usize::MAX),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_rgb_round_trips_pure_colors() {
        assert_eq!(hsv_rgb(0.0, 1.0, 1.0), (255, 0, 0));
        assert_eq!(hsv_rgb(120.0, 1.0, 1.0), (0, 255, 0));
        assert_eq!(hsv_rgb(240.0, 1.0, 1.0), (0, 0, 255));
        assert_eq!(hsv_rgb(0.0, 0.0, 0.0), (0, 0, 0));
        assert_eq!(hsv_rgb(359.0, 0.0, 1.0), (255, 255, 255));
        for (r, g, b) in [(255u8, 0u8, 0u8), (12, 34, 220), (200, 200, 200), (0, 128, 64)] {
            let (h, s, v) = rgb_hsv(r, g, b);
            let back = hsv_rgb(h, s, v);
            assert!((back.0 as i16 - r as i16).abs() <= 1, "red {r} vs {back:?}");
            assert!((back.1 as i16 - g as i16).abs() <= 1, "green {g} vs {back:?}");
            assert!((back.2 as i16 - b as i16).abs() <= 1, "blue {b} vs {back:?}");
        }
    }

    #[test]
    fn hex_parsing_and_formatting() {
        assert_eq!(parse_hex("#ff0080"), Some((255, 0, 128)));
        assert_eq!(parse_hex("ff0080"), None);
        assert_eq!(parse_hex("#fff"), None);
        assert_eq!(hex_of((255, 0, 128)), "#ff0080");
    }

    #[test]
    fn civil_calendar_math() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2023, 2), 28);
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        // 2024-01-01 was a Monday (weekday 1).
        assert_eq!(weekday(2024, 1, 1), 1);
        // 1970-01-01 was a Thursday (weekday 4).
        assert_eq!(weekday(1970, 1, 1), 4);
        for (y, m, d) in [(2024, 2, 29), (1999, 12, 31), (1970, 1, 1), (2100, 3, 1)] {
            assert_eq!(civil_from_days(days_from_civil(y, m, d)), (y, m, d));
        }
    }

    #[test]
    fn date_and_time_parsing() {
        assert_eq!(parse_date("2024-02-29"), Some((2024, 2, 29)));
        assert_eq!(parse_date("2023-02-29"), None);
        assert_eq!(parse_date("2024-13-01"), None);
        assert_eq!(parse_time("23:59"), Some((23, 59)));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("12:60"), None);
    }
}
