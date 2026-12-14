//! Tree + computed styles -> GPUI elements, rebuilt on every render.

mod benchmark;
mod bridge;
mod controls;
mod editable;
mod elements;
mod events;
mod fonts;
mod hover;
mod images;
mod inline;
mod inspection;
mod layers;
mod layout;
mod media_view;
mod messages;
mod range_geometry;
mod scrolling;
mod style;
mod svg_view;
mod tables;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use benchmark::BenchState;
use controls::{Input, RangeEntry};
use events::{Reported, WheelPending, dom_key};
use fonts::text_metrics;
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{
    AppContext, Bounds, Context, FocusHandle, Image, ImageFormat, IntoElement,
    ParentElement, Pixels, Render, RenderImage, ScrollHandle, Styled, Subscription, WeakEntity,
    Window, WindowAppearance, canvas, div,
};
use serde_json::json;
use svg_view::{Rasterize, RasterizedSvg};

use crate::css::cascade::{Changes, Computed, StyleCache};
use crate::css::props::Disp;
use crate::css::{Env, Stylesheet};
use crate::cull::Cull;
use crate::media::Player;
use crate::protocol::{Inspection, Msg};
use crate::transition::Look;
use crate::tree::{HTML, IdMap, IdSet, Tree};
use crate::{bench, cull, editing, native};

pub use bridge::Bridge;

/// Whether a window appearance is the dark scheme: the one place the host turns the
/// platform's appearance (macOS's, or Linux's desktop-portal color scheme, which gpui
/// reports through the same `Window::appearance`) into the `prefers-color-scheme` its
/// cascade and `matchMedia` follow.
fn dark_appearance(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Pointer and focus state, tracked here rather than by gpui so state styles can be combined and animated.
#[derive(Default)]
struct UiState {
    hovered: bool,
    focused: bool,
    /// When the state last changed and what was on screen at that moment, for transitions.
    changed: Option<(Instant, Look)>,
}

pub struct Root {
    _focus_keys: Subscription,
    _keystrokes: Subscription,
    _key_ups: Subscription,
    this: WeakEntity<Root>,
    tree: Tree,
    sheet: Stylesheet,
    /// The app's stylesheet alone, and the `<style>`s libraries injected, which `sheet` combines.
    app_sheet: Stylesheet,
    injected: Vec<String>,
    // Shared: style-sharing twins (a list's rows) point at one computed style.
    styles: IdMap<std::rc::Rc<Computed>>,
    /// Cascade results for the current stylesheet and environment.
    style_cache: StyleCache,
    /// What commits changed since the last restyle.
    changes: Changes,
    states: IdMap<UiState>,
    hover_styled: IdSet,
    css_hover: Vec<u64>,
    hover_redraw: bool,
    /// Elements whose hover restyles a descendant (`group-hover:`), so their hover is tracked:
    /// how many styled nodes name each.
    groups: IdMap<u32>,
    /// The group each styled node names, if any.
    group_of: IdMap<u64>,
    /// Styled nodes with a `transition`.
    transitioning: IdSet,
    /// What removed nodes' styles held, dropped with the tree's garbage once a draw has answered JS.
    garbage: Vec<Box<dyn std::any::Any>>,
    /// Set while building when a transition is still running.
    animating: Cell<bool>,
    dirty: bool,
    env: Option<Env>,
    bridge: Bridge,
    /// Fonts' `1ch` as a fraction of their size (`None`: not installed), looked up as the cascade asks.
    font_ch: RefCell<HashMap<String, Option<f32>>>,
    /// `@font-face` srcs this window already tried (loaded or a failure to read/parse/register):
    /// a src is attempted once, so a re-parsed stylesheet (injected `<style>`s restyle from the
    /// app sheet) never retries a corrupt src. A face's untried fallbacks are *not* marked here
    /// (see `fonts_done`), so another face sharing one can still load it.
    /// A media-gated face tries none of its srcs until its media matches, so it can register later.
    fonts_tried: HashSet<String>,
    /// Srcs successfully registered with the text system (a subset of `fonts_tried`): another
    /// face listing one reuses it — fontdb does not dedupe, so registering the same bytes again
    /// would add a duplicate face — and still counts as loaded for that face.
    fonts_loaded: HashSet<String>,
    /// Faces (by content key, see `font_face_key`) one of whose srcs loaded, so a later pass
    /// never registers a fallback beside the src that loaded, merging a second font into the
    /// family. Per-face, unlike `fonts_tried`: a fallback shared with a different face stays
    /// available to that face.
    fonts_done: HashSet<String>,
    inputs: IdMap<Input>,
    /// Shared with every text field: anything in the page listening for `copy`/`cut`/`paste`
    /// (sticky once set — a removed listener's deferral costs a millisecond, no more).
    clipboard_listening: Rc<Cell<bool>>,
    /// Native `<input type=range>` sliders, one entity per node (see `RangeEntry`).
    ranges: IdMap<RangeEntry>,
    /// `<canvas>` pixels, as JS last sent them.
    canvases: IdMap<Arc<RenderImage>>,
    /// Pictures no longer shown (a canvas's past frames), given back to the GPU at the next render.
    stale_images: Vec<Arc<RenderImage>>,
    /// `<video>` and `<audio>` elements, with a player once they have a source.
    media: IdMap<Option<Player>>,
    /// Rasterizable SVG images by markup; gpui caches their pixels by the image's hash.
    /// Rasterized SVGs by markup, with the frame that last drew each; others are freed after a frame.
    svgs: RefCell<HashMap<String, RasterizedSvg>>,
    /// gpui's SVG rasterizer (its type isn't exported, so it's held by this closure).
    rasterize: Rasterize,
    /// The markup of the layers each `<svg>` last showed, in `svgs`: what it keeps showing while
    /// its new picture is drawn off the UI thread.
    svg_shown: RefCell<IdMap<Vec<String>>>,
    /// When each `<svg>`'s picture last changed: one changing again soon after is animating.
    svg_changed: RefCell<IdMap<Instant>>,
    /// Pictures to draw off the UI thread (an svg's layers to draw, and all it will show),
    /// queued while building; `svg_drawing` are underway.
    svg_jobs: RefCell<Vec<(u64, Vec<String>, Vec<String>)>>,
    svg_drawing: RefCell<IdSet>,
    /// A big drawing's top-level parts: a hash of each one's markup and when it last changed.
    svg_parts: RefCell<IdMap<(u64, Option<Instant>)>>,
    /// Expanded overflow viewports by the inner SVG markup, logical size and scale that made them.
    svg_overflow: RefCell<IdMap<((String, (f32, f32), f32), Option<crate::svg::OverflowViewport>)>>,
    frame: Cell<u64>,
    /// resvg's font database is loaded, so SVGs with text can be drawn without blocking.
    svg_fonts_ready: bool,
    scale: Rc<Cell<f32>>,
    /// When each element's current `@keyframes` animation started, by animation name, and
    /// whether its end was already reported to JS.
    animation_clocks: RefCell<IdMap<(String, Instant, bool)>>,
    /// The transition start instants whose `transitionend` already went to JS.
    transition_reported: RefCell<IdMap<Instant>>,
    /// Fixed boxes with fixed ones inside, as of the last build (see `fixed_layers`).
    fixed_wrappers: RefCell<IdSet>,
    /// Bounds last reported to JS per measured node.
    measured: Rc<RefCell<IdMap<Bounds<Pixels>>>>,
    /// Scroll containers' offsets, which JS sets (`scrollTop`) and hears change (`scroll`), with
    /// the offset last reported.
    scrolls: Rc<RefCell<IdMap<(ScrollHandle, gpui::Point<Pixels>)>>>,
    smooth_scrolls: IdMap<scrolling::SmoothScroll>,
    /// Wheel events dispatched to JS whose scroll gpui already applied, awaiting JS's
    /// cancel answer (`wheel_answer`); empty when nothing listens for `wheel`.
    wheel_pending: Rc<RefCell<VecDeque<WheelPending>>>,
    /// Those changed since the last sync, as JS sees them (rect, padding, border): the answer
    /// carries them. JS has the others already (each change is also sent as a `resize` event).
    rects: Rc<RefCell<layout::LayoutRects>>,
    /// JS is blocked until the next layout's rects come through `sync_pipe`.
    sync_pending: Option<u64>,
    sync_pipe: Rc<RefCell<crate::ipc::IpcStream>>,
    /// Query containers' laid-out sizes, which `@container` rules read.
    container_sizes: Rc<RefCell<IdMap<(f32, f32)>>>,
    /// Transformed ancestors of fixed boxes, their containing blocks (see `fixed_containing_block`),
    /// with where each was drawn last.
    containing_blocks: Rc<RefCell<IdMap<Option<Bounds<Pixels>>>>>,
    /// Containers whose width changed at the last layout; their subtrees restyle.
    resized_containers: Rc<RefCell<Vec<u64>>>,
    /// The `<select>` whose option list is showing.
    open_select: Option<u64>,
    /// Which of the current press's events already went to JS.
    reported: Rc<Reported>,
    /// Focus JS asked for, applied at the next render where the window is at hand.
    pending_focus: Option<Option<u64>>,
    /// Selection writes JS sent before the field's entity held the tree's current text
    /// (see `selection_applies_now`), applied after `sync_inputs` at the next render.
    pending_selections: IdMap<(usize, usize, bool)>,
    /// The SVG shape under the pointer and its ancestors inside the drawing: their `:hover` paints apply.
    svg_hover: Vec<u64>,
    /// A non-input element JS focused; it shows `:focus` styles until focus moves.
    js_focused: Option<u64>,
    /// Editable paragraphs as laid out in the last frame (see `editing`).
    editables: RefCell<Vec<editing::Para>>,
    range_geometry: range_geometry::RangeGeometry,
    /// The selection JS last sent, which the editable paragraphs draw.
    edit: editing::Selection,
    /// The x consecutive vertical caret moves aim at; horizontal movement, typing and presses reset it.
    line_goal_x: Cell<Option<Pixels>>,
    /// gpui's focus while an editing host has it, so typed and composed text comes to `Root`.
    edit_focus: FocusHandle,
    /// The IME's text being composed, as a UTF-16 range in the caret's text node.
    marked: Option<Range<usize>>,
    /// Whether JS was last told the window is visible (`document.visibilityState`).
    visible: bool,
    /// Input-to-pixels benchmarking, when a driver is attached (see `bench`).
    bench: Option<BenchState>,
    /// Long lists' off-screen children, measured and left out of the build (see `cull`).
    cull: Rc<RefCell<Cull>>,
    /// Elements gpui reports hovered: they stay built until it reports them left.
    hovered: Rc<RefCell<IdSet>>,
    /// Elements mid-transition or animation in the last build: they stay built, as their size may change.
    animated: RefCell<IdSet>,
    /// What may not be culled this build: the above and focus, with their ancestors.
    keep: IdSet,
    /// The list being built and the child before the one being built in it, for that child's probe.
    in_list: Cell<Option<(u64, u64)>>,
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(bench) = &mut self.bench
            && let Some(startup) = &mut bench.startup
        {
            startup.observe(&self.tree, bench.last_commit);
        }
        // Rebuilt below as `boxed` walks the tree: whether anything listens for `wheel`
        // decides whether capture snapshots scroll offsets for cancelable wheels.
        self.reported.any_wheel.set(false);
        // Likewise for the clipboard events, rebuilt as `boxed` walks the tree: the fields
        // share this cell, so their copy/paste/cut defer to JS exactly while listeners exist.
        self.clipboard_listening.set(false);
        let env = inspection::environment(window);
        let resized = std::mem::take(&mut *self.resized_containers.borrow_mut());
        if !resized.is_empty() {
            self.changes.props.extend(resized);
            self.dirty = true;
        }
        // JS's `matchMedia("(prefers-color-scheme: dark)")`, from the first frame on.
        if self.env.map(|e| e.dark) != Some(env.dark) {
            self.bridge
                .event(HTML, "appearance", json!({ "dark": env.dark }));
        }
        if self.env.map(|e| e.scale) != Some(env.scale) {
            self.bridge.event(HTML, "viewportscale", json!({ "scale": env.scale }));
        }
        // `@media`-gated faces deferred until the window was known, and faces a resize now
        // matches, register before this frame's restyle shapes text with them.
        if self.env != Some(env) {
            self.register_fonts(cx, Some(env));
        }
        if self.dirty || self.env != Some(env) {
            self.sync_inputs(window, cx);
            self.sync_ranges(window, cx);
            self.clear_disabled_controls(window, cx);
            self.apply_pending_selections(cx);
            self.restyle_frame(env, cx);
            self.env = Some(env);
            self.dirty = false;
        }
        if let Some(target) = self.pending_focus.take() {
            self.apply_focus(target, window, cx);
        }
        self.poll_media(window);
        for image in self.stale_images.drain(..) {
            let _ = window.drop_image(image);
        }
        self.animating.set(false);
        self.advance_scrolls();
        self.scale.set(env.scale);
        self.frame.set(self.frame.get() + 1);
        self.cull.borrow_mut().frame = self.frame.get();
        let focused = self
            .states
            .iter()
            .filter(|(_, s)| s.focused)
            .map(|(&id, _)| id);
        // gpui reports focus a frame late; an input it has focused already must stay rendered,
        // or gpui finds the focus gone and blurs it.
        let native = self
            .inputs
            .iter()
            .filter(|(_, i)| i.focus.is_focused(window))
            .map(|(&id, _)| id)
            .chain(self.ranges.iter().filter(|(_, r)| r.focus.is_focused(window)).map(|(&id, _)| id));
        let keep: Vec<u64> = focused
            .chain(native)
            .chain(self.hovered.borrow().iter().copied())
            .chain(self.css_hover.iter().copied())
            .chain(std::mem::take(&mut *self.animated.borrow_mut()))
            .chain(self.js_focused)
            .chain(self.open_select)
            .chain(self.svg_hover.iter().copied())
            .chain(self.reported.down_target.get())
            .chain(self.range_geometry.ids().filter(|id| self.tree.nodes.contains_key(id)))
            .collect();
        self.keep = cull::with_ancestors(&self.tree, keep);
        // Containing blocks to measure this draw: the fixed boxes' transformed ancestors.
        {
            let wanted: IdSet = self
                .styles
                .iter()
                .filter(|(_, c)| c.fixed && c.disp != Disp::None)
                .filter_map(|(&id, _)| self.fixed_containing_block(id))
                .collect();
            let mut blocks = self.containing_blocks.borrow_mut();
            blocks.retain(|id, _| wanted.contains(id));
            for id in wanted {
                blocks.entry(id).or_insert(None);
            }
        }
        self.editables.borrow_mut().clear();
        self.range_geometry.clear_fragments();
        let page = gpui::profile::time("build", || self.build(HTML))
            .unwrap_or_else(|| div().into_any_element());
        let layers = gpui::profile::time("build", || self.fixed_layers());
        self.update_svg_images(window, cx);
        let document = self.document_events();
        let root = div()
            .relative()
            .size_full()
            .child(document.absolute().size_full())
            .child(page)
            .children(layers)
            // Prepaints after every probe above, raised boxes' included, so a sync gets this layout's rects.
            .child({
                let this = self.this.clone();
                gpui::deferred(canvas(
                    move |_, _, window, cx| {
                        // A draw to be redone has stale rects; the redraw answers.
                        if window.redraw_pending() {
                            return;
                        }
                        let _ = this.update(cx, |root, _| {
                            if root.reconcile_css_hover(window) {
                                window.redraw_before_present();
                                return;
                            }
                            root.answer_sync();
                            root.drop_garbage();
                        });
                    },
                    |_, _, _, _| {},
                ))
                .with_priority(usize::MAX)
            });
        if self.animating.get() {
            window.request_animation_frame();
        }
        root
    }
}

impl Root {
    /// Dispatch queued input one event at a time. The deferred flush runs after the document
    /// fallback for the input just dispatched, so `bridge.unsettled` is accurate even when the
    /// input's JS event is itself deferred to the end of the effect cycle.
    fn flush_deferred_input(this: &WeakEntity<Self>, window: &mut Window, cx: &mut gpui::App) {
        let busy = this.upgrade().is_some_and(|root| root.read(cx).bridge.unsettled());
        if busy || !window.has_deferred_input() {
            return;
        }
        window.dispatch_deferred_input(cx);
        let this = this.clone();
        window.defer(cx, move |window, cx| Self::flush_deferred_input(&this, window, cx));
    }

    pub fn new(
        bridge: Bridge,
        sync_pipe: crate::ipc::IpcStream,
        mut rx: UnboundedReceiver<Msg>,
        native_window: &mut Window,
        start: bench::WindowStart,
        cx: &mut Context<Self>,
    ) -> Self {
        let opened = Instant::now();
        let window = native_window.window_handle();
        let root = cx.weak_entity();
        native_window.set_input_busy(bridge.unsettled_state());
        native_window.on_before_discrete_input(move |window, cx| {
            if root.upgrade().is_some_and(|root| root.read(cx).bridge.unsettled()) {
                window.defer_discrete_input();
                return;
            }
            if window.needs_draw() || root.upgrade().is_some_and(|root| root.read(cx).dirty) {
                window.draw_settled(cx).clear();
            }
        });
        let shell = bridge.clone();
        cx.spawn(async move |this, cx| {
            let mut queued = None;
            let mut sync_request = 0_u64;
            loop {
                let msg = match queued.take().or_else(|| rx.try_recv().ok()) {
                    Some(msg) => msg,
                    None => {
                        // A settlement can be followed by a commit and then a frame or layout
                        // acknowledgement. Those paths can leave deferred input behind without
                        // another settlement to wake it. Drain only when preceding messages
                        // are applied and JS has released any synchronous layout hold.
                        if !shell.unsettled() {
                            let _ = cx.update_window(window, |_, window, cx| {
                                if window.presentation_held() || !window.has_deferred_input() {
                                    return;
                                }
                                let dirty = this.upgrade().is_some_and(|root| root.read(cx).dirty);
                                if dirty || window.needs_draw() {
                                    window.draw_settled(cx).clear();
                                }
                                window.draw_and_present_now(cx);
                                Self::flush_deferred_input(&this, window, cx);
                            });
                        }
                        match rx.next().await {
                            Some(msg) => msg,
                            None => break,
                        }
                    }
                };
                let settled = matches!(msg, Msg::Settled);
                // JS's animation callbacks run as the display's next frame begins, as a browser
                // runs them, whether or not anything is redrawn then; what they change is drawn in
                // the frame after.
                if matches!(msg, Msg::Frame) {
                    let bridge = shell.clone();
                    let _ = cx.update_window(window, |_, window, _| {
                        window.on_next_frame(move |_, _| bridge.event(HTML, "frame", json!({})));
                    });
                    continue;
                }
                if let Msg::Sync { point, stack } = msg {
                    sync_request += 1;
                    let _ = cx.update_window(window, |_, window, cx| {
                        Root::sync_layout(&this, sync_request, point, stack, window, cx);
                    });
                    continue;
                }
                if let Msg::Inspect { request } = msg {
                    let _ = cx.update_window(window, |_, window, cx| {
                        Root::inspect(&this, request, window, cx);
                    });
                    continue;
                }
                if matches!(msg, Msg::LayoutSettled) {
                    let _ = cx.update_window(window, |_, window, cx| {
                        window.hold_present(None);
                        if !shell.unsettled() {
                            window.draw_and_present_now(cx);
                        }
                    });
                    let _ = this.update(cx, |root, _| {
                        if let Some(bench) = &mut root.bench {
                            bench.layout_settlements += 1;
                        }
                    });
                    continue;
                }
                let alive = this.update(cx, |root, cx| {
                    // Between frames: `*` keeps it out of the next frame's total.
                    gpui::profile::time("apply*", || root.handle(msg, cx));
                });
                if alive.is_err() {
                    return;
                }
                let _ = cx.update_window(window, |_, window, _| window.hold_present(None));
                // JS is done with an input: all it changed (and the host's own changes for it)
                // goes to the GPU now, not at the next refresh.
                if settled {
                    // When presentation is slower than input, several JS turns may
                    // already be ready. Apply them in order before submitting a frame.
                    queued = rx.try_recv().ok();
                    if matches!(queued, Some(Msg::Commit { .. } | Msg::Settled)) {
                        continue;
                    }
                    let _ = cx.update_window(window, |_, window, cx| {
                        window.draw_and_present_now(cx);
                        // Input that arrived while JS was busy now hits the frame its settlement
                        // produced.
                        Self::flush_deferred_input(&this, window, cx);
                    });
                    continue;
                }
                // JS often reads layout right after a commit. A display refresh drawing the commit
                // first would hold that read up by a frame, so it is drawn when the read comes, or
                // at the refresh after a moment without one.
                let wait = cx.background_executor().timer(Duration::from_millis(4));
                match futures::future::select(rx.next(), wait).await {
                    futures::future::Either::Left((next, _)) => match next {
                        Some(next) => queued = Some(next),
                        None => break,
                    },
                    futures::future::Either::Right(_) => {}
                }
                if !matches!(
                    queued,
                    Some(Msg::Sync { .. } | Msg::Inspect { request: Inspection::Style { .. } })
                ) {
                    let _ = this.update(cx, |_, cx| cx.notify());
                    if queued.is_none() && !shell.unsettled() {
                        let _ = cx.update_window(window, |_, window, cx| {
                            if window.is_window_visible() {
                                window.draw_and_present_now(cx);
                            }
                            // A settled input can be followed by the commits it produced. Once
                            // those are applied and drawn, queued input can hit their layout.
                            Self::flush_deferred_input(&this, window, cx);
                        });
                    }
                }
            }
            // A closed window's channel ends here; the dispatcher in main.rs watches JS itself.
        })
        .detach();
        let bench = bench::listen(bridge.window_id()).map(|(mut commands, server)| {
            if std::env::var("GPUIJS_BENCH_ISOLATE_POINTER").as_deref() == Ok("1") {
                native_window.isolate_simulated_pointer();
            }
            let this = cx.weak_entity();
            cx.spawn(async move |_, cx| {
                while let Some(command) = commands.next().await {
                    let _ = cx.update_window(window, |_, window, cx| {
                        Root::bench_command(&this, command, window, cx)
                    });
                }
            })
            .detach();
            BenchState {
                _server: server,
                queries: HashMap::new(),
                injected: HashMap::new(),
                last_commit: None,
                commits: 0,
                layout_settlements: 0,
                startup: cx.try_global::<bench::Startup>().map(|config| {
                    benchmark::StartupWindow::new(config, start, opened, native_window)
                }),
            }
        });
        bridge.send(text_metrics(cx));
        let keys = bridge.clone();
        // Report each keystroke once, including keys handled by native fields. The renderer
        // targets the focused DOM element and bubbles the event to the document and window.
        // The observer is app-global, so each root reports only its own window's keystrokes.
        let own_window = window;
        let focus_root = cx.weak_entity();
        // Set input modality before native fields and shortcuts send their own key events.
        let _focus_keys = cx.intercept_keystrokes(move |_, window, cx| {
            if window.window_handle() == own_window {
                let _ = focus_root.update(cx, |root, cx| root.set_pointer_focus(false, cx));
            }
        });
        let _keystrokes = cx.observe_keystrokes(move |root: &mut Root, e, window, _| {
            if window.window_handle() != own_window {
                return;
            }
            let (k, m) = (&e.keystroke, &e.keystroke.modifiers);
            let key = dom_key(&k.key, k.key_char.as_deref());
            let mut init = json!({ "key": key, "metaKey": m.platform, "ctrlKey": m.control, "shiftKey": m.shift, "altKey": m.alt });
            // In editable content, where the keys that move by lines take the caret.
            if let Some((node, offset)) = root.caret_move(&key, m.platform) {
                init["caretTo"] = json!([node, offset]);
            }
            keys.event(HTML, "keydown", init);
        });
        // Every physical key release in the window, focused or not, as `document` sees
        // `keyup` in a browser — the mirror of the observer above (vendored gpui patch:
        // releases reach element listeners on the focused path only, which is empty when
        // nothing is focused, so a global observer is the only reliable report). gpui's
        // platform layers already drop auto-repeat release/press pairs (X11's client does),
        // so a held key's repeats fire keydowns only, never a keyup. Modifier keys alone
        // never reach gpui as key events (they arrive as modifiers), as with keydown.
        let keys_up = bridge.clone();
        let _key_ups = cx.observe_key_ups(move |_root: &mut Root, e, window, _| {
            if window.window_handle() != own_window {
                return;
            }
            let (k, m) = (&e.keystroke, &e.keystroke.modifiers);
            let key = dom_key(&k.key, k.key_char.as_deref());
            keys_up.event(
                HTML,
                "keyup",
                json!({ "key": key, "metaKey": m.platform, "ctrlKey": m.control, "shiftKey": m.shift, "altKey": m.alt }),
            );
        });
        Root {
            _focus_keys,
            _keystrokes,
            _key_ups,
            this: cx.weak_entity(),
            tree: Tree::default(),
            sheet: Stylesheet::parse("").expect("UA stylesheet parses"),
            app_sheet: Stylesheet::parse("").expect("UA stylesheet parses"),
            injected: Vec::new(),
            styles: IdMap::default(),
            style_cache: StyleCache::default(),
            changes: Changes::default(),
            states: IdMap::default(),
            hover_styled: IdSet::default(),
            css_hover: Vec::new(),
            hover_redraw: false,
            groups: IdMap::default(),
            group_of: IdMap::default(),
            transitioning: IdSet::default(),
            garbage: Vec::new(),
            animating: Cell::new(false),
            dirty: true,
            env: None,
            bridge,
            font_ch: RefCell::default(),
            fonts_tried: HashSet::default(),
            fonts_loaded: HashSet::default(),
            fonts_done: HashSet::default(),
            inputs: IdMap::default(),
            clipboard_listening: Rc::default(),
            ranges: IdMap::default(),
            canvases: IdMap::default(),
            stale_images: Vec::new(),
            media: IdMap::default(),
            svgs: RefCell::default(),
            rasterize: {
                let renderer = cx.svg_renderer();
                // The first SVG with text loads system fonts (~0.5 s), as overflow measurement
                // does for its own database. Both happen off the UI thread; SVGs with text wait
                // for them (see `svg`) and then redraw.
                let warm = renderer.clone();
                let loading = cx.background_executor().spawn(async move {
                    let text = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><text>a</text></svg>"#;
                    let _ = Image::from_bytes(ImageFormat::Svg, text.to_vec()).to_image_data(warm);
                });
                let measuring = cx
                    .background_executor()
                    .spawn(async move { crate::svg::warm_font_db() });
                cx.spawn(async move |this, cx| {
                    loading.await;
                    measuring.await;
                    let _ = this.update(cx, |root, cx| {
                        root.svg_fonts_ready = true;
                        cx.notify();
                    });
                })
                .detach();
                Arc::new(move |image| image.to_image_data(renderer.clone()))
            },
            svg_shown: RefCell::default(),
            svg_changed: RefCell::default(),
            svg_jobs: RefCell::default(),
            svg_drawing: RefCell::default(),
            svg_parts: RefCell::default(),
            svg_overflow: RefCell::default(),
            frame: Cell::new(0),
            svg_fonts_ready: false,
            scale: Rc::new(Cell::new(1.0)),
            measured: Rc::default(),
            scrolls: Rc::default(),
            smooth_scrolls: IdMap::default(),
            wheel_pending: Rc::default(),
            rects: Rc::default(),
            sync_pending: None,
            sync_pipe: Rc::new(RefCell::new(sync_pipe)),
            container_sizes: Rc::default(),
            containing_blocks: Rc::default(),
            resized_containers: Rc::default(),
            animation_clocks: RefCell::default(),
            transition_reported: RefCell::default(),
            fixed_wrappers: RefCell::default(),
            open_select: None,
            reported: Rc::default(),
            pending_focus: None,
            pending_selections: IdMap::default(),
            svg_hover: Vec::new(),
            js_focused: None,
            editables: RefCell::default(),
            range_geometry: range_geometry::RangeGeometry::default(),
            edit: editing::Selection::default(),
            line_goal_x: Cell::new(None),
            edit_focus: cx.focus_handle(),
            marked: None,
            visible: true,
            bench,
            cull: Rc::default(),
            hovered: Rc::default(),
            animated: RefCell::default(),
            keep: IdSet::default(),
            in_list: Cell::new(None),
        }
    }

    /// The window was shown or hidden (minimised, covered, another Space). Hidden, it gets no
    /// frames, so CSS animations wait; JS hears it to pause `requestAnimationFrame`, as browsers
    /// do for background tabs.
    pub fn visibility_changed(&mut self, window: &Window) {
        let visible = window.is_window_visible();
        if visible != self.visible {
            self.visible = visible;
            self.bridge
                .event(HTML, "visibilitychange", json!({ "hidden": !visible }));
        }
    }

    /// Tells JS's `Window` the window's new state, named for what prompted it (`focus`,
    /// `bounds`, `state-change`...); JS derives the Electron events from the change.
    pub fn window_event(&self, name: &str, window: &Window) {
        self.bridge
            .event(HTML, "window", native::window_state(name, window));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_appearances_read_as_the_dark_scheme_they_report() {
        use gpui::WindowAppearance;
        assert!(dark_appearance(WindowAppearance::Dark));
        assert!(dark_appearance(WindowAppearance::VibrantDark));
        assert!(!dark_appearance(WindowAppearance::Light));
        assert!(!dark_appearance(WindowAppearance::VibrantLight));
    }
}
