//! Inline `<svg>` subtrees -> SVG markup, which gpui rasterizes like an image file.

use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use gpui::{Hsla, Rgba};
use lightningcss::traits::Parse;
use lightningcss::values::color::CssColor;

use crate::css::cascade::substitute;
use crate::css::props::Paint;
use crate::tree::Tree;

/// What CSS says about one SVG element: its `color` (what `currentColor` means there) and any
/// `fill`/`stroke`, which win over the element's own attributes.
pub struct Paints {
    pub color: Hsla,
    pub fill: Option<Paint>,
    pub stroke: Option<Paint>,
    /// Custom properties in scope, for `var()`s in attributes (`stop-color="var(--color-desktop)"`).
    pub vars: Rc<HashMap<String, String>>,
    /// CSS `opacity`, which wins over the attribute (ApexCharts hides crosshairs with it).
    pub opacity: Option<f32>,
    /// Other presentation properties from CSS (`stroke-dasharray`...), which win over attributes.
    pub presentation: Vec<(&'static str, String)>,
    /// `display: none` or `visibility: hidden`: the element isn't drawn.
    pub hidden: bool,
}

/// The markup for the `<svg>` at `id`, `css_size` CSS px drawn at `size` device px, with text
/// defaulting to `font`.
pub fn markup(
    tree: &Tree,
    id: u64,
    paints_of: &dyn Fn(u64) -> Option<Paints>,
    (size, css_size): ((f32, f32), (f32, f32)),
    font: Option<&str>,
) -> String {
    markup_impl(tree, id, paints_of, (size, css_size), font, false)
}

fn markup_impl(
    tree: &Tree,
    id: u64,
    paints_of: &dyn Fn(u64) -> Option<Paints>,
    (size, css_size): ((f32, f32), (f32, f32)),
    font: Option<&str>,
    overflow_visible: bool,
) -> String {
    let mut out = String::new();
    let root = Root {
        size,
        css_size,
        font,
        overflow_visible,
    };
    write_node(tree, id, Some(&root), paints_of, &mut out);
    out
}

/// The `<svg>` as a nested drawing inside an expanded overflow viewport (see
/// `expand_overflow`). Its logical size is the element's CSS size, since the outer viewport's
/// user unit is one CSS px.
pub fn overflow_inner_markup(
    tree: &Tree,
    id: u64,
    paints_of: &dyn Fn(u64) -> Option<Paints>,
    css_size: (f32, f32),
    font: Option<&str>,
) -> String {
    markup_impl(tree, id, paints_of, (css_size, css_size), font, true)
}

/// An expanded raster viewport for an `overflow: visible` SVG: final markup, the viewport's
/// logical size, and its top-left corner relative to the element's layout box.
#[derive(Clone, Debug, PartialEq)]
pub struct OverflowViewport {
    pub markup: String,
    pub size: (f32, f32),
    pub offset: (f32, f32),
}

fn family_exists(db: &usvg::fontdb::Database, name: &str) -> bool {
    db.faces()
        .any(|face| face.families.iter().any(|family| family.0 == name))
}

fn fallback_family(db: &usvg::fontdb::Database, candidates: &[&str]) -> Option<String> {
    candidates
        .iter()
        .copied()
        .find(|name| family_exists(db, name))
        .map(str::to_owned)
        .or_else(|| db.faces().next()?.families.first().map(|family| family.0.clone()))
}

/// fontdb starts with Windows font names for generic families, and fontconfig aliases can
/// prefer a family that is not installed. Point each generic family at an installed font before
/// usvg tries to measure text.
fn configure_generic_families(db: &mut usvg::fontdb::Database) {
    if let Some(family) = fallback_family(
        db,
        &[
            "Times New Roman",
            "Times",
            "Georgia",
            "Liberation Serif",
            "DejaVu Serif",
            "Noto Serif",
            "Nimbus Roman",
            "FreeSerif",
        ],
    ) {
        db.set_serif_family(family);
    }
    if let Some(family) = fallback_family(
        db,
        &[
            "Arial",
            "Helvetica",
            "Segoe UI",
            "Liberation Sans",
            "DejaVu Sans",
            "Noto Sans",
            "Ubuntu",
            "FreeSans",
        ],
    ) {
        db.set_sans_serif_family(family);
    }
    if let Some(family) = fallback_family(
        db,
        &[
            "Comic Sans MS",
            "Apple Chancery",
            "URW Chancery L",
            "DejaVu Sans",
        ],
    ) {
        db.set_cursive_family(family);
    }
    if let Some(family) = fallback_family(db, &["Impact", "Papyrus", "Copperplate", "DejaVu Sans"])
    {
        db.set_fantasy_family(family);
    }
    if let Some(family) = fallback_family(
        db,
        &[
            "Courier New",
            "Courier",
            "Consolas",
            "Menlo",
            "Liberation Mono",
            "DejaVu Sans Mono",
            "Noto Sans Mono",
            "Ubuntu Mono",
            "FreeMono",
        ],
    ) {
        db.set_monospace_family(family);
    }
}

/// The system font database overflow measurement shares with every expanded SVG, loaded once.
/// Rasterization loads gpui's database separately; keeping this one off the UI thread matters
/// because scanning system fonts takes hundreds of milliseconds.
fn font_db() -> Arc<usvg::fontdb::Database> {
    static FONT_DB: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        configure_generic_families(&mut db);
        Arc::new(db)
    });
    FONT_DB.clone()
}

/// Load the measurement font database ahead of the first text SVG (see `Root::new`).
pub fn warm_font_db() {
    let _ = font_db();
}

/// Wrap `inner` in a viewport covering the drawing's stroke/filter bounds when they escape the
/// element's `w`×`h` CSS box. `k` is the device scale the final image is rasterized at.
///
/// Browsers let an overflow-visible SVG's descendants paint outside its layout box. Rasterizing
/// the root directly at that box clips them instead, so the drawing is nested unchanged inside
/// an outer SVG whose viewBox uses CSS px around those bounds.
pub fn expand_overflow(inner: &str, (w, h): (f32, f32), k: f32) -> Option<OverflowViewport> {
    let mut options = usvg::Options::default();
    if inner.contains("<text") {
        options.fontdb = font_db();
    }
    let tree = usvg::Tree::from_str(inner, &options).ok()?;
    if !tree.root().has_children() {
        return None;
    }
    let bbox = tree.root().abs_layer_bounding_box();
    let pad = 1.0;
    let x0 = bbox.x().floor() - pad;
    let y0 = bbox.y().floor() - pad;
    let x1 = bbox.right().ceil() + pad;
    let y1 = bbox.bottom().ceil() + pad;
    if x0 >= 0.0 && y0 >= 0.0 && x1 <= w && y1 <= h {
        return None;
    }
    let (width, height) = (x1 - x0, y1 - y0);
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return None;
    }
    // A malformed or pathological drawing can ask for unbounded memory. Keep the normal clipped
    // rendering then rather than making one SVG allocate a huge texture.
    const MAX_SIDE: f32 = 8192.0;
    if width * k > MAX_SIDE || height * k > MAX_SIDE {
        crate::css::warn_once("overflowing svg drawing is too large to rasterize");
        return None;
    }
    let markup = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" viewBox="{} {} {} {}">{}</svg>"#,
        width * k,
        height * k,
        x0,
        y0,
        width,
        height,
        inner
    );
    Some(OverflowViewport {
        markup,
        size: (width, height),
        offset: (x0, y0),
    })
}

/// The crop rect one layer's markup declares in its root `viewBox`, in CSS px: `None` when the
/// root is the uncropped generated form, since those layers paint the whole element viewport.
/// Compositing reads this back out of the markup rather than threading a parallel structure
/// through the raster cache, so the cache key (the markup) carries everything the layer needs.
pub fn layer_crop(markup: &str, (w, h): (f32, f32)) -> Option<(f32, f32, f32, f32)> {
    let at = markup.find("viewBox=\"")? + "viewBox=\"".len();
    let end = markup[at..].find('"')? + at;
    let mut numbers = markup[at..end]
        .split(' ')
        .filter_map(|part| part.parse::<f32>().ok());
    let (x, y, cw, ch) = (
        numbers.next()?,
        numbers.next()?,
        numbers.next()?,
        numbers.next()?,
    );
    ((x, y, cw, ch) != (0.0, 0.0, w, h)).then_some((x, y, cw, ch))
}

/// Rewrite one layer's markup so its viewport covers only what the layer actually paints,
/// when that is meaningfully smaller than the element's whole `w`×`h` box. Every raster layer
/// is otherwise a full-viewport texture, so an SVG split into per-child layers multiplies its
/// GPU memory by the layer count and re-rasterizes the whole canvas for a one-path change.
///
/// The crop is exact by construction: the generated root viewport maps one user unit to one
/// CSS px, so narrowing the `viewBox` and the device size by the same factor keeps the scale.
/// Layers whose root carries the element's own `viewBox` (user units then scale differently)
/// and layers covering most of the box anyway stay full-size.
pub fn crop_layer_markup(inner: &str, (w, h): (f32, f32), k: f32) -> Option<String> {
    let generated = format!(r#"viewBox="0 0 {w} {h}""#);
    if !inner.contains(&generated) {
        return None;
    }
    let mut options = usvg::Options::default();
    if inner.contains("<text") {
        options.fontdb = font_db();
    }
    let tree = usvg::Tree::from_str(inner, &options).ok()?;
    if !tree.root().has_children() {
        return None;
    }
    let bbox = tree.root().abs_layer_bounding_box();
    // usvg measures in the viewport's own units — device px here, since the generated root
    // width/height are device px — so scale back to CSS px first. Strokes and filter regions
    // reach past the geometry, and antialiasing one device px further; content outside the
    // element box is clipped either way, so intersect there.
    let pad = 1.0;
    let x0 = ((bbox.x() / k).floor() - pad).max(0.0);
    let y0 = ((bbox.y() / k).floor() - pad).max(0.0);
    let x1 = ((bbox.right() / k).ceil() + pad).min(w);
    let y1 = ((bbox.bottom() / k).ceil() + pad).min(h);
    let (cw, ch) = (x1 - x0, y1 - y0);
    if !cw.is_finite() || !ch.is_finite() || cw <= 0.0 || ch <= 0.0 {
        return None;
    }
    if cw * ch >= w * h * 0.9 {
        return None;
    }
    let cropped = inner
        .replacen(
            &format!(r#"width="{}""#, w * k),
            &format!(r#"width="{}""#, cw * k),
            1,
        )
        .replacen(
            &format!(r#"height="{}""#, h * k),
            &format!(r#"height="{}""#, ch * k),
            1,
        )
        .replacen(&generated, &format!(r#"viewBox="{x0} {y0} {cw} {ch}""#), 1);
    if cropped.len() == inner.len() && cropped == inner {
        return None;
    }
    Some(cropped)
}

/// A big `<svg>`'s markup in pieces, for drawing it in stacked layers that are cached apart: a
/// change to one part (a chart's hover highlight) redraws that layer alone.
pub struct Parts {
    /// The root's opening tag.
    pub open: String,
    /// Each top-level child: its id, markup, and the definitions (gradients, clip paths...) inside
    /// it, which every layer needs, since anything may refer to them.
    pub children: Vec<(u64, String, String)>,
}

impl Parts {
    /// The markup drawing `range` of the children over a transparent background.
    pub fn layer(&self, range: std::ops::Range<usize>) -> String {
        let mut out = self.open.clone();
        out.push_str("<defs>");
        for (i, (_, _, defs)) in self.children.iter().enumerate() {
            if !range.contains(&i) {
                out.push_str(defs);
            }
        }
        out.push_str("</defs>");
        for (_, markup, _) in &self.children[range] {
            out.push_str(markup);
        }
        out.push_str("</svg>");
        out
    }
}

/// `markup` in parts, or `None` when drawing parts apart could look different: `<use>` can draw
/// another part, and the root's own opacity, filter, mask or clip would apply to each layer.
pub fn parts(
    tree: &Tree,
    id: u64,
    paints_of: &dyn Fn(u64) -> Option<Paints>,
    (size, css_size): ((f32, f32), (f32, f32)),
    font: Option<&str>,
) -> Option<Parts> {
    let node = tree.get(id);
    let effects = ["opacity", "filter", "mask", "clip-path"];
    if node.props.attrs.keys().any(|k| effects.contains(&k.as_str()))
        || paints_of(id).is_some_and(|p| p.hidden || p.opacity.is_some_and(|o| o < 1.0))
        || subtree_cross_references(tree, id)
    {
        return None;
    }
    let root = Root {
        size,
        css_size,
        font,
        overflow_visible: false,
    };
    let mut open = String::new();
    write_open(tree, id, Some(&root), paints_of, &mut open)?;
    let mut children = Vec::new();
    for &child in &node.children {
        expand_child(tree, child, paints_of, &[], &mut children);
    }
    Some(Parts { open, children })
}

/// A `<g>` whose own markup only wraps its children: splitting them into separate layers is
/// exact, because each layer repeats the wrapper. Effect attributes or compositing paints make
/// the wrapper meaningful, so it stays one piece.
fn transparent_group(tree: &Tree, id: u64, paints_of: &dyn Fn(u64) -> Option<Paints>) -> bool {
    let node = tree.get(id);
    if node.tag != "g" || node.children.is_empty() {
        return false;
    }
    // An id makes the group referenceable: flattened layers repeat the wrapper tag but each
    // rasterizes only its own child, so `url(#id)` or `feImage` would read a fragment.
    if node.props.attrs.contains_key("id") {
        return false;
    }
    let effects = ["opacity", "filter", "mask", "clip-path", "mix-blend-mode"];
    if node.props.attrs.keys().any(|k| effects.contains(&k.as_str())) {
        return false;
    }
    !paints_of(id).is_some_and(|p| p.opacity.is_some())
}

/// Writes `child` as one layer entry, or each of its descendents when it is a transparent
/// group, keeping the group's own tags wrapped around every piece so transforms and inherited
/// presentation attributes still apply. `wrappers` holds the open/close tags of the groups
/// already entered, outermost first.
fn expand_child(
    tree: &Tree,
    child: u64,
    paints_of: &dyn Fn(u64) -> Option<Paints>,
    wrappers: &[String],
    out: &mut Vec<(u64, String, String)>,
) {
    if transparent_group(tree, child, paints_of) {
        let mut open = String::new();
        let Some(tag) = write_open(tree, child, None, paints_of, &mut open) else {
            return;
        };
        let mut next = wrappers.to_vec();
        next.push(open);
        next.push(format!("</{tag}>"));
        for &grandchild in &tree.get(child).children {
            expand_child(tree, grandchild, paints_of, &next, out);
        }
        return;
    }
    let (mut markup, mut defs) = (String::new(), String::new());
    write_node(tree, child, None, paints_of, &mut markup);
    write_defs(tree, child, paints_of, &mut defs);
    if markup.is_empty() {
        return;
    }
    let mut wrapped = String::new();
    let closes = wrappers.len() / 2;
    for i in 0..closes {
        wrapped.push_str(&wrappers[i * 2]);
    }
    wrapped.push_str(&markup);
    for i in (0..closes).rev() {
        wrapped.push_str(&wrappers[i * 2 + 1]);
    }
    out.push((child, wrapped, defs));
}

/// `<use>`, `<textPath>` and `feImage` reach across elements by id; layers rasterize in
/// isolation, so a drawing using any of them must stay one raster or the reference breaks.
fn subtree_cross_references(tree: &Tree, id: u64) -> bool {
    let node = tree.get(id);
    matches!(node.tag.as_str(), "use" | "textpath" | "feimage")
        || node.children.iter().any(|&c| subtree_cross_references(tree, c))
}

/// The definitions at or under `id`, whole.
fn write_defs(tree: &Tree, id: u64, paints_of: &dyn Fn(u64) -> Option<Paints>, out: &mut String) {
    let node = tree.get(id);
    let definition = matches!(
        node.tag.as_str(),
        "defs" | "clippath" | "mask" | "lineargradient" | "radialgradient" | "pattern" | "filter"
            | "marker" | "symbol"
    );
    match definition {
        true => write_node(tree, id, None, paints_of, out),
        false => {
            for &child in &node.children {
                write_defs(tree, child, paints_of, out);
            }
        }
    }
}

/// What only the element's own `<svg>` gets.
struct Root<'a> {
    size: (f32, f32),
    /// The box in CSS px: the user space of an svg without a `viewBox` (ApexCharts draws in px).
    css_size: (f32, f32),
    font: Option<&'a str>,
    overflow_visible: bool,
}

fn css_rgba(color: Hsla) -> String {
    let c = Rgba::from(color);
    let byte = |v: f32| (v * 255.0).round();
    format!("rgba({},{},{},{})", byte(c.r), byte(c.g), byte(c.b), c.a)
}

/// Width and height from the element's attributes, falling back to its viewBox like a browser does.
pub fn intrinsic_size(tree: &Tree, id: u64) -> Option<(f32, f32)> {
    let attrs = &tree.get(id).props.attrs;
    let num = |k: &str| attrs.get(k)?.trim_end_matches("px").parse::<f32>().ok();
    let view_box: Option<Vec<f32>> = attrs
        .get("viewBox")
        .map(|v| v.split([' ', ',']).filter_map(|n| n.parse().ok()).collect());
    let vb = view_box.filter(|v| v.len() == 4).map(|v| (v[2], v[3]));
    match (num("width"), num("height"), vb) {
        (Some(w), Some(h), _) => Some((w, h)),
        (Some(w), None, Some((vw, vh))) if vw > 0.0 => Some((w, w * vh / vw)),
        (None, Some(h), Some((vw, vh))) if vh > 0.0 => Some((h * vw / vh, h)),
        (None, None, vb) => vb,
        _ => None,
    }
}

fn write_node(
    tree: &Tree,
    id: u64,
    root: Option<&Root>,
    paints_of: &dyn Fn(u64) -> Option<Paints>,
    out: &mut String,
) {
    let node = tree.get(id);
    if let Some(text) = &node.text {
        escape(text, out);
        return;
    }
    let Some(tag) = write_open(tree, id, root, paints_of, out) else {
        return;
    };
    for &child in &node.children {
        write_node(tree, child, None, paints_of, out);
    }
    let _ = write!(out, "</{tag}>");
}

/// An element's opening tag, and its tag name to close it with; nothing for a hidden one.
fn write_open<'t>(
    tree: &'t Tree,
    id: u64,
    root: Option<&Root>,
    paints_of: &dyn Fn(u64) -> Option<Paints>,
    out: &mut String,
) -> Option<&'t str> {
    let node = tree.get(id);
    let paints = paints_of(id);
    if paints.as_ref().is_some_and(|p| p.hidden) {
        return None;
    }
    let color = paints.as_ref().map(|p| css_rgba(p.color));
    let mut attrs: Vec<(&str, String)> = node
        .props
        .attrs
        .iter()
        .filter(|(k, _)| {
            let own_size = root.is_some() && matches!(k.as_str(), "width" | "height" | "xmlns");
            !(own_size || k.starts_with("aria-") || k.starts_with("data-") || k.as_str() == "role")
        })
        // An empty presentation attribute is invalid, so browsers ignore it (`stroke=""` inherits).
        .filter(|(_, v)| !v.trim().is_empty())
        // So do Chromium and Safari a CSS filter function there (MUI X Charts' area paths say
        // `filter="brightness(120%)"`); only a reference to an SVG filter applies.
        .filter(|(k, v)| k.as_str() != "filter" || v.trim_start().starts_with("url("))
        .map(|(k, v)| {
            let v = match (&paints, &color) {
                (_, Some(c)) if v.eq_ignore_ascii_case("currentColor") => c.clone(),
                (Some(p), _) => attr_value(k, v, &|n: &str| p.vars.get(n).map(String::as_str)),
                _ => v.clone(),
            };
            (k.as_str(), v)
        })
        .collect();
    let paint = |p: Paint| match p {
        Paint::None => "none".to_owned(),
        Paint::Color(c) => css_rgba(c),
        Paint::Url(url) => format!("url({url})"),
    };
    for (name, css) in [
        ("fill", paints.as_ref().and_then(|p| p.fill.clone())),
        ("stroke", paints.as_ref().and_then(|p| p.stroke.clone())),
    ] {
        if let Some(css) = css {
            attrs.retain(|(k, _)| *k != name);
            attrs.push((name, paint(css)));
        }
    }
    if let Some(opacity) = paints.as_ref().and_then(|p| p.opacity) {
        attrs.retain(|(k, _)| *k != "opacity");
        attrs.push(("opacity", opacity.to_string()));
    }
    for (name, value) in paints.iter().flat_map(|p| &p.presentation) {
        attrs.retain(|(k, _)| k != name);
        attrs.push((name, value.clone()));
    }
    if root.is_some_and(|r| r.overflow_visible) {
        attrs.retain(|(k, _)| *k != "overflow");
        attrs.push(("overflow", "visible".to_owned()));
    }
    attrs.sort(); // Stable markup, so the rasterized image is cached across renders.
    let tag = svg_tag(&node.tag);
    let _ = write!(out, "<{tag}");
    if let Some(root) = root {
        out.push_str(r#" xmlns="http://www.w3.org/2000/svg""#);
        let _ = write!(out, r#" width="{}" height="{}""#, root.size.0, root.size.1);
        if !node.props.attrs.contains_key("viewBox") {
            let (w, h) = root.css_size;
            let _ = write!(out, r#" viewBox="0 0 {w} {h}""#);
        }
        if let Some(font) = root
            .font
            .filter(|_| !node.props.attrs.contains_key("font-family"))
        {
            out.push_str(r#" font-family=""#);
            // gpui's name for the platform UI font; resvg draws nothing with that variable font file.
            escape(
                if font == ".SystemUIFont" {
                    "sans-serif"
                } else {
                    font
                },
                out,
            );
            out.push('"');
        }
    }
    for (k, v) in attrs {
        let _ = write!(out, r#" {k}=""#);
        escape(&v, out);
        out.push('"');
    }
    out.push('>');
    Some(tag)
}

/// The tree keeps tags lowercase, as HTML does; SVG's mixed-case names need their case back.
fn svg_tag(tag: &str) -> &str {
    match tag {
        "clippath" => "clipPath",
        "lineargradient" => "linearGradient",
        "radialgradient" => "radialGradient",
        "foreignobject" => "foreignObject",
        "textpath" => "textPath",
        "animatemotion" => "animateMotion",
        "animatetransform" => "animateTransform",
        // resvg skips unknown primitives, and an element whose filter has none isn't drawn at all.
        "feblend" => "feBlend",
        "fecolormatrix" => "feColorMatrix",
        "fecomponenttransfer" => "feComponentTransfer",
        "fecomposite" => "feComposite",
        "feconvolvematrix" => "feConvolveMatrix",
        "fediffuselighting" => "feDiffuseLighting",
        "fedisplacementmap" => "feDisplacementMap",
        "fedistantlight" => "feDistantLight",
        "fedropshadow" => "feDropShadow",
        "feflood" => "feFlood",
        "fefunca" => "feFuncA",
        "fefuncb" => "feFuncB",
        "fefuncg" => "feFuncG",
        "fefuncr" => "feFuncR",
        "fegaussianblur" => "feGaussianBlur",
        "feimage" => "feImage",
        "femerge" => "feMerge",
        "femergenode" => "feMergeNode",
        "femorphology" => "feMorphology",
        "feoffset" => "feOffset",
        "fepointlight" => "fePointLight",
        "fespecularlighting" => "feSpecularLighting",
        "fespotlight" => "feSpotLight",
        "fetile" => "feTile",
        "feturbulence" => "feTurbulence",
        _ => tag,
    }
}

/// An attribute value as a browser reads it: `var()`s substituted, and colors in a form resvg
/// parses (it has no `oklch()`, which shadcn's themes use).
fn attr_value<'a>(name: &str, value: &str, lookup: &dyn Fn(&str) -> Option<&'a str>) -> String {
    let value = match value.contains("var(") {
        true => substitute(value, lookup, 0).unwrap_or_default(),
        false => value.to_owned(),
    };
    if !matches!(
        name,
        "fill" | "stroke" | "stop-color" | "flood-color" | "lighting-color" | "color"
    ) {
        return value;
    }
    match CssColor::parse_string(value.trim())
        .ok()
        .and_then(|c| c.to_rgb().ok())
    {
        Some(CssColor::RGBA(c)) => {
            format!("rgba({},{},{},{})", c.red, c.green, c.blue, c.alpha_f32())
        }
        _ => value, // url(#gradient), none, currentColor
    }
}

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mixed_case_tags_and_var_colors_reach_resvg() {
        assert_eq!(svg_tag("lineargradient"), "linearGradient");
        assert_eq!(svg_tag("fecolormatrix"), "feColorMatrix");
        let vars = HashMap::from([
            ("--color-desktop", "var(--primary)"),
            ("--primary", "oklch(0% 0 0)"),
        ]);
        let lookup = |n: &str| vars.get(n).copied();
        assert_eq!(
            attr_value("stop-color", "var(--color-desktop)", &lookup),
            "rgba(0,0,0,1)"
        );
        assert_eq!(
            attr_value("fill", "url(#fillDesktop)", &lookup),
            "url(#fillDesktop)"
        );
        assert_eq!(attr_value("d", "M0 0", &lookup), "M0 0");
    }

    use super::*;
    use crate::protocol::{Op, Props};
    use crate::tree::BODY;

    #[test]
    fn layers_carry_every_parts_definitions() {
        let mut tree = Tree::default();
        let el = |id, tag: &str, attrs: &[(&str, &str)]| {
            let attrs = attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            Op::El(id, tag.into(), Props { attrs, ..Default::default() })
        };
        for op in [
            el(2, "svg", &[("viewBox", "0 0 10 10")]),
            // A series with its clip path inside, and a highlight that uses it.
            el(3, "g", &[]),
            el(4, "clippath", &[("id", "c")]),
            el(5, "rect", &[("width", "5")]),
            el(6, "path", &[("d", "M0 0")]),
            el(7, "path", &[("d", "M1 1"), ("clip-path", "url(#c)")]),
            Op::Append(BODY, 2),
            Op::Append(2, 3),
            Op::Append(3, 4),
            Op::Append(4, 5),
            Op::Append(3, 6),
            Op::Append(2, 7),
        ] {
            tree.apply(op);
        }
        let plain = |_| None;
        let parts = parts(&tree, 2, &plain, ((20.0, 20.0), (10.0, 10.0)), None).unwrap();
        // The bare `<g>` is transparent, so its children flatten into their own layers, each
        // wrapped in the group's tags.
        assert_eq!(parts.children.len(), 3);
        let open = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 10 10">"#;
        assert_eq!(
            parts.layer(2..3),
            format!(
                r#"{open}<defs><clipPath id="c"><rect width="5"></rect></clipPath></defs><path clip-path="url(#c)" d="M1 1"></path></svg>"#
            )
        );
        // The flattened pieces each carry the group wrapper, so one layer over everything draws
        // the same shapes as the plain markup, with the group repeated per child.
        assert_eq!(
            parts.layer(0..3).replace("<defs></defs>", ""),
            format!(
                r#"{open}<g><clipPath id="c"><rect width="5"></rect></clipPath></g><g><path d="M0 0"></path></g><path clip-path="url(#c)" d="M1 1"></path></svg>"#
            )
        );
        // `<use>` can draw another part: one image.
        tree.apply(el(8, "use", &[("href", "#c")]));
        tree.apply(Op::Append(2, 8));
        assert!(super::parts(&tree, 2, &plain, ((20.0, 20.0), (10.0, 10.0)), None).is_none());
    }

    #[test]
    fn transparent_groups_flatten_but_effect_groups_stay_whole() {
        let mut tree = Tree::default();
        let el = |id, tag: &str, attrs: &[(&str, &str)]| {
            let attrs = attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            Op::El(id, tag.into(), Props { attrs, ..Default::default() })
        };
        for op in [
            el(2, "svg", &[]),
            // A pan/zoom wrapper like a graph editor's: transparent, flattened per child.
            el(3, "g", &[("transform", "translate(5 6) scale(2)")]),
            el(4, "path", &[("d", "M0 0")]),
            el(5, "path", &[("d", "M1 1")]),
            // An opacity group compositing its children together: one piece.
            el(6, "g", &[("opacity", "0.5")]),
            el(7, "path", &[("d", "M2 2")]),
            el(8, "path", &[("d", "M3 3")]),
            Op::Append(BODY, 2),
            Op::Append(2, 3),
            Op::Append(3, 4),
            Op::Append(3, 5),
            Op::Append(2, 6),
            Op::Append(6, 7),
            Op::Append(6, 8),
        ] {
            tree.apply(op);
        }
        let plain = |_| None;
        let parts = parts(&tree, 2, &plain, ((20.0, 20.0), (10.0, 10.0)), None).unwrap();
        assert_eq!(parts.children.len(), 3);
        // The transform wrapper repeats around each flattened child, so pan and zoom apply.
        assert_eq!(
            parts.children[0].1,
            r#"<g transform="translate(5 6) scale(2)"><path d="M0 0"></path></g>"#
        );
        assert_eq!(
            parts.children[1].1,
            r#"<g transform="translate(5 6) scale(2)"><path d="M1 1"></path></g>"#
        );
        // The opacity group stays whole: its children composite into one another before the
        // group opacity applies, which split layers could not reproduce.
        assert_eq!(
            parts.children[2].1,
            r#"<g opacity="0.5"><path d="M2 2"></path><path d="M3 3"></path></g>"#
        );
    }

    #[test]
    fn referenced_and_blending_groups_stay_whole() {
        let mut tree = Tree::default();
        let el = |id, tag: &str, attrs: &[(&str, &str)]| {
            let attrs = attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            Op::El(id, tag.into(), Props { attrs, ..Default::default() })
        };
        for op in [
            el(2, "svg", &[]),
            // Named groups are referenceable: flattening would repeat the wrapper per child
            // but rasterize only one piece, so `url(#wires)` would read a fragment.
            el(3, "g", &[("id", "wires")]),
            el(4, "path", &[("d", "M0 0")]),
            el(5, "path", &[("d", "M1 1")]),
            // A blend-mode group composites its children into one another first.
            el(6, "g", &[("mix-blend-mode", "multiply")]),
            el(7, "path", &[("d", "M2 2")]),
            el(8, "path", &[("d", "M3 3")]),
            Op::Append(BODY, 2),
            Op::Append(2, 3),
            Op::Append(3, 4),
            Op::Append(3, 5),
            Op::Append(2, 6),
            Op::Append(6, 7),
            Op::Append(6, 8),
        ] {
            tree.apply(op);
        }
        let plain = |_| None;
        let parts = parts(&tree, 2, &plain, ((20.0, 20.0), (10.0, 10.0)), None).unwrap();
        assert_eq!(parts.children.len(), 2);
        assert_eq!(
            parts.children[0].1,
            r#"<g id="wires"><path d="M0 0"></path><path d="M1 1"></path></g>"#
        );
        assert_eq!(
            parts.children[1].1,
            r#"<g mix-blend-mode="multiply"><path d="M2 2"></path><path d="M3 3"></path></g>"#
        );
    }

    #[test]
    fn cross_referencing_svgs_do_not_layer() {
        let mut tree = Tree::default();
        let el = |id, tag: &str, attrs: &[(&str, &str)]| {
            let attrs = attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            Op::El(id, tag.into(), Props { attrs, ..Default::default() })
        };
        for op in [
            el(2, "svg", &[]),
            // A text label following a path in another branch: layers rasterize alone and
            // could not resolve the reference, so the drawing stays one piece.
            el(3, "path", &[("id", "guide"), ("d", "M0 0")]),
            el(4, "text", &[]),
            el(5, "textpath", &[("href", "#guide")]),
            Op::Append(BODY, 2),
            Op::Append(2, 3),
            Op::Append(2, 4),
            Op::Append(4, 5),
        ] {
            tree.apply(op);
        }
        let plain = |_| None;
        assert!(parts(&tree, 2, &plain, ((20.0, 20.0), (10.0, 10.0)), None).is_none());
    }

    #[test]
    fn overflow_viewport_expands_only_outside_geometry() {
        let inside = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect x="1" y="1" width="2" height="2" fill="red"></rect></svg>"#;
        assert!(expand_overflow(inside, (10.0, 10.0), 2.0).is_none());

        let outside = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1" viewBox="0 0 1 1" overflow="visible"><path d="M-10 -10L100 100" stroke="black" fill="none"></path></svg>"#;
        let viewport = expand_overflow(outside, (1.0, 1.0), 2.0).unwrap();
        assert!(viewport.offset.0 < -10.0, "{viewport:?}");
        assert!(viewport.offset.1 < -10.0, "{viewport:?}");
        assert!(viewport.size.0 > 100.0, "{viewport:?}");
        assert!(viewport.size.1 > 100.0, "{viewport:?}");
        assert!(viewport.markup.contains("overflow=\"visible\""));
        assert!(viewport.markup.contains("viewBox=\"-"));
        assert!(viewport.markup.contains("<svg"));
    }

    #[test]
    fn overflow_viewport_includes_text_bounds() {
        warm_font_db();
        if font_db().is_empty() {
            return; // A fontless CI image cannot measure text, but can still parse shapes.
        }
        let text = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1" overflow="visible"><text x="-40" y="0" font-size="12">label</text></svg>"#;
        let viewport = expand_overflow(text, (1.0, 1.0), 2.0).unwrap();
        assert!(viewport.offset.0 <= -40.0, "{viewport:?}");
    }

    #[test]
    fn serializes_subtree_with_size_and_current_color() {
        let mut tree = Tree::default();
        let el = |id, tag: &str, attrs: &[(&str, &str)]| {
            let attrs = attrs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            Op::El(
                id,
                tag.into(),
                Props {
                    attrs,
                    ..Default::default()
                },
            )
        };
        for op in [
            el(
                2,
                "svg",
                &[
                    ("viewBox", "0 0 24 24"),
                    ("stroke", "currentColor"),
                    ("aria-hidden", "true"),
                ],
            ),
            el(3, "path", &[("d", "M1 1L2 2"), ("stroke", ""), ("filter", "brightness(120%)")]),
            Op::Txt(4, "a<b".into()),
            el(5, "text", &[]),
            Op::Append(BODY, 2),
            Op::Append(2, 3),
            Op::Append(2, 5),
            Op::Append(5, 4),
        ] {
            tree.apply(op);
        }
        assert_eq!(intrinsic_size(&tree, 2), Some((24.0, 24.0)));
        let red = Rgba {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        }
        .into();
        assert_eq!(
            markup(
                &tree,
                2,
                &|_| Some(Paints {
                    color: red,
                    fill: None,
                    stroke: None,
                    vars: Rc::default(),
                    opacity: None,
                    presentation: Vec::new(),
                    hidden: false,
                }),
                ((32.0, 32.0), (16.0, 16.0)),
                Some("Inter")
            ),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" font-family="Inter" stroke="rgba(255,0,0,1)" viewBox="0 0 24 24"><path d="M1 1L2 2"></path><text>a&lt;b</text></svg>"#
        );
        // CSS fill and opacity win over the attributes, and hidden elements are left out.
        let blue = Rgba {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        }
        .into();
        let css = |n: u64| {
            Some(Paints {
                color: red,
                fill: (n == 3).then_some(Paint::Color(blue)),
                stroke: (n == 2).then_some(Paint::None),
                vars: Rc::default(),
                opacity: (n == 3).then_some(0.5),
                presentation: Vec::new(),
                hidden: n == 5,
            })
        };
        assert_eq!(
            markup(&tree, 2, &css, ((20.0, 20.0), (10.0, 10.0)), None),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" stroke="none" viewBox="0 0 24 24"><path d="M1 1L2 2" fill="rgba(0,0,255,1)" opacity="0.5"></path></svg>"#
        );
    }

    /// A layer whose content sits in one corner crops down to it: the rewritten root carries
    /// the content bounds, and `layer_crop` reads them back for compositing.
    #[test]
    fn crop_shrinks_layers_to_their_content() {
        // One small rect in a big viewport, in the generated root form.
        let markup = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600" viewBox="0 0 800 600"><rect x="100" y="50" width="20" height="10" fill="red"/></svg>"#
        );
        let cropped = crop_layer_markup(&markup, (800.0, 600.0), 1.0).expect("small content crops");
        assert!(cropped.contains(r#"viewBox="99 49 22 12""#), "{cropped}");
        assert!(cropped.contains(r#"width="22""#), "{cropped}");
        assert!(cropped.contains(r#"height="12""#), "{cropped}");
        assert_eq!(layer_crop(&cropped, (800.0, 600.0)), Some((99.0, 49.0, 22.0, 12.0)));
        assert_eq!(layer_crop(&markup, (800.0, 600.0)), None);
    }

    /// Content filling most of the viewport, content in an element with its own viewBox, and
    /// empty layers keep the full-size raster.
    #[test]
    fn crop_leaves_full_or_foreign_viewports_alone() {
        let big = r#"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600" viewBox="0 0 800 600"><rect x="0" y="0" width="800" height="600" fill="red"/></svg>"#;
        assert!(crop_layer_markup(big, (800.0, 600.0), 1.0).is_none());
        let foreign = r#"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600" viewBox="0 0 10 10"><rect x="1" y="1" width="1" height="1" fill="red"/></svg>"#;
        assert!(crop_layer_markup(foreign, (800.0, 600.0), 1.0).is_none());
        let empty = r#"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="600" viewBox="0 0 800 600"></svg>"#;
        assert!(crop_layer_markup(empty, (800.0, 600.0), 1.0).is_none());
    }

    /// At 2x device scale the usvg bounds arrive in device px: the crop still lands on the
    /// same CSS-px region, and the device size scales with it.
    #[test]
    fn crop_scales_device_bounds_back_to_css() {
        let markup = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="1200" viewBox="0 0 800 600"><rect x="100" y="50" width="20" height="10" fill="red"/></svg>"#;
        let cropped = crop_layer_markup(markup, (800.0, 600.0), 2.0).expect("small content crops");
        assert!(cropped.contains(r#"viewBox="99 49 22 12""#), "{cropped}");
        assert!(cropped.contains(r#"width="44""#), "{cropped}");
        assert!(cropped.contains(r#"height="24""#), "{cropped}");
    }

}
