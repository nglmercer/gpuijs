use std::time::Instant;

use serde_json::json;

use crate::css::cascade::StyleCache;
use crate::css::{Stylesheet, warn_once};
use crate::protocol::{Msg, Op};
use crate::tree::IdSet;

use super::Root;
use super::controls::selection_applies_now;
use super::events::wheel_answer;
use super::scrolling::set_scroll;
use super::style::appended;

impl Root {
    pub(super) fn handle(&mut self, msg: Msg, cx: &mut gpui::App) {
        match msg {
            Msg::Css { text } => match Stylesheet::parse(&text) {
                Ok(sheet) => {
                    self.app_sheet = sheet;
                    self.restyle_sheets();
                    self.register_fonts(cx, self.env);
                }
                Err(e) => eprintln!("[gpuijs] stylesheet rejected: {e:#}"),
            },
            Msg::Styles { sheets } => {
                // Libraries like Emotion append rules as new styles render: when only the end grew,
                // only what was added is parsed, after the rest as in source order.
                let added = appended(&self.injected, &sheets);
                self.injected = sheets;
                match added.map(|text| self.sheet.with_injected(&text)) {
                    Some(Ok(sheet)) => {
                        self.sheet = sheet;
                        self.style_cache = StyleCache::default();
                        self.changes.all = true;
                    }
                    _ => self.restyle_sheets(),
                }
                self.register_fonts(cx, self.env);
            }
            Msg::Sync { .. } | Msg::Inspect { .. } | Msg::LayoutSettled => unreachable!("handled before it reaches the root"),
            Msg::Supports { .. } => unreachable!("handled on the input thread"),
            Msg::Settled => {
                // An acknowledgement alone didn't change the tree.
                self.bridge.settled();
                return;
            }
            // Before the `Settled` behind it in the pipe, so the undo lands before that
            // settled draw presents the scrolled frame. No dirty flag: the settled draw is
            // the one that shows it (or its absence).
            Msg::Wheel { seq, prevented } => {
                if wheel_answer(&mut self.wheel_pending.borrow_mut(), seq, prevented) {
                    self.dirty = true;
                }
                return;
            }
            Msg::Clipboard { id, seq, prevented, text } => {
                // The deferred clipboard default (see `TextInput::clipboard_answer`): it reads
                // the field's current state, so it needs no sync with the tree's writes.
                if let Some(input) = self.inputs.get(&id) {
                    let entity = input.entity.clone();
                    entity.update(cx, |input, cx| input.clipboard_answer(seq, prevented, text, cx));
                }
                return;
            }
            Msg::Frame => unreachable!("handled before it reaches the root"),
            // The window opened with these; a second `new Window` throws in JS.
            Msg::Window { .. } => {}
            Msg::Native(_) => unreachable!("handled before it reaches the root"),
            // New pixels change no style or layout.
            Msg::Pixels { id, image } => {
                match self.tree.nodes.contains_key(&id) {
                    true => self.stale_images.extend(self.canvases.insert(id, image)),
                    false => self.stale_images.push(image),
                }
                return;
            }
            Msg::Selection(selection) => {
                if selection.caret.map(|c| c.0) != self.edit.caret.map(|c| c.0) {
                    self.marked = None;
                }
                if selection.host != self.edit.host || selection.caret.is_none() {
                    self.line_goal_x.set(None);
                }
                self.edit = selection;
                return;
            }
            Msg::SetSelection { id, start, end, backward } => {
                // The entity may not hold the tree's current text yet: `sync_inputs` runs at
                // render time, after the commit that mounted the field or changed its value
                // (a `setRangeText`) arrived. Applying now would drop the write on a new
                // field or clamp it against the stale text, so defer it to just after that
                // sync (see `apply_pending_selections`).
                let entity_props = self.inputs.get(&id).map(|input| input.entity.read(cx).props().clone());
                let tree_props = self.tree.nodes.get(&id).map(|node| node.props.clone());
                if selection_applies_now(entity_props.as_ref(), tree_props.as_ref()) {
                    if let Some(input) = self.inputs.get(&id) {
                        let entity = input.entity.clone();
                        entity.update(cx, |input, cx| input.set_selection_utf16(start, end, backward, cx));
                    }
                } else if tree_props.is_some() {
                    // Latest write wins, as JS's own `_selectionStart`/`End` already moved.
                    self.pending_selections.insert(id, (start, end, backward));
                    self.dirty = true;
                }
                return;
            }
            Msg::Media { id, op, value } => {
                let Some(Some(player)) = self.media.get_mut(&id) else {
                    return;
                };
                match op.as_str() {
                    "play" => player.play(),
                    "pause" => player.pause(),
                    "seek" => {
                        player.seek(value);
                        // A paused element emits no periodic timeupdate, so report the
                        // landing position itself: browsers fire timeupdate as currentTime
                        // changes, and a pause report races ahead of a same-task seek here.
                        // The seek target stands in for the player's own position, which
                        // lags the seek while a backend applies it asynchronously.
                        self.bridge.event(id, "media", json!({
                            "event": "timeupdate",
                            "currentTime": value,
                        }));
                    }
                    "volume" => player.set_volume(value),
                    "rate" => player.set_rate(value),
                    _ => warn_once(&format!("media call {op}")),
                }
                // Media operations can change pixels without a DOM commit (a
                // paused seek is the clearest case), so fall through to dirty.
            }
            Msg::Bench { req, rect, viewport, device_pixel_ratio } => {
                let Some(bench) = &mut self.bench else {
                    return;
                };
                if let Some(sample) = bench.injected.remove(&req) {
                    // JS has handled an injected input; its commits came before this.
                    bench.input_handled(sample, cx);
                } else if let Some(reply) = bench.queries.remove(&req) {
                    reply.send(json!({
                        "rect": rect,
                        "viewport": viewport,
                        "devicePixelRatio": device_pixel_ratio,
                    }));
                }
            }
            Msg::Commit { ops } => {
                if let Some(bench) = &mut self.bench {
                    bench.last_commit = Some(Instant::now());
                    bench.commits += 1;
                }
                let mut cull = self.cull.borrow_mut();
                // What a commit changes must be laid out again before it can be culled.
                let mut touched = IdSet::default();
                // Media elements in detached subtrees, paused after the batch if still
                // disconnected (a same-batch move re-attaches them and must not pause).
                let mut detached_media = Vec::new();
                for op in ops {
                    // A node moved among its siblings keeps its ancestors, so its style and size.
                    let moved_from = match &op {
                        Op::Append(_, child) | Op::Insert(_, child, _) => {
                            self.tree.nodes.get(child).and_then(|n| n.parent)
                        }
                        _ => None,
                    };
                    match &op {
                        Op::Set(id, _) | Op::Settext(id, _) => {
                            touched.insert(*id);
                        }
                        Op::Append(parent, child) | Op::Insert(parent, child, _) => {
                            touched.insert(*parent);
                            touched.extend(moved_from);
                            if moved_from != Some(*parent) {
                                cull.forget_kid(moved_from.unwrap_or(*parent), *child);
                            }
                        }
                        Op::Remove(parent, _) | Op::Detach(parent, _) => {
                            touched.insert(*parent);
                        }
                        _ => {}
                    }
                    match &op {
                        Op::Focus(target) => {
                            self.pending_focus = Some(*target);
                            continue;
                        }
                        Op::Picker(id) => {
                            if let Some(input) = self.inputs.get(id) {
                                input.entity.update(cx, |input, cx| input.open_picker(cx));
                            }
                            continue;
                        }
                        Op::Scroll(id, x, y) | Op::Smoothscroll(id, x, y) => {
                            if self.tree.nodes.contains_key(id) {
                                set_scroll(
                                    &mut self.smooth_scrolls,
                                    &mut self.scrolls.borrow_mut(),
                                    *id, *x, *y,
                                    matches!(op, Op::Smoothscroll(..)),
                                );
                            }
                            continue;
                        }
                        Op::Hover(target) => {
                            self.svg_hover =
                                std::iter::successors(*target, |&n| self.tree.get(n).parent)
                                    .take_while(|&n| self.tree.get(n).tag != "svg")
                                    .collect();
                            continue;
                        }
                        Op::Set(id, props) => {
                            if let Some(node) = self.tree.nodes.get(id) {
                                if props.measure && !node.props.measure {
                                    self.rects.borrow_mut().check_box.insert(*id);
                                }
                            }
                            self.changes.props.push(*id);
                        }
                        Op::Append(parent, child) | Op::Insert(parent, child, _) => {
                            self.changes.children.insert(*parent);
                            if moved_from != Some(*parent) {
                                self.changes.attached.push(*child);
                                // The parent it left lost a child (`:last-child` there may move).
                                self.changes.children.extend(moved_from);
                            }
                        }
                        // A removed subtree is freed, and the tree reports it (`take_freed`).
                        Op::Remove(parent, _) => {
                            self.changes.children.insert(*parent);
                        }
                        Op::Detach(parent, child) => {
                            self.changes.children.insert(*parent);
                            let mut stack = vec![*child];
                            while let Some(n) = stack.pop() {
                                if let Some(node) = self.tree.nodes.get(&n) {
                                    self.changes.gone.push(n);
                                    self.smooth_scrolls.remove(&n);
                                    if self.media.contains_key(&n) {
                                        detached_media.push(n);
                                    }
                                    stack.extend(&node.children);
                                }
                            }
                        }
                        Op::El(id, tag, _) if matches!(tag.as_str(), "video" | "audio") => {
                            self.media.insert(*id, None);
                        }
                        // New nodes are styled when attached; text needs no restyle.
                        Op::El(..) | Op::Txt(..) | Op::Settext(..) => {}
                    }
                    if let Op::El(id, _, props) = &op
                        && props.measure
                    {
                        self.rects.borrow_mut().check_box.insert(*id);
                    }
                    self.tree.apply_deferred(op);
                }
                self.tree.settle();
                let freed = self.tree.take_freed();
                let (mut measured, mut rects) = (self.measured.borrow_mut(), self.rects.borrow_mut());
                for id in &freed {
                    measured.remove(id);
                    rects.forget(*id);
                    self.scrolls.borrow_mut().remove(id);
                    self.smooth_scrolls.remove(id);
                    self.svg_shown.get_mut().remove(id);
                    self.svg_parts.get_mut().remove(id);
                    self.svg_changed.get_mut().remove(id);
                    self.svg_overflow.get_mut().remove(id);
                    self.media.remove(id);
                    self.stale_images.extend(self.canvases.remove(id));
                }
                drop((measured, rects));
                self.changes.gone.extend(freed);
                // Removing a media element from the document pauses it, as a browser does:
                // playback position and the player survive re-insertion, but decoder processes
                // and audio output do not keep running for a detached element. `new Audio()`
                // never generates a detach, so documentless playback is unaffected.
                for id in detached_media {
                    if tree_connected(&self.tree, id) {
                        continue;
                    }
                    if let Some(Some(player)) = self.media.get_mut(&id) {
                        let was_playing = player.playing();
                        // Playing or not, a detached element must not keep FFmpeg workers
                        // or an output stream alive: a paused one holds them from an earlier
                        // seek or partially played source just the same.
                        player.pause_and_release();
                        if was_playing {
                            // No further timeupdate reaches a detached element, so the pause
                            // report carries the final position itself.
                            self.bridge.event(id, "media", json!({
                                "event": "pause",
                                "currentTime": player.current_time(),
                            }));
                        }
                    }
                }
                cull.invalidate(&self.tree, touched, &|n| self.cullable(n));
                drop(cull);
                self.sync_media();
            }
        }
        self.dirty = true;
    }
}

/// Whether a node's parent chain reaches the document. Detached subtrees end at a
/// parentless root instead, as do `new Audio()` elements never inserted into one.
pub(super) fn tree_connected(tree: &crate::tree::Tree, id: u64) -> bool {
    let mut current = Some(id);
    while let Some(n) = current {
        if n == crate::tree::HTML || n == crate::tree::BODY {
            return true;
        }
        current = tree.nodes.get(&n).and_then(|node| node.parent);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bench::WindowStart, protocol::Props, render::Bridge, tree::BODY};
    use gpui::{point, px};
    use crate::ipc::IpcStream;

    #[gpui::test]
    fn input_burst_presents_the_final_overlay_without_another_event(cx: &mut gpui::TestAppContext) {
        let (host, _client) = IpcStream::pair().unwrap();
        let (tx, rx) = futures::channel::mpsc::unbounded();
        let now = Instant::now();
        let start = WindowStart { received: now, requested: now };
        let (root, cx) = cx.add_window_view(|window, cx| {
            let sink = IpcStream::null().unwrap();
            Root::new(Bridge::new(host), sink, rx, window, start, cx)
        });
        let timings = cx.update(|window, _| window.track_presentations());
        let button = |left| Props {
            style: Some(format!("position:absolute;left:{left}px;top:4px;width:40px;height:32px;padding:8px")),
            events: vec!["click".into()],
            ..Default::default()
        };
        let start = Instant::now();
        let overlay = Props {
            style: Some("position:absolute;left:0;top:0;width:100px;height:44px;z-index:10".into()),
            ..Default::default()
        };
        for ops in [
            vec![
                Op::Set(BODY, Props { style: Some("margin:0".into()), ..Default::default() }),
                Op::El(4, "input".into(), Props {
                    style: Some("position:absolute;left:0;top:0;width:100px;height:44px".into()),
                    ..Default::default()
                }),
                Op::Append(BODY, 4),
                Op::El(2, "div".into(), overlay),
                Op::El(3, "button".into(), button(0)),
                Op::Append(2, 3),
                Op::Append(BODY, 2),
            ],
            vec![Op::Set(3, button(50))],
        ] {
            tx.unbounded_send(Msg::Commit { ops }).unwrap();
            tx.unbounded_send(Msg::Settled).unwrap();
        }
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(timings.presented_since(start).is_some());
            assert!(!root.read(cx).dirty);
            for x in [51., 70., 89.] {
                assert_eq!(window.hitbox_tag_at(point(px(x), px(20.))), Some(3));
            }
            assert_eq!(window.hitbox_tag_at(point(px(10.), px(20.))), Some(2));
        });
        cx.simulate_click(point(px(51.), px(20.)), gpui::Modifiers::default());
        cx.update(|window, cx| assert!(!root.read(cx).inputs[&4].focus.is_focused(window)));
    }
    #[gpui::test]
    fn deferred_drag_input_resumes_after_frame_and_layout_messages(cx: &mut gpui::TestAppContext) {
        for tail in [Msg::Frame, Msg::LayoutSettled] {
            let (socket, _client) = IpcStream::pair().unwrap();
            let bridge = Bridge::new(socket);
            let (tx, rx) = futures::channel::mpsc::unbounded();
            let now = Instant::now();
            let start = WindowStart { received: now, requested: now };
            let (_root, window_cx) = cx.add_window_view(|window, cx| {
                Root::new(bridge.clone(), IpcStream::null().unwrap(), rx, window, start, cx)
            });
            window_cx.update(|window, cx| {
                bridge.event(BODY, "mousedown", json!({}));
                window.simulate_platform_input(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: point(px(30.), px(30.)),
                        pressed_button: Some(gpui::MouseButton::Left),
                        ..Default::default()
                    }),
                    cx,
                );
                assert!(window.has_deferred_input());
            });
            tx.unbounded_send(Msg::Settled).unwrap();
            tx.unbounded_send(Msg::Commit { ops: vec![Op::Set(BODY, Props::default())] }).unwrap();
            tx.unbounded_send(tail).unwrap();
            window_cx.run_until_parked();
            window_cx.update(|window, _| {
                assert!(!window.has_deferred_input());
                assert_eq!(window.mouse_position(), point(px(30.), px(30.)));
            });
        }
    }

}
