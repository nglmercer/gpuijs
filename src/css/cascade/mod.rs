//! Per-node cascade: matched rules + inline style -> resolved GPUI styles, walking the tree top-down.

mod declarations;
mod presentational;
mod pseudo;
mod resolve;
mod variables;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use declarations::parse_inline;
use gpui::{
    AlignItems, FlexDirection, Hsla, Rgba, StyleRefinement, TextStyleRefinement, black, white,
};
use lightningcss::declaration::DeclarationBlock;
use lightningcss::properties::overflow::OverflowKeyword;
use pseudo::generated;

use crate::css::props::{
    AppRegion, BgBox, BgLayer, ColorScheme, Counters, Disp, Float, GridAreas, ListStyle, Paint, Placement,
    REM, ScrollbarWidth, TableStyle, TextCase, Ws,
};
use crate::css::{
    ACTIVE, ContainerQuery, Entry, Env, FOCUS, FOCUS_VISIBLE, HOVER, Pseudo, States, Stylesheet,
    media_matches, select,
};
use crate::transition::{Animation, Transition};
use crate::tree::{HTML, IdMap, IdSet, Tree};

pub use pseudo::{PSEUDO, PSEUDO_TEXT, pseudo_id};
pub use variables::substitute;

/// A list item's `::marker` style (see `Computed::marker`): the text refinement to merge over
/// the item's own (color, font family, weight, size), and a plain-string `content` replacing
/// the `list-style-type` label when the rule sets one.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkerStyle {
    pub text: Option<TextStyleRefinement>,
    pub content: Option<String>,
}

/// A text field's `::placeholder` style: the color to draw placeholder text in (the rule's, or
/// the field's when the rule sets none), the effective opacity to apply to it, and the rule's
/// font refinement (`font-family`/`size`/`weight`/`style` it set), if any.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceholderStyle {
    pub color: Hsla,
    pub opacity: Option<f32>,
    pub text: Option<TextStyleRefinement>,
}

/// What `::-webkit-scrollbar`, `::-webkit-scrollbar-thumb` and `::-webkit-scrollbar-track` set
/// on a scroll container, for the host-painted overlay bars: the bar thickness along each axis
/// (`width` is the vertical bar's, `height` the horizontal's), the thumb's color and uniform
/// border radius, and the track's color. `None` fields fall back to `scrollbar-width`/
/// `scrollbar-color` and the overlay defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct WebkitScrollbar {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub thumb: Option<Hsla>,
    pub thumb_radius: Option<f32>,
    pub track: Option<Hsla>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverflowCascade {
    pub axes: [OverflowKeyword; 2],
    pub inherit: [bool; 2],
    /// Whether the cascade leaves both overflow axes under author declarations (needed for SVG,
    /// whose UA default is hidden even though CSS's initial value is visible).
    pub declared: bool,
    /// A rollback on either axis also rolls back SVG presentation attributes.
    pub reverted: bool,
}

impl OverflowCascade {
    pub fn resolve(self, parent: [OverflowKeyword; 2]) -> [OverflowKeyword; 2] {
        let [x, y] = std::array::from_fn(|axis| {
            if self.inherit[axis] { parent[axis] } else { self.axes[axis] }
        });
        let compute = |axis, other| match (axis, other) {
            (_, OverflowKeyword::Visible | OverflowKeyword::Clip) => axis,
            (OverflowKeyword::Visible, _) => OverflowKeyword::Auto,
            (OverflowKeyword::Clip, _) => OverflowKeyword::Hidden,
            _ => axis,
        };
        [compute(x, y), compute(y, x)]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StateStyle {
    pub style: StyleRefinement,
    pub overflow: OverflowCascade,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Computed {
    pub disp: Disp,
    pub overflow: [OverflowKeyword; 2],
    pub overflow_cascade: OverflowCascade,
    pub smooth_scroll: bool,
    pub zoom: f32,
    pub base: StyleRefinement,
    /// The element's `color`, inherited or set; what `currentColor` means inside it.
    pub color: Hsla,
    /// Inherited `accent-color`; `None` is `auto`.
    pub accent: Option<Hsla>,
    /// Inherited `caret-color`; `None` is `auto` (the text color).
    pub caret_color: Option<Hsla>,
    /// Inherited `scrollbar-width`.
    pub scrollbar_width: ScrollbarWidth,
    /// Inherited `scrollbar-color` as (thumb, track); `None` is `auto`.
    pub scrollbar_color: Option<(Hsla, Hsla)>,
    /// Inherited `color-scheme`: the schemes this element supports.
    pub color_scheme: ColorScheme,
    /// Whether this element's used color scheme is dark (`color-scheme` against the
    /// media preference): what `light-dark()` and the system colors resolved against.
    pub dark: bool,
    /// Inherited inline base direction.
    pub rtl: bool,
    /// `text-transform` for the text directly inside it.
    pub case: TextCase,
    /// `white-space` for the text directly inside it.
    pub ws: Ws,
    /// `pointer-events: none`: presses and hovers go to what is behind it.
    pub no_pointer: bool,
    /// The opaque color showing through behind the element, for host-drawn popups.
    pub backdrop: Hsla,
    /// Full styles with the state applied; gpui refines `base` with them while the state holds.
    /// Boxed: most elements have none, and an inline one would make every node several KB.
    pub hover: Option<Box<StateStyle>>,
    pub active: Option<Box<StateStyle>>,
    pub active_focus: Option<Box<StateStyle>>,
    pub active_focus_visible: Option<Box<StateStyle>>,
    pub focus: Option<Box<StateStyle>>,
    /// Hovered while focused; only computed when both states have rules.
    pub hover_focus: Option<Box<StateStyle>>,
    /// Focused visibly (`:focus-visible` as well as `:focus`); only computed when it has rules.
    pub focus_visible: Option<Box<StateStyle>>,
    /// The related element (ancestor, or preceding sibling for `+`/`~`) whose hover restyles
    /// this element (`group-hover:`), and the style it gives.
    pub group: Option<(u64, Box<StateStyle>)>,
    pub transition: Option<Transition>,
    /// A block-level `width: fit-content` box in block flow; gpui's block layout always stretches,
    /// so the renderer wraps it in a row that lets it shrink to its content.
    pub fit_block: bool,
    /// `float: left` or `right`.
    pub float: Option<Float>,
    /// `clip-path: polygon()` as normalized point coordinates.
    pub clip_polygon: Option<Vec<(f32, f32)>>,
    /// `position: fixed`: placed against the window, outside the scrolling page.
    pub fixed: bool,
    /// `position: sticky` (its `top` is kept in `base.inset.top`).
    pub sticky: bool,
    /// `field-sizing: content`: a text field grows with its text.
    pub field_grows: bool,
    /// `resize`; CSS's initial `none` stays `None`, and textarea applies its UA default.
    pub resize: Option<lightningcss::properties::ui::Resize>,
    /// Whether a control keeps its native chrome (`appearance` isn't `none`).
    pub native_appearance: bool,
    /// Paint order among overlapping positioned boxes.
    pub z_index: Option<i32>,
    pub app_region: Option<AppRegion>,
    /// CSS `fill`/`stroke` for SVG elements.
    pub fill: Option<Paint>,
    pub stroke: Option<Paint>,
    /// `fill` and `stroke` while hovered: an SVG shape's `:hover` (a map region's highlight).
    pub hover_paints: Option<(Option<Paint>, Option<Paint>)>,
    /// Custom properties in scope, for `var()`s in SVG attributes.
    pub vars: Rc<HashMap<String, String>>,
    /// A query container: the renderer reports its size for `@container` rules.
    pub container: bool,
    /// A `::before`/`::after` box's text (see `pseudo_id`).
    pub content: Option<String>,
    /// `counter-reset`, `-set` and `-increment`.
    pub counters: Option<Rc<Counters>>,
    /// SVG presentation properties CSS sets beyond fill and stroke, by attribute name.
    pub presentation: Vec<(&'static str, String)>,
    /// A running `@keyframes` animation; the renderer tracks its clock.
    pub animation: Option<Animation>,
    /// An `<img>`'s `object-fit` and `object-position`.
    pub image: Placement,
    pub list: ListStyle,
    pub table: TableStyle,
    /// `text-shadow` set on the element (`Some(None)`: `none`); it inherits.
    pub text_shadow: Option<Option<(Hsla, f32, f32)>>,
    /// Border sides of different colors, which `render` paints (see `Builder::border_sides`).
    pub border_sides: Option<[Hsla; 4]>,
    /// A simple SVG mask image and the color it is painted in.
    pub mask_image: Option<(String, Hsla)>,
    /// A `background-image: url()` and where it sits.
    pub bg_image: Option<(String, Placement)>,
    /// Gradient layers the element's own background can't draw, top first (`crate::background`).
    pub bg_layers: Rc<[BgLayer]>,
    /// First-layer `background-origin` and `background-clip` boxes.
    pub bg_origin: BgBox,
    pub bg_clip: BgBox,
    /// `order` among flex and grid siblings.
    pub order: i32,
    /// A text field's `::placeholder` style.
    pub placeholder: Option<PlaceholderStyle>,
    /// A list item's `::marker` style: color and font size for the marker text, and a `content`
    /// string replacing the `list-style-type` label when the rule sets one.
    pub marker: Option<MarkerStyle>,
    /// `::selection`'s (text color, background) for selected text in this subtree, inherited
    /// like `color`; `None` is the platform highlight. When a rule matched, the text color is
    /// `Some` (the rule's, or the element's when it sets none) and the background is the rule's
    /// or an ancestor rule's, when any sets one.
    pub selection: Option<(Option<Hsla>, Option<Hsla>)>,
    /// A dialog's `::backdrop` box, which a modal one covers the page with.
    pub backdrop_box: Option<Rc<Computed>>,
    /// The element's `::-webkit-scrollbar*` styles, when any of those rules match it.
    pub webkit_scrollbar: Option<Rc<WebkitScrollbar>>,
}

/// How a parent lays out its children, which decides how `fit-content` widths avoid stretching.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ParentLayout {
    Flow,
    FlexRow,
    FlexColumn { stretch: bool },
    Grid { stretch: bool },
}

impl ParentLayout {
    fn of(disp: Disp, s: &StyleRefinement) -> Self {
        match disp {
            Disp::Flex | Disp::InlineFlex => match s.flex_direction {
                Some(FlexDirection::Column | FlexDirection::ColumnReverse) => {
                    ParentLayout::FlexColumn {
                        stretch: matches!(s.align_items, None | Some(AlignItems::Stretch)),
                    }
                }
                _ => ParentLayout::FlexRow,
            },
            Disp::Grid | Disp::InlineGrid => ParentLayout::Grid {
                stretch: matches!(s.justify_items, None | Some(AlignItems::Stretch)),
            },
            _ => ParentLayout::Flow,
        }
    }
}

#[derive(Clone)]
struct Cascaded {
    overflow: [lightningcss::properties::overflow::OverflowKeyword; 2],
    overflow_cascade: OverflowCascade,
    fixed: bool,
    sticky: bool,
    field_grows: bool,
    resize: Option<lightningcss::properties::ui::Resize>,
    native_appearance: bool,
    app_region: Option<AppRegion>,
    z_index: Option<i32>,
    fill: Option<Paint>,
    stroke: Option<Paint>,
    presentation: Vec<(&'static str, String)>,
    animation: Option<Animation>,
    style: StyleRefinement,
    disp: Disp,
    inherited: Inherited,
    fit_block: bool,
    float: Option<Float>,
    clip_polygon: Option<Vec<(f32, f32)>>,
    transition: Option<Transition>,
    /// `container-type` makes it a query container, with these `container-name`s.
    container: Option<Vec<String>>,
    content: Option<String>,
    counters: Option<Rc<Counters>>,
    image: Placement,
    list: ListStyle,
    table: TableStyle,
    text_shadow: Option<Option<(Hsla, f32, f32)>>,
    border_sides: Option<[Hsla; 4]>,
    mask_image: Option<(String, Hsla)>,
    bg_image: Option<(String, Placement)>,
    bg_layers: Rc<[BgLayer]>,
    bg_origin: BgBox,
    bg_clip: BgBox,
    order: i32,
    dark: bool,
}

#[derive(Clone)]
struct Inherited {
    vars: Rc<HashMap<String, String>>,
    /// Ancestor query containers, innermost last, with their names.
    containers: Rc<Vec<(u64, Vec<String>)>>,
    color: Hsla,
    accent: Option<Hsla>,
    caret_color: Option<Hsla>,
    scrollbar_width: ScrollbarWidth,
    scrollbar_color: Option<(Hsla, Hsla)>,
    /// The parent's used `scroll-behavior` for an explicit `inherit`.
    smooth_scroll: bool,
    /// The parent's computed overflow, for an explicit `inherit` of a normally uninherited property.
    overflow: [OverflowKeyword; 2],
    color_scheme: ColorScheme,
    /// `::selection` colors in scope; see `Computed::selection`.
    selection: Option<(Option<Hsla>, Option<Hsla>)>,
    rtl: bool,
    case: TextCase,
    ws: Ws,
    no_pointer: bool,
    font_px: f32,
    /// Cumulative CSS/page zoom magnification.
    zoom: f32,
    /// `1ch` as a fraction of the font size, for the font in use.
    ch: f32,
    /// The opaque color showing through behind this element.
    backdrop: Hsla,
    layout: ParentLayout,
    /// The parent's `grid-template-areas`, for `grid-area: name`.
    grid_areas: Option<GridAreas>,
    /// The parent's explicit grid line names, for `grid-column: name` and `grid-row: name`.
    grid_column_lines: Option<crate::css::props::GridLineNames>,
    grid_row_lines: Option<crate::css::props::GridLineNames>,
}

/// Cascade results kept between restyles. A cascade depends only on the rules that matched, the
/// inline style and what the parent passes down, so equal inputs give equal results; most nodes
/// (rows, list items, chart parts) repeat their neighbours' or their own previous inputs exactly.
/// Valid for one stylesheet and environment: `Root` makes a new one when either changes.
#[derive(Default)]
pub struct StyleCache {
    /// Kept so the root's variables, and so every key built on them, stay the same between restyles.
    root_vars: Rc<HashMap<String, String>>,
    cascades: RefCell<HashMap<MemoKey, Cascaded>>,
    inline: RefCell<HashMap<String, Rc<DeclarationBlock<'static>>>>,
    /// What each node passed down to its children last time, so an unchanged node can be skipped.
    passed: RefCell<IdMap<Inherited>>,
}

/// What changed in the tree since the last restyle, as reported by the ops that changed it.
#[derive(Default)]
pub struct Changes {
    /// Restyle everything (new stylesheet, window or a fresh cache).
    pub all: bool,
    /// Nodes whose class, attributes or inline style changed.
    pub props: Vec<u64>,
    /// Nodes that gained, lost or reordered children.
    pub children: IdSet,
    /// Nodes appended or inserted (maybe moved from elsewhere); their subtrees restyle.
    pub attached: Vec<u64>,
    /// Nodes (whole subtrees) detached or removed; they keep no styles unless back in the tree.
    pub gone: Vec<u64>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        !self.all
            && self.props.is_empty()
            && self.children.is_empty()
            && self.attached.is_empty()
            && self.gone.is_empty()
    }
}

impl Inherited {
    fn same(&self, other: &Inherited) -> bool {
        Rc::ptr_eq(&self.vars, &other.vars)
            && self.containers == other.containers
            && self.color == other.color
            && self.accent == other.accent
            && self.caret_color == other.caret_color
            && self.scrollbar_width == other.scrollbar_width
            && self.scrollbar_color == other.scrollbar_color
            && self.smooth_scroll == other.smooth_scroll
            && self.overflow == other.overflow
            && self.color_scheme == other.color_scheme
            && self.selection == other.selection
            && self.rtl == other.rtl
            && self.case == other.case
            && self.ws == other.ws
            && self.no_pointer == other.no_pointer
            && self.font_px == other.font_px
            && self.zoom == other.zoom
            && self.ch == other.ch
            && self.backdrop == other.backdrop
            && self.layout == other.layout
            && self.grid_areas == other.grid_areas
            && self.grid_column_lines == other.grid_column_lines
            && self.grid_row_lines == other.grid_row_lines
    }
}

/// Everything a cascade reads. Variables are compared by identity: the cache hands out the same
/// `Rc` for the same inputs, so unchanged ancestors keep their children's keys stable.
#[derive(PartialEq, Eq, Hash)]
struct MemoKey {
    /// Matched entries by address; entries live as long as the stylesheet, which outlives the cache.
    entries: Vec<usize>,
    /// Inline styles are interned by text in the cache, so identity is equality here too.
    inline: usize,
    vars: usize,
    color: [u32; 4],
    accent: Option<[u32; 4]>,
    caret_color: Option<[u32; 4]>,
    scrollbar_width: ScrollbarWidth,
    scrollbar_color: Option<([u32; 4], [u32; 4])>,
    smooth_scroll: bool,
    overflow: [u8; 2],
    color_scheme: ColorScheme,
    /// The inherited `::selection` colors: a cascade passes them down, so they key it.
    selection: Option<(Option<[u32; 4]>, Option<[u32; 4]>)>,
    rtl: bool,
    case: TextCase,
    ws: Ws,
    no_pointer: bool,
    font_px: u32,
    zoom: u32,
    ch: u32,
    backdrop: [u32; 4],
    layout: ParentLayout,
    /// The parent's grid areas by identity: cascades are cached, so equal areas share an `Rc`.
    grid_areas: usize,
    grid_column_lines: usize,
    grid_row_lines: usize,
}

/// Bound on remembered cascades; dropped wholesale when exceeded (e.g. a long animation of
/// changing inline styles), which only costs the next restyle its hits.
const CACHE_LIMIT: usize = 50_000;

/// A full restyle from scratch.
#[cfg(test)]
pub fn compute(
    tree: &Tree,
    sheet: &Stylesheet,
    env: &Env,
    fonts: &dyn Fn(&str) -> Option<f32>,
) -> IdMap<Rc<Computed>> {
    let changes = Changes {
        all: true,
        ..Default::default()
    };
    restyle(
        tree,
        sheet,
        env,
        fonts,
        &StyleCache::default(),
        &IdMap::default(),
        IdMap::default(),
        &changes,
    )
}

/// Styles for the tree after `changes`, reusing `prev` wherever nothing that a node's style
/// depends on changed. See `restyle_in_place`.
#[cfg(test)]
pub fn restyle(
    tree: &Tree,
    sheet: &Stylesheet,
    env: &Env,
    fonts: &dyn Fn(&str) -> Option<f32>,
    cache: &StyleCache,
    sizes: &IdMap<(f32, f32)>,
    mut prev: IdMap<Rc<Computed>>,
    changes: &Changes,
) -> IdMap<Rc<Computed>> {
    restyle_in_place(tree, sheet, env, fonts, cache, sizes, &mut prev, changes);
    prev
}

/// What a restyle did: see `restyle_in_place`.
#[derive(Debug, Default)]
pub struct Restyled {
    /// Nodes whose computed style (or generated boxes) changed in a way that can change layout.
    pub changed: Vec<u64>,
    /// Every node styled again; any of its computed style or generated boxes may differ.
    pub visited: IdSet,
}

/// Updates `styles` for `changes`, visiting only the nodes that may restyle; returns those and
/// the ones whose computed style (or generated boxes) changed. A node is redone when:
/// - its own or an ancestor's props changed (descendant selectors read ancestors),
/// - a sibling's props or its parent's children changed (`:last-child`, `+`, `~`), for the node
///   itself; its subtree follows only if what it passes down changes,
/// - with `:has()` rules in the sheet, a descendant changed,
/// - what its parent passes down changed.
pub fn restyle_in_place(
    tree: &Tree,
    sheet: &Stylesheet,
    env: &Env,
    fonts: &dyn Fn(&str) -> Option<f32>,
    cache: &StyleCache,
    sizes: &IdMap<(f32, f32)>,
    styles: &mut IdMap<Rc<Computed>>,
    changes: &Changes,
) -> Restyled {
    if cache.cascades.borrow().len() > CACHE_LIMIT || cache.inline.borrow().len() > CACHE_LIMIT {
        // The variables in `passed` point into dropped cascades' keys' world; start over cleanly.
        cache.cascades.borrow_mut().clear();
        cache.inline.borrow_mut().clear();
        cache.passed.borrow_mut().clear();
    }
    let mut subtrees = IdSet::default();
    let mut nodes = IdSet::default();
    let alive = |id: &&u64| tree.nodes.contains_key(*id);
    let ancestors = |id: u64| std::iter::successors(tree.get(id).parent, |&a| tree.get(a).parent);
    // Collected as sets first: a 10k-row mount or update names the same parent 10k times, and
    // adding its children once per mention is quadratic.
    let mut sibling_parents = IdSet::default();
    for &id in changes.props.iter().filter(alive) {
        subtrees.insert(id);
        sibling_parents.extend(tree.get(id).parent);
    }
    // An attached node may have moved under new ancestors, which descendant selectors read.
    subtrees.extend(changes.attached.iter().filter(alive));
    let reparented = || changes.children.iter().filter(alive).copied();
    // Reordering a disabled fieldset may change its first legend, and with it the disabled
    // state of controls in two otherwise unchanged subtrees.
    subtrees.extend(reparented().filter(|&id| {
        let node = tree.get(id);
        node.tag == "fieldset" && node.declares_disabled()
    }));
    for id in sibling_parents.iter().copied().chain(reparented()) {
        // Without sibling selectors, siblings can't restyle: an unchanged child (a row next to
        // the one that changed or moved) keeps its style.
        if sheet.reads_siblings {
            nodes.extend(tree.get(id).children.iter().copied());
        }
        if sheet.has_has {
            nodes.extend(ancestors(id));
        }
    }
    // `:indeterminate` on radios is a group state, not a sibling or ancestor state: checking one
    // member can restyle another member anywhere in the same form/tree.
    if sheet.has_indeterminate
        && changes.props.iter().filter(alive).any(|&id| {
            let node = tree.get(id);
            node.tag == "input"
                && node.props.attrs.get("type").is_some_and(|t| t.trim().eq_ignore_ascii_case("radio"))
        })
    {
        nodes.extend(tree.nodes.iter().filter_map(|(&id, node)| {
            (node.tag == "input"
                && node.props.attrs.get("type").is_some_and(|t| t.trim().eq_ignore_ascii_case("radio")))
            .then_some(id)
        }));
    }
    nodes.extend(reparented());
    if sheet.has_has {
        // A changed node's own ancestors start at its parent.
        nodes.extend(&sibling_parents);
        // And what a `:has()` on one of them styles further down (`.a:has(> b) > input`).
        let anchors: Vec<u64> = nodes.iter().copied().collect();
        for anchor in anchors {
            nodes.extend(super::select::has_dependents(anchor).iter().filter(alive));
        }
    }
    let root = Inherited {
        vars: cache.root_vars.clone(),
        containers: Rc::default(),
        color: black(),
        accent: None,
        caret_color: None,
        scrollbar_width: ScrollbarWidth::Auto,
        scrollbar_color: None,
        smooth_scroll: false,
        overflow: [OverflowKeyword::Visible; 2],
        color_scheme: ColorScheme::default(),
        selection: None,
        rtl: false,
        case: TextCase::None,
        ws: Ws::Collapse,
        no_pointer: false,
        font_px: REM,
        zoom: 1.0,
        ch: fonts(".SystemUIFont").unwrap_or(0.5),
        backdrop: white(),
        layout: ParentLayout::Flow,
        grid_areas: None,
        grid_column_lines: None,
        grid_row_lines: None,
    };
    let walk = Walk {
        tree,
        sheet,
        env,
        fonts,
        cache,
        sizes,
        all: changes.all,
        subtrees: &subtrees,
        nodes: &nodes,
        done: RefCell::default(),
        changed: RefCell::default(),
        twins: RefCell::default(),
        recent: RefCell::default(),
    };
    // Depth below the root, or `None` for a node outside the document (detached).
    let depth = |id: u64| {
        let mut n = 0;
        let mut at = id;
        while let Some(p) = tree.get(at).parent {
            (n, at) = (n + 1, p);
        }
        (at == HTML).then_some(n)
    };
    if changes.all {
        styles.clear();
        walk.visit(HTML, &root, false, false, styles);
        cache.passed.borrow_mut().retain(|id, _| styles.contains_key(id));
        return walk.finish();
    }
    // Nodes that left the document drop their styles, so they restyle in full if they come back.
    for &id in &changes.gone {
        if tree.nodes.contains_key(&id) && depth(id).is_some() {
            continue;
        }
        for key in [id, pseudo_id(id, Pseudo::Before), pseudo_id(id, Pseudo::After)] {
            styles.remove(&key);
        }
        cache.passed.borrow_mut().remove(&id);
    }
    // Grown once, not rehashed step by step while a big mount inserts thousands of nodes.
    styles.reserve(tree.nodes.len().saturating_sub(styles.len()));
    // Outermost first, so each one's parent has passed down its new values.
    let mut roots: Vec<(usize, u64)> = subtrees
        .iter()
        .chain(&nodes)
        .filter(|id| tree.nodes.contains_key(*id))
        .filter_map(|&id| Some((depth(id)?, id)))
        .collect();
    roots.sort_unstable();
    roots.dedup();
    for (_, id) in roots {
        if walk.done.borrow().contains(&id) {
            continue;
        }
        let passed = match tree.get(id).parent {
            None => Some(root.clone()),
            Some(p) => cache.passed.borrow().get(&p).cloned(),
        };
        // A parent never styled is new; its own restyle (it is a root too) covers this node.
        if let Some(passed) = passed {
            walk.visit(id, &passed, false, false, styles);
        }
    }
    walk.finish()
}

fn hsla_bits(c: Hsla) -> [u32; 4] {
    [c.h.to_bits(), c.s.to_bits(), c.l.to_bits(), c.a.to_bits()]
}

/// (origin tier, layer rank, specificity, source order); sorted ascending, later wins.
type CascadeKey = (u8, u32, u32, u32);

struct Walk<'a> {
    tree: &'a Tree,
    sheet: &'a Stylesheet,
    env: &'a Env,
    /// An installed font's `1ch` (its "0") as a fraction of its size; `None` if not installed.
    fonts: &'a dyn Fn(&str) -> Option<f32>,
    cache: &'a StyleCache,
    /// Query containers' laid-out sizes (width, height) from the last frame.
    sizes: &'a IdMap<(f32, f32)>,
    all: bool,
    /// Redo these nodes and everything below them.
    subtrees: &'a IdSet,
    /// Redo these nodes; their subtrees only if what they pass down changes.
    nodes: &'a IdSet,
    /// Nodes redone in this restyle.
    done: RefCell<IdSet>,
    /// Nodes whose computed style or generated boxes changed in a way that can change layout.
    changed: RefCell<Vec<u64>>,
    /// Nodes styled as a copy of another's (`twin`), by the original's id.
    twins: RefCell<IdMap<u64>>,
    /// Recently styled children by (the original of) their parent: candidates for `twin`.
    recent: RefCell<IdMap<Vec<u64>>>,
}

/// Whether two styles lay out the same: they differ at most in what is only painted (colors,
/// shadows, opacity, visibility, the styles of states, which apply only while hovered or focused).
pub fn same_layout(a: &Computed, b: &Computed) -> bool {
    let layout = |c: &Computed| {
        let mut s = c.base.clone();
        s.background = None;
        s.border_color = None;
        s.border_style = None;
        s.corner_radii = Default::default();
        s.box_shadow = None;
        s.inset_shadow = None;
        s.mouse_cursor = None;
        s.opacity = None;
        s.visibility = None;
        if let Some(t) = s.text.as_mut() {
            t.color = None;
            t.background_color = None;
            t.underline = None;
            t.strikethrough = None;
        }
        s
    };
    a.disp == b.disp
        && a.case == b.case
        && a.ws == b.ws
        && a.order == b.order
        && a.fit_block == b.fit_block
        && a.fixed == b.fixed
        && a.sticky == b.sticky
        && a.field_grows == b.field_grows
        && a.container == b.container
        && a.content == b.content
        && a.counters == b.counters
        && a.animation == b.animation
        && layout(a) == layout(b)
}

/// `top` composited over an opaque `bottom`.
pub(super) fn over(top: Hsla, bottom: Hsla) -> Hsla {
    let (t, b) = (Rgba::from(top), Rgba::from(bottom));
    let mix = |t: f32, b: f32| t * top.a + b * (1.0 - top.a);
    Rgba {
        r: mix(t.r, b.r),
        g: mix(t.g, b.g),
        b: mix(t.b, b.b),
        a: 1.0,
    }
    .into()
}

/// Marker properties put before a background whose gradients interpolate in Oklab/Oklch.
pub(super) const OKLAB_GRADIENT: &str = "-gpuijs-oklab-gradient";
pub(super) const OKLCH_GRADIENT: &str = "-gpuijs-oklch-gradient";

impl Walk<'_> {
    /// A node styled in this pass whose style this one can take as is (style sharing, as browsers
    /// do): same tag, classes, attributes and inline style, under a parent that is itself the same
    /// (so descendant selectors match alike) and passes down the same values. Not with sibling or
    /// `:has()` selectors, which read more than that, nor for styles naming an ancestor's id.
    fn twin(&self, id: u64, parent: &Inherited, styles: &IdMap<Rc<Computed>>) -> Option<u64> {
        if self.sheet.reads_siblings || self.sheet.has_has {
            return None;
        }
        let node = self.tree.get(id);
        let p = node.parent?;
        // Identical legends can pass different disabled states to their descendants.
        if node.tag == "legend" && self.tree.get(p).tag == "fieldset" && self.tree.get(p).declares_disabled() {
            return None;
        }
        let key = self.twins.borrow().get(&p).copied().unwrap_or(p);
        let recent = self.recent.borrow();
        let passed = self.cache.passed.borrow();
        let empty = |n: &crate::tree::Node| n.props.value.as_deref().unwrap_or("").is_empty();
        recent.get(&key)?.iter().copied().find(|&t| {
            let other = self.tree.get(t);
            let (a, b) = (&other.props, &node.props);
            styles.get(&t).is_some_and(|c| c.group.is_none() && !c.container)
                && other.tag == node.tag
                && a.id.is_none()
                && b.id.is_none()
                && a.class == b.class
                && a.style == b.style
                && a.attrs == b.attrs
                && a.disabled == b.disabled
                && a.modal == b.modal
                && a.placeholder.is_some() == b.placeholder.is_some()
                && empty(other) == empty(node)
                && other.children.is_empty() == node.children.is_empty()
                && other
                    .parent
                    .and_then(|op| passed.get(&op))
                    .is_some_and(|i| i.same(parent))
        })
    }

    /// Notes how `id` was styled, for `twin`: from `twin`, or as a new candidate.
    fn shared(&self, id: u64, twin: Option<u64>) {
        let Some(p) = self.tree.get(id).parent else {
            return;
        };
        let mut twins = self.twins.borrow_mut();
        let key = twins.get(&p).copied().unwrap_or(p);
        match twin {
            Some(t) => {
                let root = twins.get(&t).copied().unwrap_or(t);
                twins.insert(id, root);
            }
            None => {
                // A few, for siblings that alternate (zebra rows).
                let mut recent = self.recent.borrow_mut();
                let list = recent.entry(key).or_default();
                list.insert(0, id);
                list.truncate(4);
            }
        }
    }

    /// `parent_changed`: the parent passes down something different from last time.
    /// `in_subtree`: an ancestor's subtree is being redone.
    fn finish(self) -> Restyled {
        Restyled {
            changed: self.changed.into_inner(),
            visited: self.done.into_inner(),
        }
    }

    /// A node that needn't be redone keeps its styles, and so does its subtree.
    fn visit(
        &self,
        id: u64,
        parent: &Inherited,
        parent_changed: bool,
        in_subtree: bool,
        styles: &mut IdMap<Rc<Computed>>,
    ) {
        let node = self.tree.get(id);
        if node.is_text() {
            return;
        }
        let in_subtree = in_subtree || self.all || self.subtrees.contains(&id);
        let redo = in_subtree || parent_changed || self.nodes.contains(&id);
        let passed = self.cache.passed.borrow().get(&id).cloned();
        if !redo && passed.is_some() && styles.contains_key(&id) {
            return;
        }
        if !self.done.borrow_mut().insert(id) {
            return;
        }
        let generated = [pseudo_id(id, Pseudo::Before), pseudo_id(id, Pseudo::After)];
        let old = generated.map(|g| styles.remove(&g));
        let was = styles.remove(&id);
        let twin = self.twin(id, parent, styles);
        let inherited = match twin {
            Some(twin) => {
                for (from, to) in [(twin, id), (pseudo_id(twin, Pseudo::Before), generated[0]), (pseudo_id(twin, Pseudo::After), generated[1])] {
                    if let Some(c) = styles.get(&from).cloned() {
                        styles.insert(to, c);
                    }
                }
                self.cache.passed.borrow()[&twin].clone()
            }
            None => self.node(id, parent, styles),
        };
        self.shared(id, twin);
        let same = |a: Option<&Computed>, b: Option<&Computed>| match (a, b) {
            (Some(a), Some(b)) => same_layout(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        let same = same(was.as_deref(), styles.get(&id).map(|c| &**c))
            && old.iter().zip(&generated).all(|(o, g)| same(o.as_deref(), styles.get(g).map(|c| &**c)));
        if !same {
            self.changed.borrow_mut().push(id);
        }
        let changed = passed.is_none_or(|p| !p.same(&inherited));
        self.cache.passed.borrow_mut().insert(id, inherited.clone());
        // Children that restyle anyway are roots of their own (`restyle_in_place`).
        if !changed && !in_subtree {
            return;
        }
        for &child in &node.children {
            self.visit(child, &inherited, changed, in_subtree, styles);
        }
    }

    /// Matches and cascades one node; returns what it passes down to its children.
    fn node(&self, id: u64, parent: &Inherited, out: &mut IdMap<Rc<Computed>>) -> Inherited {
        let node = self.tree.get(id);
        let mut base = Vec::new();
        let mut stateful = Vec::new();
        let mut pseudo: [Vec<&Entry>; 9] = Default::default();
        for e in self
            .sheet
            .candidates(&node.tag, node.props.id.as_deref(), &node.classes)
        {
            let rule = &self.sheet.rules[e.rule];
            if !media_matches(&rule.media, self.env)
                || !self.containers_match(&rule.containers, parent)
            {
                continue;
            }
            // shortcut: a generated box's state rules (`hover:after:`) don't apply.
            if let Some(kind) = e.pseudo {
                if e.states == 0 && select::matches_entry(e, self.tree, id, 0, None) {
                    pseudo[kind as usize].push(e);
                }
                continue;
            }
            if e.states != 0 {
                stateful.push(e);
            } else if select::matches_entry(e, self.tree, id, 0, None) {
                base.push(e);
            }
        }
        // Looked up by `&str` first: a list's rows share a few texts, and copying each to probe
        // the map cost a String per node.
        let inline = node.props.style.as_deref().map(|text| {
            let mut parsed = self.cache.inline.borrow_mut();
            if let Some(block) = parsed.get(text) {
                return block.clone();
            }
            let block = Rc::new(parse_inline(text));
            parsed.insert(text.to_owned(), block.clone());
            block
        });

        let dimensions = presentational::ImageDimensions::from_node(node);
        let cascade = |entries: &[&Entry]| {
            let mut values = self.memo_cascade(entries, &inline, parent);
            if let Some(dimensions) = &dimensions {
                dimensions.apply(&mut values.style, values.inherited.zoom);
            }
            values
        };
        let Cascaded {
            mut style,
            disp,
            overflow,
            overflow_cascade,
            mut inherited,
            fit_block,
            float,
            clip_polygon,
            transition,
            fixed,
            sticky,
            field_grows,
            resize,
            native_appearance,
            app_region,
            z_index,
            fill,
            stroke,
            presentation,
            animation,
            container,
            content: _,
            counters,
            image,
            list,
            table,
            text_shadow,
            border_sides,
            mask_image,
            bg_image,
            bg_layers,
            bg_origin,
            bg_clip,
            order,
            dark,
        } = cascade(&base);
        // A modal dialog participates in the browser top layer even when an author
        // class (Desktop's `.tooltip-host`) sets another `position`. gpui marks
        // fixed boxes separately and represents the position itself as absolute.
        let fixed = if node.tag == "dialog" && node.props.modal {
            style.position = Some(gpui::Position::Absolute);
            true
        } else {
            fixed
        };
        inherited.layout = ParentLayout::of(disp, &style);
        inherited.containers = match &container {
            Some(names) => {
                let mut chain = (*parent.containers).clone();
                chain.push((id, names.clone()));
                Rc::new(chain)
            }
            None => parent.containers.clone(),
        };
        // The related element whose hover restyles this one: an ancestor a stateful selector
        // binds its `:hover` to (`.group:hover .x`), or a preceding sibling for `+`/`~`
        // (`#a:hover + #b`), an ancestor's preceding siblings included (`#a:hover + .wrap .b`).
        // shortcut: only the nearest such element counts; a second `group-hover` level is ignored.
        let mut related: Vec<(u64, bool)> = Vec::new();
        {
            let preceding = |of: u64, tree: &Tree| -> Vec<u64> {
                let Some(parent) = tree.get(of).parent else {
                    return Vec::new();
                };
                let siblings = &tree.get(parent).children;
                let Some(pos) = siblings.iter().position(|&c| c == of) else {
                    return Vec::new();
                };
                siblings[..pos]
                    .iter()
                    .rev()
                    .copied()
                    .filter(|&c| !tree.get(c).is_text())
                    .collect()
            };
            related.extend(preceding(id, &self.tree).into_iter().map(|s| (s, false)));
            let mut a = self.tree.get(id).parent;
            while let Some(p) = a {
                related.push((p, true));
                related.extend(preceding(p, &self.tree).into_iter().map(|s| (s, false)));
                a = self.tree.get(p).parent;
            }
        }
        let found = stateful
            .iter()
            // Only those hovering a related element can find one; walking for `hover:` ones can't.
            .filter(|e| e.ancestor_states & HOVER != 0)
            .find_map(|e| {
                related.iter().find_map(|&(cand, is_ancestor)| {
                    select::matches_entry(e, self.tree, id, 0, Some(cand)).then_some((cand, is_ancestor))
                })
            });
        let (group, group_is_ancestor) = found.unzip();
        let group_is_ancestor = group_is_ancestor.unwrap_or(false);
        // The element is inside its group, so hovering it hovers the group too; a sibling
        // trigger is not hovered by hovering this element, so its rules stay group-only.
        let with_group = |states: States, group: Option<u64>| {
            let wanted = if group.is_some() {
                states | HOVER
            } else {
                states
            };
            let extra: Vec<&Entry> = stateful
                .iter()
                .copied()
                .filter(|e| {
                    e.states & wanted != 0 && select::matches_entry(e, self.tree, id, states, group)
                })
                .collect();
            if extra.is_empty() {
                return None;
            }
            let all: Vec<&Entry> = base.iter().copied().chain(extra).collect();
            Some(cascade(&all))
        };
        let with_state = |states: States| {
            with_group(states, group.filter(|_| group_is_ancestor && states & HOVER != 0))
        };
        let state_style = |c: Cascaded| Box::new(StateStyle {
            style: c.style,
            overflow: c.overflow_cascade,
        });
        let (hover, hover_paints) = match with_state(HOVER) {
            Some(mut c) => {
                let paints = (c.fill.take(), c.stroke.take());
                (Some(state_style(c)), Some(paints))
            }
            None => (None, None),
        };
        let focus = with_state(FOCUS).map(state_style);
        let hover_focus = match hover.is_some() && focus.is_some() {
            true => with_state(HOVER | FOCUS).map(state_style),
            false => None,
        };
        let has_active = stateful.iter().any(|e| e.states & ACTIVE != 0);
        let has_focus_visible = stateful.iter().any(|e| e.states & FOCUS_VISIBLE != 0);
        let focus_visible = match has_focus_visible {
            true => with_state(FOCUS | FOCUS_VISIBLE).map(state_style),
            false => None,
        };
        let computed = Computed {
            zoom: inherited.zoom,
            color: inherited.color,
            accent: inherited.accent,
            caret_color: inherited.caret_color,
            scrollbar_width: inherited.scrollbar_width,
            scrollbar_color: inherited.scrollbar_color,
            smooth_scroll: inherited.smooth_scroll,
            color_scheme: inherited.color_scheme,
            dark,
            rtl: inherited.rtl,
            case: inherited.case,
            ws: inherited.ws,
            no_pointer: inherited.no_pointer,
            backdrop: inherited.backdrop,
            disp,
            overflow,
            overflow_cascade,
            hover,
            active: with_state(HOVER | ACTIVE).map(state_style),
            active_focus: has_active
                .then(|| with_state(HOVER | ACTIVE | FOCUS))
                .flatten()
                .map(state_style),
            active_focus_visible: (has_active && has_focus_visible)
                .then(|| with_state(HOVER | ACTIVE | FOCUS | FOCUS_VISIBLE))
                .flatten()
                .map(state_style),
            focus,
            hover_focus,
            focus_visible,
            group: group.and_then(|g| Some((g, state_style(with_group(0, Some(g))?)))),
            base: style,
            fit_block,
            float,
            clip_polygon,
            transition,
            fixed,
            sticky,
            field_grows,
            resize,
            native_appearance,
            app_region,
            z_index,
            fill,
            stroke,
            hover_paints,
            vars: inherited.vars.clone(),
            container: container.is_some(),
            content: None,
            counters,
            presentation,
            animation,
            image,
            list,
            table,
            text_shadow,
            border_sides,
            mask_image,
            bg_image,
            bg_layers,
            bg_origin,
            bg_clip,
            order,
            placeholder: None,
            marker: None,
            selection: inherited.selection,
            backdrop_box: None,
            webkit_scrollbar: None,
        };
        let mut computed = computed;
        // An SVG `opacity` attribute is a style below every CSS rule (presentation attributes are),
        // so a CSS transition animates it: MUI X Charts fades pie slices by attribute.
        if let Some(o) = node.props.attrs.get("opacity").and_then(|v| v.trim().parse().ok()) {
            let states = [&mut computed.hover, &mut computed.focus, &mut computed.active];
            let states = states.into_iter().flatten().map(|s| &mut s.style);
            for s in std::iter::once(&mut computed.base).chain(states) {
                s.opacity.get_or_insert(o);
            }
        }
        self.apply_pseudo_styles(&pseudo, node.tag == "dialog", &mut inherited, &mut computed);
        out.insert(id, Rc::new(computed));
        // Generated boxes inherit from the element, so they cascade after it.
        for (kind, entries) in [Pseudo::Before, Pseudo::After].into_iter().zip(&pseudo) {
            if entries.is_empty() {
                continue;
            }
            let c = self.memo_cascade(entries, &None, &inherited);
            if c.content.is_none() || c.disp == Disp::None {
                continue; // Without `content` there is no box.
            }
            out.insert(pseudo_id(id, kind), Rc::new(generated(c)));
        }
        inherited
    }

    /// `@container` conditions, each against the nearest ancestor container it names, at its size
    /// from the last layout; before its first layout, the window's size stands in.
    fn containers_match(&self, queries: &[ContainerQuery], parent: &Inherited) -> bool {
        queries.iter().all(|q| {
            let named = |(_, names): &&(u64, Vec<String>)| {
                q.name.as_ref().is_none_or(|n| names.contains(n))
            };
            // No such container: the condition is unknown, which doesn't match.
            let Some((id, _)) = parent.containers.iter().rev().find(named) else {
                return false;
            };
            let env = match self.sizes.get(id) {
                Some(&(width, height)) => Env {
                    width,
                    height,
                    ..*self.env
                },
                None => *self.env,
            };
            media_matches(std::slice::from_ref(&q.query), &env)
        })
    }

    fn memo_cascade(
        &self,
        matched: &[&Entry],
        inline: &Option<Rc<DeclarationBlock<'static>>>,
        parent: &Inherited,
    ) -> Cascaded {
        let key = MemoKey {
            entries: matched
                .iter()
                .map(|&e| std::ptr::from_ref(e) as usize)
                .collect(),
            inline: inline.as_ref().map_or(0, |b| Rc::as_ptr(b) as usize),
            vars: Rc::as_ptr(&parent.vars) as usize,
            color: hsla_bits(parent.color),
            accent: parent.accent.map(hsla_bits),
            caret_color: parent.caret_color.map(hsla_bits),
            scrollbar_width: parent.scrollbar_width,
            scrollbar_color: parent.scrollbar_color.map(|(t, b)| (hsla_bits(t), hsla_bits(b))),
            smooth_scroll: parent.smooth_scroll,
            overflow: parent.overflow.map(|o| o as u8),
            color_scheme: parent.color_scheme,
            selection: parent
                .selection
                .map(|(fg, bg)| (fg.map(hsla_bits), bg.map(hsla_bits))),
            rtl: parent.rtl,
            case: parent.case,
            ws: parent.ws,
            no_pointer: parent.no_pointer,
            font_px: parent.font_px.to_bits(),
            zoom: parent.zoom.to_bits(),
            ch: parent.ch.to_bits(),
            backdrop: hsla_bits(parent.backdrop),
            layout: parent.layout,
            grid_areas: parent.grid_areas.as_ref().map_or(0, |a| Rc::as_ptr(a) as usize),
            grid_column_lines: parent.grid_column_lines.as_ref().map_or(0, |a| Rc::as_ptr(a) as usize),
            grid_row_lines: parent.grid_row_lines.as_ref().map_or(0, |a| Rc::as_ptr(a) as usize),
        };
        if let Some(hit) = self.cache.cascades.borrow().get(&key) {
            return hit.clone();
        }
        let empty = DeclarationBlock::default();
        let cascaded = self.cascade(matched, inline.as_deref().unwrap_or(&empty), parent);
        self.cache
            .cascades
            .borrow_mut()
            .insert(key, cascaded.clone());
        cascaded
    }
}
