//! Resolved CSS longhands -> GPUI style refinements.

mod declarations;
mod layout;
mod lengths;
mod motion;
mod paint;
mod transform;
mod typography;

use gpui::{
    AbsoluteLength, BoxShadow, FontFeatures, Hsla, MaskGradient, ObjectFit, Overflow, Point,
    SharedString, StyleRefinement, point, px,
};
use lightningcss::values::percentage::NumberOrPercentage;
use lightningcss::properties::overflow::OverflowKeyword;
use motion::{AnimationParts, TransitionParts};
use transform::TransformParts;

pub use lengths::Lp;
pub(super) use paint::compose;
pub use paint::{BgLayer, BgShape, RadialSize};
pub(crate) use paint::fill_positions;
#[cfg(test)]
pub(crate) use paint::{RawGradientItem, expand_hints};

/// How an element participates in layout; gpui only knows block/flex/grid, so inline-ness is tracked here.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Disp {
    None,
    Block,
    Flex,
    Grid,
    #[default]
    Inline,
    InlineBlock,
    InlineFlex,
    InlineGrid,
    Contents,
}

impl Disp {
    pub fn css_name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Block => "block",
            Self::Flex => "flex",
            Self::Grid => "grid",
            Self::Inline => "inline",
            Self::InlineBlock => "inline-block",
            Self::InlineFlex => "inline-flex",
            Self::InlineGrid => "inline-grid",
            Self::Contents => "contents",
        }
    }
    pub fn is_inline_level(self) -> bool {
        matches!(
            self,
            Disp::Inline | Disp::InlineBlock | Disp::InlineFlex | Disp::InlineGrid
        )
    }
}

/// CSS `float`, which the block-flow renderer approximates as inline-level placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Float {
    Left,
    Right,
}

/// Values lengths and colors resolve against.
#[derive(Clone, Copy)]
pub struct Ctx {
    /// Inherited `text-transform`.
    pub case: TextCase,
    /// Inherited `white-space`.
    pub ws: Ws,
    /// Inherited `pointer-events: none`: the pointer passes through to what is behind.
    pub no_pointer: bool,
    pub font_px: f32,
    /// Cumulative CSS/page zoom magnification applied to absolute lengths.
    pub zoom: f32,
    /// `1ch` as a fraction of the font size: the width of the font's "0".
    pub ch: f32,
    pub parent_font_px: f32,
    pub color: Hsla,
    pub parent_color: Hsla,
    /// Inherited `accent-color`; `None` is `auto`.
    pub accent: Option<Hsla>,
    /// Inherited `caret-color`; `None` is `auto` (the text color).
    pub caret_color: Option<Hsla>,
    /// Inherited `scrollbar-width`.
    pub scrollbar_width: ScrollbarWidth,
    /// Inherited `scrollbar-color` as (thumb, track); `None` is `auto`.
    pub scrollbar_color: Option<(Hsla, Hsla)>,
    /// Inherited inline base direction.
    pub rtl: bool,
    pub vw: f32,
    pub vh: f32,
    /// Whether the media preference is dark (`prefers-color-scheme`): what an element
    /// supporting both schemes in its `color-scheme` uses. `normal` (neither) is light:
    /// the system preference alone never flips it to dark.
    pub media_dark: bool,
    /// Inherited `color-scheme`: the schemes this element supports.
    pub color_scheme: ColorScheme,
    /// Whether this element's used color scheme is dark: its `color-scheme` against
    /// `media_dark`. `light-dark()` and the system colors resolve against it.
    pub dark: bool,
    /// The opaque color showing through behind the element.
    pub backdrop: Hsla,
}

/// A custom title bar's parts, as in Electron: pressing a `Drag` box (or what is inside it) moves
/// the window, unless the press lands in a `NoDrag` box inside it (a title bar's buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppRegion {
    Drag,
    NoDrag,
}

/// The schemes an element supports, from its `color-scheme`; neither flag is `normal`
/// (or `only` on its own: there is no UA scheme here for `only` to forbid overriding).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ColorScheme {
    pub light: bool,
    pub dark: bool,
}

impl ColorScheme {
    /// The used scheme: a lone supported scheme wins; supporting both follows the
    /// media preference, as `color-scheme: light dark` does. Neither (`normal`) is
    /// always light — dark requires opting in with `dark` or `light dark`, so the
    /// system preference cannot flip controls on a hardcoded light background.
    pub fn used_dark(self, preferred_dark: bool) -> bool {
        match (self.light, self.dark) {
            (false, true) => true,
            (true, true) => preferred_dark,
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
pub enum ScrollBehavior {
    Auto,
    Smooth,
    Inherit,
}

impl ScrollBehavior {
    pub fn parse(value: &str) -> Option<Self> {
        let mut input = cssparser::ParserInput::new(value);
        let mut parser = cssparser::Parser::new(&mut input);
        let keyword = parser.expect_ident_cloned().ok()?;
        if !parser.is_exhausted() {
            return None;
        }
        match keyword.to_ascii_lowercase().as_str() {
            "auto" | "initial" | "unset" | "revert" | "revert-layer" => Some(Self::Auto),
            "smooth" => Some(Self::Smooth),
            "inherit" => Some(Self::Inherit),
            _ => None,
        }
    }
}

/// CSS `scrollbar-width` (unknown to lightningcss, read as a custom property).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollbarWidth {
    #[default]
    Auto,
    Thin,
    None,
}

/// `text-transform`, applied to text as the renderer lays it out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextCase {
    #[default]
    None,
    Upper,
    Lower,
    Capitalize,
}

impl TextCase {
    pub fn apply<'a>(self, text: &'a str) -> std::borrow::Cow<'a, str> {
        match self {
            TextCase::None => text.into(),
            TextCase::Upper => text.to_uppercase().into(),
            TextCase::Lower => text.to_lowercase().into(),
            TextCase::Capitalize => {
                let mut out = String::with_capacity(text.len());
                let mut word_start = true;
                for c in text.chars() {
                    match word_start && c.is_alphanumeric() {
                        true => out.extend(c.to_uppercase()),
                        false => out.push(c),
                    }
                    word_start = c.is_whitespace();
                }
                out.into()
            }
        }
    }
}

/// `white-space`: which of the text's spaces and newlines survive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Ws {
    #[default]
    Collapse,
    /// `pre-line`: newlines kept, other runs of whitespace collapsed.
    Lines,
    /// `pre`, `pre-wrap`, `break-spaces`: all kept.
    Preserve,
}

pub const REM: f32 = 16.0;

pub struct Builder<'f> {
    pub s: StyleRefinement,
    pub disp: Disp,
    pub ctx: Ctx,
    /// Border sides whose style is `none`; CSS computes their width to 0.
    border_none: [bool; 4],
    widths: [Option<f32>; 4],
    /// Border colors by side (top, right, bottom, left) in the order the cascade set them.
    border_colors: Vec<(usize, Option<Hsla>)>,
    fonts: &'f dyn Fn(&str) -> Option<f32>,
    /// The solid `background-color`, if any; gpui's `Fill` does not expose it.
    pub bg: Option<Hsla>,
    /// The midpoint color of a gradient background, standing in for it as a backdrop.
    pub gradient_mid: Option<Hsla>,
    /// `width: fit-content` and friends: size to content instead of stretching.
    pub fit_width: bool,
    /// `float: left` or `right`.
    pub float: Option<Float>,
    /// `clip-path: polygon()` as normalized point coordinates.
    pub clip_polygon: Option<Vec<(f32, f32)>>,
    /// `position: fixed`.
    pub fixed: bool,
    /// `position: sticky`.
    pub sticky: bool,
    pub scroll_behavior: ScrollBehavior,
    /// `field-sizing: content`.
    pub field_grows: bool,
    /// `background-clip: text`: the background paints the text instead of the box.
    clip_text: bool,
    /// The first linear gradient layer's angle and raw stops, captured in `bg_layers` before
    /// they are consumed: `finish` resolves `background-clip: text` after they are gone.
    clip_gradient: Option<(f32, Vec<(Hsla, Option<Lp>)>)>,
    /// `content`, which a `::before`/`::after` box needs to exist: its text.
    pub content: Option<String>,
    pub counters: Option<Counters>,
    transition: TransitionParts,
    /// Outline width, whether its style is `none`, and its color (`None` is currentColor).
    outline: (f32, bool, Option<Hsla>),
    outline_offset: f32,
    /// `text-decoration-color`, `-style`, `-thickness` in px, and `text-underline-offset`.
    decoration: (Option<Hsla>, gpui::DecorationLineStyle, bool, Option<f32>, Option<f32>),
    /// OpenType features from `font-variant-caps`, `font-variant-numeric` and `font-feature-settings`, in that order.
    features: [Option<Vec<(String, u32)>>; 3],
    /// `resize`, where it won in the cascade. CSS's initial value is `none`; textareas get
    /// their browser default only when the control uses this.
    pub resize: Option<lightningcss::properties::ui::Resize>,
    /// `container-type: inline-size | size`: size containment keeps content from widening the box,
    /// and `@container` rules query it.
    pub contain_inline: bool,
    /// `container-name`.
    pub container_names: Vec<String>,
    /// gpui has no static positioning; a relative box with insets ignored behaves the same.
    position_static: bool,
    overflow_keywords: [OverflowKeyword; 2],
    /// Whether a control keeps its native chrome (`appearance` isn't `none`). Unlike the UA
    /// select chevron expressed as a CSS image, this survives an author `background` reset.
    pub native_appearance: bool,
    pub z_index: Option<i32>,
    /// `app-region` (Electron's `-webkit-app-region`).
    pub app_region: Option<AppRegion>,
    /// CSS `fill`/`stroke`, which win over an SVG element's own attributes.
    pub fill: Option<Paint>,
    pub stroke: Option<Paint>,
    /// Other SVG presentation properties set in CSS, as attributes for the drawing.
    pub presentation: Vec<(&'static str, String)>,
    animation: AnimationParts,
    /// `grid-template-areas`: each named area's lines (row start, row end, column start, column end).
    pub grid_areas: Option<GridAreas>,
    /// The parent's, which `grid-area: name` places this element in.
    pub parent_areas: Option<GridAreas>,
    /// This grid's explicit named lines, and the parent's for item placement.
    pub grid_column_lines: Option<GridLineNames>,
    pub grid_row_lines: Option<GridLineNames>,
    pub parent_column_lines: Option<GridLineNames>,
    pub parent_row_lines: Option<GridLineNames>,
    /// An `<img>`'s `object-fit` and `object-position`.
    pub image: Placement,
    pub list: ListStyle,
    pub table: TableStyle,
    /// `text-shadow` set here (`Some(None)`: `none`), as color and offset: it inherits.
    pub text_shadow: Option<Option<(Hsla, f32, f32)>>,
    /// Sides drawn in different colors (see `border_sides`): the box's own border is then clear.
    split_border: bool,
    /// `mask-image: url()` for simple icon masks, with the element background as their paint.
    pub mask_url: Option<String>,
    /// `mask-image: linear-gradient(...)`, composited by gpui; an empty stop list is an
    /// explicit `none`, kept so it can clear a base mask in a state style.
    mask_gradient: Option<MaskGradient>,
    /// `mask-mode: luminance`, wherever it fell among the declarations.
    mask_luminance: bool,
    /// `background-image: url()`, and its `background-size` and `-position`.
    pub bg_url: Option<String>,
    pub bg_place: Placement,
    /// Each `background-image` layer's gradient (`None` for `url()` and `none`), then the
    /// `background-size`, `-position` and `-repeat` lists they take their values from, cycling.
    bg_layers: Vec<Option<BgLayer>>,
    /// The next `background-image`'s gradients' interpolation space.
    bg_space: gpui::ColorSpace,
    bg_sizes: Vec<[Option<Lp>; 2]>,
    bg_at: [Vec<Lp>; 2],
    pub bg_repeats: Vec<[bool; 2]>,
    /// First-layer `background-origin` and `background-clip` boxes.
    pub bg_origin: BgBox,
    pub bg_clip: BgBox,
    /// Flex and grid items are laid out in `order`, then tree order.
    pub order: i32,
    /// The independent `translate` property's x/y parts as (fraction of the box, px).
    translate_property: [(f32, f32); 2],
    /// Whether `translate` was explicitly set. A zero is then a real keyframe value, not a missing one.
    translate_seen: bool,
    /// The winning independent `rotate` and `scale` properties.
    rotate_property: Option<f32>,
    scale_property: Option<Point<f32>>,
    /// Whether the winning `rotate`/`scale` declarations were `none`. In a keyframe that still
    /// overrides the base (interpolating as the zero value); in a base style it is no transform.
    rotate_none: bool,
    scale_none: bool,
    /// Set when this Builder computes a `@keyframes` frame instead of an element's base style.
    pub keyframe: bool,
    /// The winning `transform` list's linear part, kept apart from the independent properties
    /// until `finish` composes them in CSS's order.
    transform_parts: Option<TransformParts>,
}

pub type GridAreas = std::rc::Rc<Vec<(String, [i16; 4])>>;
/// Explicit `grid-template-*` line names resolved to their 1-based line numbers.
pub type GridLineNames = std::rc::Rc<Vec<(String, i16)>>;

/// A CSS box a background is positioned from or clipped to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BgBox {
    BorderBox,
    #[default]
    PaddingBox,
    ContentBox,
}

/// Where an image sits in its box: how it is fitted, and its position as fractions of the room
/// left around it (`object-fit`/`-position`, or `background-size`/`-position`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub fit: ObjectFit,
    pub at: (f32, f32),
    /// `background-repeat` per axis (ignored for an `<img>`'s object placement).
    pub repeat: [bool; 2],
    /// Explicit `background-size` per axis (`None` is auto).
    pub size: [Option<Lp>; 2],
}

/// `counter-reset` (and `-set`) and `counter-increment`: (name, value) pairs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counters {
    pub reset: Vec<(String, i32)>,
    pub increment: Vec<(String, i32)>,
}

/// Where a `content` value's `attr()` or `counter()` goes: between these, `attr <name>` or
/// `counter <name> <style>`, which `render` fills in.
pub const GENERATED: (char, char) = ('\u{E000}', '\u{E001}');

/// A `content` value as text: strings, quotes, and markers for `attr()` and `counter()`.
// shortcut: `counters()` shows the innermost counter only; images and alt text are dropped.
fn content_text(value: &str) -> Option<String> {
    let value = value.trim();
    if matches!(value, "none" | "normal") {
        return None;
    }
    let (mut out, mut rest) = (String::new(), value);
    while let Some(c) = rest.chars().next() {
        if c.is_whitespace() {
            rest = &rest[1..];
        } else if c == '/' {
            break;
        } else if c == '"' || c == '\'' {
            let mut chars = rest[1..].char_indices().peekable();
            let mut end = rest.len();
            while let Some((i, ch)) = chars.next() {
                match ch {
                    _ if ch == c => {
                        end = i + 2;
                        break;
                    }
                    // An escape: up to six hex digits (and a space after them), or the character.
                    '\\' => {
                        let mut hex = String::new();
                        while let Some((_, h)) = chars.peek().filter(|(_, h)| h.is_ascii_hexdigit() && hex.len() < 6) {
                            hex.push(*h);
                            chars.next();
                        }
                        match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                            Some(ch) => {
                                out.push(ch);
                                chars.next_if(|(_, s)| *s == ' ');
                            }
                            None => out.extend(chars.next().map(|(_, ch)| ch)),
                        }
                    }
                    _ => out.push(ch),
                }
            }
            rest = &rest[end.min(rest.len())..];
        } else {
            let end = rest.find(|ch: char| ch.is_whitespace() || ch == '(').unwrap_or(rest.len());
            let word = &rest[..end];
            if !rest[end..].starts_with('(') {
                match word {
                    "open-quote" => out.push('\u{201C}'),
                    "close-quote" => out.push('\u{201D}'),
                    _ => {}
                }
                rest = &rest[end..];
                continue;
            }
            let close = rest.find(')').map_or(rest.len(), |i| i + 1);
            let args: Vec<&str> = rest[end + 1..close.max(end + 1) - 1]
                .split(',')
                .map(|a| a.trim().trim_matches(['"', '\'']))
                .collect();
            let (open, shut) = GENERATED;
            match word {
                "attr" => out.push_str(&format!("{open}attr {}{shut}", args[0])),
                "counter" => out.push_str(&format!("{open}counter {} {}{shut}", args[0], args.get(1).unwrap_or(&"decimal"))),
                "counters" => out.push_str(&format!("{open}counter {} {}{shut}", args[0], args.get(2).unwrap_or(&"decimal"))),
                _ => {}
            }
            rest = &rest[close..];
        }
    }
    Some(out)
}

/// The list marker a counter style name draws (`counter(n, lower-roman)`).
pub fn counter_style(name: &str) -> Marker {
    match name {
        "none" => Marker::None,
        "disc" => Marker::Disc,
        "circle" => Marker::Circle,
        "square" => Marker::Square,
        "decimal-leading-zero" => Marker::DecimalLeadingZero,
        "lower-roman" => Marker::LowerRoman,
        "upper-roman" => Marker::UpperRoman,
        "lower-alpha" | "lower-latin" => Marker::LowerAlpha,
        "upper-alpha" | "upper-latin" => Marker::UpperAlpha,
        _ => Marker::Decimal,
    }
}

/// `display: list-item` and the list properties set on the element (`None`: inherited).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ListStyle {
    pub item: bool,
    pub marker: Option<Marker>,
    pub inside: Option<bool>,
}

/// Table properties set on the element (`None`: inherited, as `border-collapse` and
/// `border-spacing` are).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TableStyle {
    pub collapse: Option<bool>,
    /// `border-spacing`: horizontal, vertical.
    pub spacing: Option<(f32, f32)>,
    pub valign: Option<VAlign>,
    /// `table-layout: fixed`.
    pub fixed: bool,
    /// What part of a table `display` makes the element, whatever its tag.
    pub role: Option<TableRole>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TableRole {
    Table,
    RowGroup,
    Row,
    Cell,
}

/// `vertical-align`: a table cell's, or inline text's `sub`/`super`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VAlign {
    Baseline,
    Sub,
    Super,
    Top,
    Middle,
    Bottom,
    /// `vertical-align: <length>` — raised above the baseline by this many px (negative lowers).
    Raise(f32),
}

/// A `list-style-type`.
#[derive(Clone, Debug, PartialEq)]
pub enum Marker {
    None,
    Text(String),
    Disc,
    Circle,
    Square,
    Decimal,
    DecimalLeadingZero,
    LowerRoman,
    UpperRoman,
    LowerAlpha,
    UpperAlpha,
}

impl Marker {
    /// The marker of the `n`th item, with the space after it, as browsers draw it.
    pub fn label(&self, n: i32) -> Option<String> {
        let roman = |n: i32| {
            let digits = [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")];
            let (mut n, mut out) = (n, String::new());
            for (v, d) in digits {
                while n >= v {
                    out.push_str(d);
                    n -= v;
                }
            }
            out
        };
        let alpha = |n: i32| {
            let (mut n, mut out) = (n, Vec::new());
            while n > 0 {
                out.push((b'a' + ((n - 1) % 26) as u8) as char);
                n = (n - 1) / 26;
            }
            out.iter().rev().collect::<String>()
        };
        // Outside 1..=3999 (roman) or below 1 (alphabetic), CSS falls back to decimal.
        Some(match self {
            Marker::None => return None,
            Marker::Text(t) => t.clone(),
            Marker::Disc => "• ".into(),
            Marker::Circle => "◦ ".into(),
            Marker::Square => "▪ ".into(),
            Marker::Decimal => format!("{n}. "),
            Marker::DecimalLeadingZero => format!("{n:02}. "),
            Marker::LowerRoman if (1..4000).contains(&n) => format!("{}. ", roman(n)),
            Marker::UpperRoman if (1..4000).contains(&n) => format!("{}. ", roman(n).to_uppercase()),
            Marker::LowerAlpha if n > 0 => format!("{}. ", alpha(n)),
            Marker::UpperAlpha if n > 0 => format!("{}. ", alpha(n).to_uppercase()),
            _ => format!("{n}. "),
        })
    }
}

/// An SVG paint set from CSS.
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    None,
    Color(Hsla),
    /// A paint server in the drawing, `url(#gradient)`.
    Url(SharedString),
}


fn number(n: &NumberOrPercentage) -> f32 {
    match n {
        NumberOrPercentage::Number(n) => *n,
        NumberOrPercentage::Percentage(p) => p.0,
    }
}

/// `calc(infinity * 1px)` (Tailwind's `rounded-full`) must not reach layout as infinity.
fn finite(v: f32) -> f32 {
    v.clamp(-1e6, 1e6)
}

impl<'f> Builder<'f> {
    pub fn new(ctx: Ctx, fonts: &'f dyn Fn(&str) -> Option<f32>) -> Self {
        Builder {
            s: StyleRefinement::default(),
            disp: Disp::Inline,
            ctx,
            border_none: [true; 4],
            widths: [None; 4],
            border_colors: Vec::new(),
            fonts,
            bg: None,
            gradient_mid: None,
            fit_width: false,
            float: None,
            clip_polygon: None,
            fixed: false,
            sticky: false,
            field_grows: false,
            clip_text: false,
            clip_gradient: None,
            app_region: None,
            counters: None,
            content: None,
            transition: TransitionParts::default(),
            outline: (3.0, true, None),
            outline_offset: 0.0,
            decoration: (None, gpui::DecorationLineStyle::Solid, false, None, None),
            features: [None, None, None],
            resize: None,
            contain_inline: false,
            container_names: Vec::new(),
            position_static: false,
            overflow_keywords: [OverflowKeyword::Visible; 2],
            scroll_behavior: ScrollBehavior::Auto,
            native_appearance: true,
            z_index: None,
            fill: None,
            stroke: None,
            presentation: Vec::new(),
            animation: AnimationParts::default(),
            grid_areas: None,
            parent_areas: None,
            grid_column_lines: None,
            grid_row_lines: None,
            parent_column_lines: None,
            parent_row_lines: None,
            image: Placement { fit: ObjectFit::Fill, at: (0.5, 0.5), repeat: [false, false], size: [None, None] },
            list: ListStyle::default(),
            table: TableStyle::default(),
            text_shadow: None,
            split_border: false,
            mask_url: None,
            mask_gradient: None,
            mask_luminance: false,
            bg_url: None,
            // `auto` draws the image at its natural size; `background-repeat` defaults to tiling.
            bg_place: Placement { fit: ObjectFit::None, at: (0.0, 0.0), repeat: [true, true], size: [None, None] },
            bg_layers: Vec::new(),
            bg_space: gpui::ColorSpace::Srgb,
            bg_sizes: Vec::new(),
            bg_at: [Vec::new(), Vec::new()],
            bg_repeats: Vec::new(),
            bg_origin: BgBox::PaddingBox,
            // CSS defaults to clipping at the border box.
            bg_clip: BgBox::BorderBox,
            order: 0,
            translate_property: [(0.0, 0.0); 2],
            translate_seen: false,
            rotate_property: None,
            scale_property: None,
            rotate_none: false,
            scale_none: false,
            keyframe: false,
            transform_parts: None,
        }
    }

    /// Physical axes before CSS computes one keyword against the other.
    pub(super) fn overflow_keywords(&self) -> [OverflowKeyword; 2] {
        self.overflow_keywords
    }

    pub fn finish(mut self) -> (StyleRefinement, Disp) {
        self.finish_transform();
        // `background-clip: text` over a linear gradient: glyphs tint per position along the
        // gradient line (see paint_line). Other backgrounds draw text in their midpoint color
        // (a solid one exact).
        if self.clip_text {
            let linear = self.clip_gradient.clone().map(|(angle, stops)| (angle, self.flat_stops(&stops)));
            let gradient = linear.and_then(|(angle, stops)| {
                if stops.len() < 2 || stops.iter().any(|s| s.color.a < 1.0) {
                    // Translucent stops flatten over the backdrop in `flat_stops`; rather than
                    // sampling those, fall to the midpoint shortcut below.
                    return None;
                }
                // CSS angles run clockwise from "to top": 90deg points right, 180 down.
                let rad = angle.to_radians();
                let (dx, dy) = (rad.sin(), -rad.cos());
                Some(gpui::TextGradient {
                    start: (0.5 - dx * 0.5, 0.5 - dy * 0.5),
                    end: (0.5 + dx * 0.5, 0.5 + dy * 0.5),
                    stops: stops.iter().map(|s| (s.percentage, s.color)).collect(),
                })
            });
            if let Some(g) = gradient {
                self.text().text_gradient = Some(g);
                self.s.background = None;
            } else if let Some(c) = self.gradient_mid.or(self.bg) {
                self.text().color = Some(c);
                self.s.background = None;
            }
        }
        if self.position_static {
            // Static isn't positioned: no insets, and z-index doesn't raise it (taffy's default is relative).
            self.s.inset = Default::default();
            self.s.position = None;
        }
        // As in CSS, `visible` on one axis computes to `auto` when the other axis isn't visible.
        let o = &mut self.s.overflow;
        let clips = |v: Option<Overflow>| v.is_some_and(|v| v != Overflow::Visible);
        if clips(o.y) && !clips(o.x) {
            o.x = Some(Overflow::Scroll);
        } else if clips(o.x) && !clips(o.y) {
            o.y = Some(Overflow::Scroll);
        }
        // Inline-size containment: content can't widen the box or, through it, its ancestors.
        if self.contain_inline {
            self.s.contain_inline_size = Some(true);
            self.s.min_size.width.get_or_insert(px(0.0).into());
        }
        // `text-decoration-*` refine the lines this element draws, whatever order they came in.
        let (color, line_style, wavy, thickness, offset) = self.decoration;
        if let Some(t) = &mut self.s.text {
            if let Some(u) = &mut t.underline {
                u.color = color.or(u.color);
                u.wavy = wavy;
                u.line_style = line_style;
                u.thickness = thickness.map_or(u.thickness, px);
                u.offset = offset.map(px).or(u.offset);
            }
            if let Some(s) = &mut t.strikethrough {
                s.color = color.or(s.color);
                s.thickness = thickness.map_or(s.thickness, px);
            }
        }
        if let [caps, numeric, settings] = &self.features
            && (caps.is_some() || numeric.is_some() || settings.is_some())
        {
            let mut all = caps.clone().unwrap_or_default();
            all.extend(numeric.iter().flatten().cloned());
            for (tag, v) in settings.iter().flatten() {
                all.retain(|(t, _)| t != tag);
                all.push((tag.clone(), *v));
            }
            self.text().font_features = Some(FontFeatures(std::sync::Arc::new(all)));
        }
        // gpui has no outlines; one looks like a solid ring shadow around the border box. An
        // offset one leaves a gap showing what is behind the box, painted over the ring.
        // shortcut: the gap is the backdrop color, as if what is behind were one color; a negative
        // offset (an outline inside the box) is drawn at 0.
        let (width, none, color) = self.outline;
        if !none && width > 0.0 {
            let offset = self.outline_offset.max(0.0);
            let ring = |color, spread| BoxShadow {
                color,
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(spread),
            };
            let shadows = self.s.box_shadow.get_or_insert_with(Vec::new);
            shadows.push(ring(color.unwrap_or(self.ctx.color), offset + width));
            if offset > 0.0 {
                shadows.push(ring(self.ctx.backdrop, offset));
            }
        }
        // gpui has one border color per element: the last one set on a side that draws, so a hidden
        // side (`border-left: 0` resets its color to currentColor) leaves the others' color alone.
        let draws = |i: usize| !self.border_none[i] && self.widths[i].is_some_and(|w| w > 0.0);
        let colors = self.border_colors.iter().rev();
        if let Some(&(_, color)) = colors
            .clone()
            .find(|(i, _)| draws(*i))
            .or(colors.clone().next())
        {
            self.s.border_color = color;
        }
        if self.split_border {
            self.s.border_color = Some(gpui::transparent_black());
        }
        // `mask-mode` and `mask-image` compose wherever they fell, as with transforms.
        self.s.mask_gradient = self.mask_gradient.take().map(|mut m| {
            m.luminance = self.mask_luminance;
            m
        });
        for (i, w) in self.widths.iter().enumerate() {
            let w = if self.border_none[i] {
                w.map(|_| 0.0)
            } else {
                *w
            };
            if let Some(w) = w {
                let w = Some(AbsoluteLength::Pixels(px(w)));
                let b = &mut self.s.border_widths;
                match i {
                    0 => b.top = w,
                    1 => b.right = w,
                    2 => b.bottom = w,
                    _ => b.left = w,
                }
            }
        }
        // With no explicit `text-align`, `start` is the right edge in RTL content.
        if self.ctx.rtl
            && self.s.text.as_ref().and_then(|t| t.text_align).is_none()
        {
            self.text().text_align = Some(gpui::TextAlign::Right);
        }
        (self.s, self.disp)
    }
}
