//! Layout probes, scrollbars, culling, and synchronous geometry replies.

use std::io::Write;
use std::time::{Duration, Instant};

use gpui::{
    AbsoluteLength, AnyElement, App, Bounds, DefiniteLength, DispatchPhase, Div, HitboxBehavior,
    IntoElement, LayoutId, MouseButton, MouseDownEvent,
    ParentElement, Pixels, ScrollHandle, Stateful, StyleRefinement, Styled, WeakEntity, Window, canvas, div,
    point, px, size,
};
use serde::Serialize;
use serde_json::json;

use crate::css::cascade::{Computed, PSEUDO_TEXT};
use crate::css::props::{Disp, REM, ScrollbarWidth};
use crate::cull::{Kid, List};
use crate::geometry::viewport_bounds;
use crate::tree::{HTML, IdMap, IdSet};
use crate::{cull, scrollbar};

use super::Root;
use super::images::{bg_image, mask_image};

/// A culled list's children left out of this build: each run's first child maps to the run.
/// A list's left-out children: each run's index among its children, and the run.
pub(super) type Runs = Vec<(usize, Vec<u64>)>;

#[derive(Serialize)]
struct LayoutRect {
    #[serde(flatten)]
    geometry: serde_json::Value,
    #[serde(rename = "layoutFrame")]
    frame: u64,
}

#[derive(Serialize)]
#[serde(untagged)]
enum ScrollSample {
    Plain(u64, f32, f32),
    Transformed(u64, f32, f32, [[f32; 2]; 2]),
}

struct BoxLayout {
    padding_bounds: Bounds<Pixels>,
    padding: [f32; 4],
    border: [f32; 4],
    device_content_size: Option<(f32, f32)>,
}

#[derive(Default)]
pub(super) struct LayoutRects {
    latest: IdMap<LayoutRect>,
    pending: IdSet,
    pub(super) check_box: IdSet,
}

impl LayoutRects {
    fn report(&mut self, id: u64, frame: u64, geometry: serde_json::Value) -> Option<&LayoutRect> {
        if self.latest.get(&id).is_some_and(|old| old.geometry == geometry) {
            return None;
        }
        self.pending.insert(id);
        Some(self.latest.entry(id).insert_entry(LayoutRect { geometry, frame }).into_mut())
    }

    pub(super) fn forget(&mut self, id: u64) {
        self.latest.remove(&id);
        self.pending.remove(&id);
        self.check_box.remove(&id);
    }

    pub(super) fn take_pending(&mut self) -> serde_json::Value {
        let pending = std::mem::take(&mut self.pending);
        let changed: IdMap<_> = pending.into_iter().map(|id| (id, &self.latest[&id])).collect();
        json!(changed)
    }
}

impl Root {
    /// A node skipped by the renderer cannot run its layout probe to clear its last box.
    pub(super) fn report_boxless_layout(&self, recheck: bool) {
        let mut rects = self.rects.borrow_mut();
        let mut candidates = std::mem::take(&mut rects.check_box);
        if recheck {
            candidates.extend(rects.latest.iter().filter_map(|(&id, rect)| {
                (rect.geometry.get("hasBox").is_none()).then_some(id)
            }));
        }
        let has_no_box = |id| {
            self.styles.get(&id).is_none_or(|style| {
                style.disp == Disp::None || self.target(id, style).display == Some(gpui::Display::None)
            })
        };
        let mut measured = self.measured.borrow_mut();
        for id in candidates {
            if !self.tree.nodes.get(&id).is_some_and(|node| node.props.measure) {
                continue;
            }
            let contents = self.styles.get(&id).is_some_and(|style| style.disp == Disp::Contents);
            let hidden = std::iter::successors(Some(id), |&n| self.tree.get(n).parent).any(has_no_box);
            if contents || hidden {
                measured.remove(&id);
                let frame = self.frame.get() + 1;
                if let Some(rect) = rects.report(id, frame, json!({ "hasBox": false })) {
                    self.bridge.event(id, "resize", json!({ "rect": rect }));
                }
            }
        }
    }
}

/// A scroll container's handle before its offset first went to JS.
pub(super) fn unreported() -> (ScrollHandle, gpui::Point<Pixels>) {
    (ScrollHandle::new(), point(px(f32::NAN), px(f32::NAN)))
}

/// The padding to report for a measured box. Layout gives relative and mixed lengths, but is
/// rounded to device pixels; a purely absolute length keeps its exact CSS value instead.
fn reported_padding(l: Option<DefiniteLength>, resolved: f32) -> f32 {
    match l {
        Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(p))) => f32::from(p),
        Some(DefiniteLength::Absolute(AbsoluteLength::Rems(r))) => r.0 * REM,
        Some(DefiniteLength::Calc(0.0, p)) => f32::from(p),
        _ => resolved,
    }
}

/// Padding and border widths in px (top, right, bottom, left), for `getComputedStyle`; lengths
/// other than px and rem count as 0.
pub(super) fn box_edges(s: &StyleRefinement) -> ([f32; 4], [f32; 4]) {
    let abs = |l: Option<AbsoluteLength>| match l {
        Some(AbsoluteLength::Pixels(p)) => f32::from(p),
        Some(AbsoluteLength::Rems(r)) => r.0 * crate::css::props::REM,
        None => 0.0,
    };
    let def = |l: Option<DefiniteLength>| match l {
        Some(DefiniteLength::Absolute(a)) => abs(Some(a)),
        _ => 0.0,
    };
    let (p, b) = (&s.padding, &s.border_widths);
    (
        [def(p.top), def(p.right), def(p.bottom), def(p.left)],
        [abs(b.top), abs(b.right), abs(b.bottom), abs(b.left)],
    )
}

impl Root {
    pub(super) fn can_reuse_layout(&self, window: &Window) -> bool {
        self.frame.get() != 0
            && !self.dirty
            && !self.animating.get()
            && self.resized_containers.borrow().is_empty()
            && !window.needs_draw()
    }

    pub(super) fn sync_layout(
        this: &WeakEntity<Self>,
        request: u64,
        hit_at: Option<[f32; 2]>,
        stack: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let started = gpui::profile::enabled().then(Instant::now);
        let Ok((before, reuse)) = this.update(cx, |root, cx| {
            // Point queries read the rendered hitboxes after drawing has finished. A rect-only
            // request can still be answered by the final layout probe during the draw.
            let reuse = root.can_reuse_layout(window);
            root.sync_pending = (!reuse && hit_at.is_none()).then_some(request);
            if reuse {
                if hit_at.is_none() {
                    root.write_sync(None, None, false);
                }
            } else {
                cx.notify();
            }
            (root.frame.get(), reuse)
        }) else {
            return;
        };
        if !reuse {
            window.draw_settled(cx).clear();
            if hit_at.is_none() {
                // A measurement may be followed by writes that position an overlay. JS releases
                // the hold at the end of its turn. The deadline also supports older runtimes.
                window.hold_present(Some(Instant::now() + Duration::from_millis(100)));
            }
            let _ = this.update(cx, |root, cx| {
                if root.sync_pending == Some(request) {
                    // Hidden windows may not reach the final probe. The timer belongs to
                    // this request only, even if another read arrived after a redraw.
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(250)).await;
                        let _ = this.update(cx, |root, _| {
                            if root.sync_pending == Some(request) {
                                root.answer_sync();
                            }
                        });
                    })
                    .detach();
                }
            });
        }
        if let Some([x, y]) = hit_at {
            let position = point(px(x), px(y));
            let size = window.viewport_size();
            let inside = x >= 0.0 && y >= 0.0 && position.x < size.width && position.y < size.height;
            // Generated CSS boxes carry the owning element's ID in the low bits.
            let owner = |id: u64| id & (PSEUDO_TEXT - 1);
            let _ = this.update(cx, |root, _| {
                if stack {
                    let mut hits = Vec::new();
                    if inside {
                        let mut seen = IdSet::default();
                        hits.extend(
                            window.hitbox_tags_at(position).map(owner).chain(std::iter::once(HTML))
                                .filter(|id| seen.insert(*id)),
                        );
                    }
                    root.write_sync(hits.first().copied(), Some(&hits), false);
                } else {
                    let hit = inside.then(|| window.hitbox_tag_at(position).map(owner).unwrap_or(HTML));
                    root.write_sync(hit, None, false);
                }
            });
        }
        if let Some(started) = started {
            let draws = this.update(cx, |root, _| root.frame.get() - before).unwrap_or(0);
            eprintln!(
                "[gpuijs profile] host layout sync {:.2} ms ({draws} draws)",
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
    }

    /// Unblocks JS with each rectangle changed since its last synchronous read.
    pub(super) fn answer_sync(&mut self) {
        if self.sync_pending.take().is_none() {
            return;
        }
        self.write_sync(None, None, true);
    }

    fn write_sync(&self, hit: Option<u64>, hits: Option<&[u64]>, deferred_present: bool) {
        let mut reply = json!({ "hit": hit });
        reply["rects"] = self.rects.borrow_mut().take_pending();
        if let Some(hits) = hits {
            reply["hits"] = json!(hits);
        }
        if deferred_present {
            reply["deferredPresent"] = json!(true);
        }
        if let Err(e) = writeln!(self.sync_pipe.borrow_mut(), "{reply}") {
            eprintln!("[gpuijs] failed to answer a layout sync: {e}");
        }
    }

    /// The scrolls that translate this box. Fixed layers follow their containing
    /// block's origin, so scrolls inside that block do not move the layer.
    fn layout_scrolls(&self, id: u64) -> Vec<(u64, ScrollHandle)> {
        let mut scrolls = Vec::new();
        let handles = self.scrolls.borrow();
        let mut node = id;
        let mut include_scroll = false;
        loop {
            let el = self.tree.get(node);
            if include_scroll && let Some((handle, _)) = handles.get(&node) {
                scrolls.push((node, handle.clone()));
            }
            if let Some(style) = self.styles.get(&node) {
                // Sticky offsets depend on the native layout after scrolling.
                if style.sticky {
                    break;
                }
                if style.fixed {
                    if el.props.modal {
                        break;
                    }
                    let Some(anchor) = self.fixed_containing_block(node) else { break };
                    node = anchor;
                    include_scroll = false;
                    continue;
                }
            }
            let Some(parent) = el.parent else { break };
            node = parent;
            include_scroll = true;
        }
        scrolls
    }

    /// A scroll container's host-painted overlay scrollbar (see `scrollbar`), added as the
    /// box's last child so it paints over the content. The canvas is prepainted shifted by the
    /// container's scroll offset like any child, so the offset is subtracted back out: the
    /// thumb belongs to the container's frame and stays at its edge while content moves under
    /// it. Sizes and ranges come from the `ScrollHandle` gpui updates in the container's own
    /// prepaint, which runs before its children's. Thumb hitboxes accept a drag and let wheel
    /// events pass through to the scroll container.
    ///
    /// The canvas is laid out 0x0 at the padding-box corner, not full-size: gpui measures a
    /// scroll container's content from its direct children's layout bounds and adds the
    /// padding on top, so a full-size overlay canvas made a panel whose content exactly fits
    /// scrollable by the padding (capturing wheel events that should scroll the page). A 0x0
    /// box at the corner contributes only that corner point (clamped to the content-box
    /// origin by the vendored div), and the frame comes from the `ScrollHandle` bounds minus
    /// the border instead. Painting is unaffected: the canvas's overflow is visible, so its
    /// own bounds don't mask the quads (the container's padding-box mask still does).
    pub(super) fn scrollbar(&self, mut el: Stateful<Div>, id: u64, c: &Computed) -> Stateful<Div> {
        if c.scrollbar_width == ScrollbarWidth::None
            || el.style().visibility == Some(gpui::Visibility::Hidden)
        {
            return el;
        }
        let (overflow_x, overflow_y) = (el.style().overflow.x, el.style().overflow.y);
        let scroll = (
            overflow_x == Some(gpui::Overflow::Scroll),
            overflow_y == Some(gpui::Overflow::Scroll),
        );
        if !scroll.0 && !scroll.1 {
            return el;
        }
        let handle = self
            .scrolls
            .borrow_mut()
            .entry(id)
            .or_insert_with(unreported)
            .0
            .clone();
        let (thumb_color, track_color) = match c.scrollbar_color {
            Some((thumb, track)) => (thumb, Some(track)),
            // `auto`: the element's used color scheme decides, as a browser's thumb does.
            None => (scrollbar::default_thumb(c.dark), None),
        };
        let thickness = scrollbar::thickness(c.scrollbar_width);
        // `::-webkit-scrollbar*` overrides per property: the vertical bar's width and the
        // horizontal bar's height, the thumb's color and radius, the track's color.
        let ws = c.webkit_scrollbar.as_deref();
        let style = scrollbar::BarStyle {
            vertical: ws.and_then(|s| s.width).unwrap_or(thickness),
            horizontal: ws.and_then(|s| s.height).unwrap_or(thickness),
            thumb: ws.and_then(|s| s.thumb).unwrap_or(thumb_color),
            thumb_radius: ws.and_then(|s| s.thumb_radius),
            track: ws.and_then(|s| s.track).or(track_color),
        };
        let drag_handle = handle.clone();
        let root = self.this.clone();
        let interactive = !c.no_pointer;
        let tag = id | scrollbar::THUMB_HIT;
        let paint = canvas(
            move |bounds, layout, window, _| {
                let offset = handle.offset();
                let origin = (
                    f32::from(bounds.origin.x - offset.x),
                    f32::from(bounds.origin.y - offset.y),
                );
                // The canvas is 0x0 (see above), so the frame is the container's padding box:
                // its border-box size from the handle (updated in the container's prepaint,
                // before this child's) less the resolved border widths. That padding box is
                // also the scrollport `max_offset` is measured against (vendored gpui adds
                // the borders back to the scroll limit), so `bars` takes the frame itself
                // as the visible size; for a borderless panel it is the border box either way.
                let view = handle.bounds().size;
                let view = (f32::from(view.width), f32::from(view.height));
                let frame = match window.layout_parent_edges(layout) {
                    Some((_, border)) => scrollbar::frame_size(view, border),
                    None => view,
                };
                let max = handle.max_offset();
                let bars = scrollbar::bars(
                    origin,
                    frame,
                    (f32::from(max.width), f32::from(max.height)),
                    (-f32::from(offset.x), -f32::from(offset.y)),
                    scroll,
                    &style,
                );
                let thumbs = bars.iter().filter_map(|bar| {
                    let thumb = bar.thumb.filter(|_| interactive)?;
                    let hit = window.insert_tagged_hitbox(
                        bar.bounds, HitboxBehavior::BlockMouseExceptScroll, Some(tag),
                    );
                    Some((thumb, hit))
                }).collect::<Vec<_>>();
                (bars, thumbs)
            },
            move |_, (bars, thumbs), window, _| {
                scrollbar::paint(&bars, window);
                for (thumb, hit) in thumbs {
                    let handle = drag_handle.clone();
                    let root = root.clone();
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && e.button == MouseButton::Left
                            && hit.is_hovered(window) && window.hover_target() == Some(tag)
                        {
                            let drag = thumb.start(handle.clone(), e.position, window);
                            let _ = root.update(cx, |root, _| {
                                root.smooth_scrolls.remove(&id);
                                root.reported.scrollbar_drag.replace(Some(drag));
                            });
                            cx.stop_propagation();
                        }
                    });
                }
            },
        );
        el.child(paint.absolute().top_0().left_0().size_0())
    }

    /// For a long list laid out as a vertical stack: adds the probe that measures it and returns
    /// which of its children to leave out of this build (see `cull`).
    fn list_runs(&self, el: &mut Stateful<Div>, id: u64, disp: Disp, kids: &[u64]) -> Option<Runs> {
        use gpui::{FlexDirection, FlexWrap, JustifyContent};
        let s = &self.styles.get(&id)?.base;
        let vertical = match disp {
            // Free space shared out between items would change if a run became one item.
            Disp::Flex | Disp::InlineFlex => {
                s.flex_direction == Some(FlexDirection::Column)
                    && matches!(s.flex_wrap, None | Some(FlexWrap::NoWrap))
                    && matches!(
                        s.justify_content,
                        None | Some(JustifyContent::Start | JustifyContent::FlexStart)
                    )
            }
            Disp::Grid | Disp::InlineGrid => false,
            _ => self.tree.get(id).tag != "button",
        };
        if !vertical || kids.len() < cull::MIN_KIDS {
            return None;
        }
        // Unmeasured children may stand in with an estimate if they are boxes in flow.
        let estimable = |k: u64| {
            let blockified = matches!(
                disp,
                Disp::Flex | Disp::InlineFlex | Disp::Grid | Disp::InlineGrid
            );
            self.flows(k) && (blockified || !self.is_inline(k)) && self.cullable(k)
        };
        let view = self.env.map_or(0.0, |e| e.height);
        let found =
            self.cull
                .borrow_mut()
                .runs(id, kids, &|k| self.keep.contains(&k), &estimable, view);
        let cull = self.cull.clone();
        let guessed = found.guessed;
        let probe = canvas(
            move |bounds, _, window, _| {
                let mask = window.content_mask().bounds;
                let origin = f32::from(bounds.origin.y);
                let mut c = cull.borrow_mut();
                let list = List {
                    frame: c.frame,
                    origin,
                    visible: (
                        f32::from(mask.top()) - origin,
                        f32::from(mask.bottom()) - origin,
                    ),
                    width: f32::from(bounds.size.width),
                };
                c.lists.insert(id, list);
                // Rows left out at a guessed height: lay out again with the built ones' measured.
                if guessed {
                    window.redraw_before_present();
                }
            },
            |_, _, _, _| {},
        );
        el.extend([probe
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .into_any_element()]);
        Some(found.runs)
    }

    /// In a culled list, the spacer for the run of left-out children starting at `i`, and the
    /// index to go on from after it (`next`: the first run not passed yet). Otherwise notes the
    /// child's place in the list for its probe (see `kid_probe`).
    pub(super) fn culled(
        &self,
        list: Option<(u64, &Runs)>,
        next: &mut usize,
        i: usize,
        kids: &[u64],
    ) -> Option<(AnyElement, usize)> {
        let (list, runs) = list?;
        while runs.get(*next).is_some_and(|(start, _)| *start < i) {
            *next += 1;
        }
        if let Some((start, run)) = runs.get(*next)
            && *start == i
        {
            *next += 1;
            return Some((self.spacer(list, run.clone()), i + run.len()));
        }
        let prev = i.checked_sub(1).map_or(0, |p| kids[p]);
        self.in_list.set(Some((list, prev)));
        None
    }

    /// Measures a list's child at each layout, so it can be left out while off screen. Children
    /// whose size can change without a commit aren't measured: an image without a set size (it
    /// loads), and anything JS observes (its reported rect must stay current).
    pub(super) fn kid_probe(
        &self,
        el: Stateful<Div>,
        id: u64,
        c: &Computed,
        list: u64,
        prev: u64,
    ) -> Stateful<Div> {
        // Moved off its place in flow, it isn't where a spacer for it would be.
        let i = &c.base.inset;
        let offset = c.base.position == Some(gpui::Position::Relative)
            && [i.top, i.right, i.bottom, i.left]
                .iter()
                .any(Option::is_some);
        let transformed =
            c.base.translate.is_some() || c.base.rotate.is_some() || c.base.scale.is_some();
        if offset || transformed || !self.cullable(id) {
            self.cull.borrow_mut().forget_kid(list, id);
            return el;
        }
        let (_, border) = box_edges(&c.base);
        let cull = self.cull.clone();
        let probe = canvas(
            move |bounds, _, _, _| {
                let mut c = cull.borrow_mut();
                let Some(l) = c.lists.get(&list).filter(|l| l.frame == c.frame).copied() else {
                    return;
                };
                let kid = Kid {
                    top: f32::from(bounds.origin.y) - border[0] - l.origin,
                    height: f32::from(bounds.size.height) + border[0] + border[2],
                    list_width: l.width,
                    prev,
                    estimated: false,
                };
                c.record_kid(list, id, kid);
            },
            |_, _, _, _| {},
        );
        el.child(probe.absolute().top_0().left_0().size_full())
    }

    /// A box in its parent's flow, which a list's spacer can stand in for.
    pub(super) fn flows(&self, id: u64) -> bool {
        self.styles.get(&id).is_some_and(|c| {
            c.disp != Disp::None && !c.fixed && c.base.position != Some(gpui::Position::Absolute)
        })
    }

    pub(super) fn cullable(&self, id: u64) -> bool {
        let node = self.tree.get(id);
        if node.is_text() {
            return true;
        }
        if node.props.measure {
            return false;
        }
        let sized = |c: &Computed| c.base.size.width.is_some() && c.base.size.height.is_some();
        if node.tag == "img" && !self.styles.get(&id).is_some_and(|c| sized(c)) {
            return false;
        }
        node.children.iter().all(|&ch| self.cullable(ch))
    }

    /// Stands in for a run of culled children: their extent, with the outer margins of the first
    /// and last. If content above moved it, they move along; if it shows, the frame is redrawn
    /// with them built.
    fn spacer(&self, list: u64, run: Vec<u64>) -> AnyElement {
        let (_, height) = self.cull.borrow().extent(&run);
        let margin = |id: &u64| self.styles.get(id).map(|c| c.base.margin.clone());
        let (first, last) = (margin(&run[0]), margin(run.last().unwrap()));
        let mut el = div().flex_shrink_0().h(px(height));
        el.style().margin.top = first.and_then(|m| m.top);
        el.style().margin.bottom = last.and_then(|m| m.bottom);
        let cull = self.cull.clone();
        let probe = canvas(
            move |bounds, _, window, _| {
                let mut c = cull.borrow_mut();
                if let Some(l) = c.lists.get(&list).filter(|l| l.frame == c.frame).copied() {
                    c.moved(list, &run, f32::from(bounds.origin.y) - l.origin);
                }
                if bounds.intersects(&window.content_mask().bounds) {
                    window.redraw_before_present();
                }
            },
            |_, _, _, _| {},
        );
        el.child(probe.absolute().top_0().left_0().size_full())
            .into_any_element()
    }

    pub(super) fn children(&self, mut el: Stateful<Div>, id: u64, disp: Disp) -> Stateful<Div> {
        let node = self.tree.get(id);
        let mut kids = self.kids(id);
        let flex_or_grid = matches!(
            disp,
            Disp::Flex | Disp::InlineFlex | Disp::Grid | Disp::InlineGrid
        );
        let order = |k: &u64| self.styles.get(k).map_or(0, |s| s.order);
        if flex_or_grid && kids.iter().any(|k| order(k) != 0) {
            // Stable: items with the same `order` keep tree order.
            kids.sort_by_key(order);
        }
        if let Some((marker, false)) = self.marker(id) {
            // An outside marker ends where the item's box begins.
            let mut m = div().absolute().top_0().whitespace_nowrap();
            if let Some(t) = self.styles.get(&id).and_then(|c| c.marker.as_ref()).and_then(|m| m.text.clone()) {
                *m.text_style() = Some(t);
            }
            let mut m = m.child(marker);
            m.style().inset.right = Some(gpui::relative(1.).into());
            el = el.child(m);
        }
        // Border sides of different colors, mitred at the corners as CSS draws them.
        if let Some(c) = self.styles.get(&id)
            && let Some(colors) = c.border_sides
        {
            let w = |l: Option<AbsoluteLength>| l.map_or(0.0, |l| f32::from(l.to_pixels(px(REM))));
            let b = &c.base.border_widths;
            let [t, r, bm, l] = [w(b.top), w(b.right), w(b.bottom), w(b.left)];
            let mut layer = canvas(
                |_, _, _, _| {},
                move |bounds, _, window, _| {
                    let o = bounds.origin;
                    let (wd, ht) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let at = |x: f32, y: f32| o + point(px(x), px(y));
                    let sides = [
                        [at(0., 0.), at(wd, 0.), at(wd - r, t), at(l, t)],
                        [at(wd, 0.), at(wd, ht), at(wd - r, ht - bm), at(wd - r, t)],
                        [at(wd, ht), at(0., ht), at(l, ht - bm), at(wd - r, ht - bm)],
                        [at(0., ht), at(0., 0.), at(l, t), at(l, ht - bm)],
                    ];
                    for (quad, color) in sides.into_iter().zip(colors) {
                        if color.is_transparent() {
                            continue;
                        }
                        let mut path = gpui::PathBuilder::fill();
                        path.move_to(quad[0]);
                        for p in &quad[1..] {
                            path.line_to(*p);
                        }
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color);
                        }
                    }
                },
            )
            .absolute();
            // Over the border box, from inside the border the box's children start at.
            let s = layer.style();
            s.inset.top = Some(px(-t).into());
            s.inset.right = Some(px(-r).into());
            s.inset.bottom = Some(px(-bm).into());
            s.inset.left = Some(px(-l).into());
            el = el.child(layer);
        }
        // Gradient layers the element's own background can't draw, under any image.
        if let Some(c) = self.styles.get(&id)
            && !c.bg_layers.is_empty()
        {
            let (layers, radii) = (c.bg_layers.clone(), c.base.corner_radii.clone());
            let (padding, border) = box_edges(&c.base);
            let (origin_box, clip_box) = (c.bg_origin, c.bg_clip);
            let layer = canvas(
                |_, _, _, _| {},
                move |bounds, _, window, _| {
                    let rem = window.rem_size();
                    let r = |l: Option<AbsoluteLength>| l.map_or(px(0.0), |l| l.to_pixels(rem));
                    let radii = gpui::Corners {
                        top_left: r(radii.top_left),
                        top_right: r(radii.top_right),
                        bottom_right: r(radii.bottom_right),
                        bottom_left: r(radii.bottom_left),
                    };
                    let inset = |b: Bounds<Pixels>, edges: [f32; 4]| {
                        let (top, right, bottom, left) = (edges[0], edges[1], edges[2], edges[3]);
                        Bounds::new(
                            b.origin + point(px(left), px(top)),
                            size(
                                (b.size.width - px(left + right)).max(px(0.0)),
                                (b.size.height - px(top + bottom)).max(px(0.0)),
                            ),
                        )
                    };
                    let edges = |b: crate::css::props::BgBox| match b {
                        crate::css::props::BgBox::BorderBox => [0.0; 4],
                        crate::css::props::BgBox::PaddingBox => border,
                        crate::css::props::BgBox::ContentBox => std::array::from_fn(|i| border[i] + padding[i]),
                    };
                    crate::background::paint(&layers, inset(bounds, edges(origin_box)), inset(bounds, edges(clip_box)), radii, window);
                },
            );
            el = el.child(layer.absolute().top_0().left_0().size_full());
        }
        if let Some(layer) = self
            .styles
            .get(&id)
            .and_then(|c| mask_image(c).or_else(|| bg_image(c)))
        {
            el = el.child(layer);
        }
        let runs = self.list_runs(&mut el, id, disp, &kids);
        let list = runs.as_ref().map(|runs| (id, runs));
        if flex_or_grid {
            // Flex and grid items are blockified; each run of text is one anonymous item.
            return el.children(self.items(&kids, false, list));
        }
        // Block flow: consecutive inline-level children share a line box.
        let mut out = Vec::new();
        let mut line = Vec::new();
        // Out-of-flow boxes stay direct children, so this element (not a line box) is their
        // containing block; painted last, as positioned boxes are, in z-index order.
        let mut out_of_flow = Vec::new();
        let (mut i, mut next_run) = (0, 0);
        while i < kids.len() {
            let c = kids[i];
            i += 1;
            let absolute = self
                .styles
                .get(&c)
                .is_some_and(|s| s.base.position == Some(gpui::Position::Absolute));
            if absolute {
                let z = self.styles.get(&c).and_then(|s| s.z_index).unwrap_or(0);
                out_of_flow.extend(self.build(c).map(|el| (z, el)));
            } else if self.is_inline(c) {
                line.push(c);
            } else {
                out.extend(self.line(&std::mem::take(&mut line)));
                // A positioned box paints over the out-of-flow boxes before it that aren't
                // z-indexed above it (tree order, as in CSS: a `relative` label over an
                // `absolute` divider line).
                if let Some(s) = self.styles.get(&c)
                    && s.base.position == Some(gpui::Position::Relative)
                {
                    let z = s.z_index.unwrap_or(0);
                    out_of_flow.sort_by_key(|(z, _)| *z);
                    let below = out_of_flow.partition_point(|(oz, _)| *oz <= z);
                    out.extend(out_of_flow.drain(..below).map(|(_, el)| el));
                }
                if let Some((spacer, end)) = self.culled(list, &mut next_run, i - 1, &kids) {
                    out.push(spacer);
                    i = end;
                    continue;
                }
                let fit = self.styles.get(&c).is_some_and(|s| s.fit_block);
                out.extend(self.build(c).map(|el| match fit {
                    // A row lets the box shrink to its content; block layout would stretch it.
                    true => div().flex().child(el).into_any_element(),
                    false => el,
                }));
                self.in_list.set(None);
            }
        }
        out.extend(self.line(&line));
        out_of_flow.sort_by_key(|(z, _)| *z);
        let out_of_flow = out_of_flow.into_iter().map(|(_, el)| el);
        if node.tag == "button" {
            // Browsers center a button's content vertically (a radio's dot in its `size-4` box).
            return el
                .flex()
                .flex_col()
                .justify_center()
                .child(div().children(out))
                .children(out_of_flow);
        }
        el.children(out).children(out_of_flow)
    }

    pub(super) fn layout_probes(
        &self, mut el: Stateful<Div>, id: u64, c: &Computed, own_scroll: Option<ScrollHandle>,
    ) -> Stateful<Div> {
        if c.container {
            let (sizes, resized) = (
                self.container_sizes.clone(),
                self.resized_containers.clone(),
            );
            // `@container` rules read the laid-out size, so a new width restyles the subtree and
            // the frame is drawn again before it shows, as a browser does it within the same one.
            let probe = canvas(
                move |bounds, _, window, _| {
                    let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let old = sizes.borrow_mut().insert(id, size);
                    if old.is_none_or(|(width, _)| (width - size.0).abs() >= 0.5) {
                        resized.borrow_mut().push(id);
                        window.redraw_before_present();
                    }
                },
                |_, _, _, _| {},
            );
            el = el.child(probe.absolute().top_0().left_0().size_full());
        }
        if self.containing_blocks.borrow().contains_key(&id) {
            let blocks = self.containing_blocks.clone();
            // Where it is drawn, translation included, for the fixed boxes it contains; a change is
            // drawn again before it shows, as `@container` sizes are.
            let probe = canvas(
                move |bounds, _, window, _| {
                    let old = blocks.borrow_mut().insert(id, Some(bounds));
                    if old != Some(Some(bounds)) {
                        window.redraw_before_present();
                    }
                },
                |_, _, _, _| {},
            );
            el = el.child(probe.absolute().top_0().left_0().size_full());
        }
        let shown = el.style();
        let scrollable = own_scroll.is_some();
        let report = self.tree.get(id).props.measure;
        if let Some(report_layout) = self.box_layout_reporter(id, c, shown, own_scroll.clone()) {
            let fallback_edges = box_edges(shown);
            // A full-size probe would contribute the padding box to the scroller's content.
            // Read the scroller's own bounds, and let the probe take up no space.
            let probe = canvas(
                move |bounds, layout, window, _| {
                    let (padding, border) = window.layout_parent_edges(layout).unwrap_or(fallback_edges);
                    let padding_bounds = match &own_scroll {
                        Some(handle) => {
                            let view = handle.bounds().size;
                            let (width, height) = scrollbar::frame_size(
                                (f32::from(view.width), f32::from(view.height)),
                                border,
                            );
                            Bounds {
                                origin: bounds.origin - handle.offset(),
                                size: gpui::size(px(width), px(height)),
                            }
                        }
                        None => bounds,
                    };
                    report_layout(BoxLayout {
                        padding_bounds,
                        padding,
                        border,
                        device_content_size: report.then(|| window.layout_parent_device_content_size(layout)).flatten(),
                    }, window);
                },
                |_, _, _, _| {},
            ).absolute().top_0().left_0();
            el = el.child(if scrollable { probe.size_0() } else { probe.size_full() });
        }
        el
    }

    pub(super) fn image_layout_probe(
        &self, id: u64, c: &Computed, shown: &StyleRefinement,
    ) -> Option<impl Fn(Bounds<Pixels>, LayoutId, &Window) + 'static + use<>> {
        let report = self.box_layout_reporter(id, c, shown, None)?;
        let fallback_edges = box_edges(shown);
        let measure = self.tree.get(id).props.measure;
        Some(move |bounds: Bounds<Pixels>, layout, window: &Window| {
            let (padding, border) = window.layout_edges(layout).unwrap_or(fallback_edges);
            let [top, right, bottom, left] = border.map(px);
            // An image is a leaf: its own prepaint bounds are the border box.
            let padding_bounds = Bounds {
                origin: bounds.origin + point(left, top),
                size: gpui::size(
                    (bounds.size.width - left - right).max(px(0.0)),
                    (bounds.size.height - top - bottom).max(px(0.0)),
                ),
            };
            report(BoxLayout {
                padding_bounds,
                padding,
                border,
                device_content_size: measure.then(|| window.layout_device_content_size(layout)),
            }, window);
        })
    }

    fn box_layout_reporter(
        &self, id: u64, c: &Computed, shown: &StyleRefinement, own_scroll: Option<ScrollHandle>,
    ) -> Option<impl Fn(BoxLayout, &Window) + 'static + use<>> {
        let range_box = self.range_geometry.box_slot(id);
        let report = self.tree.get(id).props.measure;
        if !report && range_box.is_none() {
            return None;
        }
        let frame = self.frame.get();
        let scrolls = self.layout_scrolls(id);
        let (bridge, measured, rects, scale) = (
            self.bridge.clone(),
            self.measured.clone(),
            self.rects.clone(),
            self.scale.clone(),
        );
        let (_, border) = box_edges(shown);
        let specified_padding = [
            shown.padding.top,
            shown.padding.right,
            shown.padding.bottom,
            shown.padding.left,
        ];
        // IntersectionObserver clips targets by ancestors whose overflow isn't visible.
        let clips = |value: Option<gpui::Overflow>| value.is_some_and(|v| v != gpui::Overflow::Visible);
        let overflow = [clips(shown.overflow.x), clips(shown.overflow.y)];
        let user_scroll_y = shown.overflow.y == Some(gpui::Overflow::Scroll);
        let scroll_behavior = if c.smooth_scroll { "smooth" } else { "auto" };
        Some(move |layout: BoxLayout, window: &Window| {
            let BoxLayout {
                padding_bounds, padding: layout_padding, border: layout_border, device_content_size,
            } = layout;
            let [top, right, bottom, left] = layout_border.map(px);
            let border_box = Bounds {
                origin: padding_bounds.origin - point(left, top),
                size: gpui::size(
                    padding_bounds.size.width + left + right,
                    padding_bounds.size.height + top + bottom,
                ),
            };
            let transform = window.prepaint_transform();
            if let Some(slot) = &range_box {
                slot.set(Some(viewport_bounds(border_box, transform)));
            }
            if !report {
                return;
            }
            measured.borrow_mut().insert(id, padding_bounds);
            let padding: [f32; 4] = std::array::from_fn(|i| reported_padding(specified_padding[i], layout_padding[i]));
            let mut rect = json!({
                "x": f32::from(border_box.origin.x), "y": f32::from(border_box.origin.y),
                "width": f32::from(border_box.size.width), "height": f32::from(border_box.size.height),
                "padding": padding, "border": border, "layoutPadding": layout_padding,
                "layoutBorder": layout_border, "scale": scale.get(), "overflow": overflow,
            });
            if let Some(transform) = transform {
                let [[a, b], [c, d]] = transform.rotation_scale;
                let [tx, ty] = transform.translation;
                rect["viewportTransform"] = json!([a, b, c, d, tx, ty]);
            }
            if let Some(handle) = &own_scroll {
                let max = handle.max_offset();
                rect["scrollMax"] = json!([f32::from(max.width), f32::from(max.height)]);
                rect["scrollBehavior"] = json!(scroll_behavior);
                rect["userScrollY"] = json!(user_scroll_y);
            }
            if let Some((width, height)) = device_content_size {
                rect["deviceContentWidth"] = json!(width);
                rect["deviceContentHeight"] = json!(height);
            }
            // A synchronous reply can arrive before the scroll report from this draw.
            rect["scrollAncestors"] = json!(scrolls.iter().map(|(id, handle)| {
                let offset = handle.offset();
                let (x, y) = (-f32::from(offset.x), -f32::from(offset.y));
                match handle.viewport_axes() {
                    Some(axes) => ScrollSample::Transformed(*id, x, y, axes),
                    None => ScrollSample::Plain(*id, x, y),
                }
            }).collect::<Vec<_>>());
            let mut rects = rects.borrow_mut();
            if let Some(rect) = rects.report(id, frame, rect) {
                bridge.event(id, "resize", json!({ "rect": rect }));
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_layouts_only_queue_rectangles_that_changed() {
        let mut rects = LayoutRects::default();
        assert!(rects.report(2, 1, json!({ "x": 10 })).is_some());
        assert!(rects.pending.remove(&2));
        assert!(rects.report(2, 2, json!({ "x": 10 })).is_none());
        assert!(rects.pending.is_empty());
        let rect = rects.report(2, 3, json!({ "x": 20 })).unwrap();
        assert_eq!(json!(rect), json!({ "x": 20, "layoutFrame": 3 }));
        rects.forget(2);
        assert!(rects.latest.is_empty() && rects.pending.is_empty());
    }

    #[test]
    fn reported_padding_keeps_exact_absolute_lengths_and_uses_layout_for_relative_ones() {
        let abs = |p| Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(p))));
        assert_eq!(reported_padding(abs(0.25), 0.0), 0.25);
        assert_eq!(reported_padding(Some(DefiniteLength::Calc(0.0, px(0.5))), 1.0), 0.5);
        assert_eq!(reported_padding(Some(DefiniteLength::Fraction(0.1)), 12.0), 12.0);
        assert_eq!(reported_padding(None, 3.0), 3.0);
    }
}
