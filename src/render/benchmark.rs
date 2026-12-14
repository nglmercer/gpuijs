use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::profile::{Completion, FrameTimings, Presentation, PresentationWatch};
use gpui::{App, WeakEntity, Window};
use serde_json::{Value, json};

use crate::bench;
use crate::bench::Reply;
use crate::tree::{BODY, HTML, Tree};

use super::Root;

fn window_metrics(window: &Window) -> Value {
    let scale_factor = window.scale_factor();
    let logical = window.viewport_size();
    let logical_width = f32::from(logical.width);
    let logical_height = f32::from(logical.height);
    let window_bounds = window.window_bounds();
    let bounds = window_bounds.get_bounds();
    let kind = match window_bounds {
        gpui::WindowBounds::Windowed(_) => "windowed",
        gpui::WindowBounds::Maximized(_) => "maximized",
        gpui::WindowBounds::Fullscreen(_) => "fullscreen",
    };
    json!({
        "scaleFactor": scale_factor,
        "logicalSize": [logical_width, logical_height],
        "deviceSize": [
            (logical_width * scale_factor).round() as i32,
            (logical_height * scale_factor).round() as i32,
        ],
        "windowBounds": {
            "kind": kind,
            "origin": [f32::from(bounds.origin.x), f32::from(bounds.origin.y)],
            "size": [f32::from(bounds.size.width), f32::from(bounds.size.height)],
        },
    })
}

/// A benchmark driver's inputs on their way to the screen (see `bench`).
pub(super) struct BenchState {
    pub(super) _server: bench::BenchServer,
    pub(super) queries: HashMap<u64, Reply>,
    pub(super) injected: HashMap<u64, InputMeasurement>,
    /// When the last commit was applied.
    pub(super) last_commit: Option<Instant>,
    pub(super) commits: u64,
    /// JS turns that explicitly released a forced-layout presentation hold.
    pub(super) layout_settlements: u64,
    pub(super) startup: Option<StartupWindow>,
}

pub(super) struct StartupWindow {
    started: Instant,
    sidecar_spawned: Instant,
    event_loop_ready: Instant,
    window_start: bench::WindowStart,
    opened: Instant,
    first_frame: PresentationWatch,
    ready_id: String,
    ready: Option<(Instant, PresentationWatch)>,
    timings: FrameTimings,
}

impl StartupWindow {
    pub(super) fn new(
        config: &bench::Startup,
        window_start: bench::WindowStart,
        opened: Instant,
        window: &mut Window,
    ) -> Self {
        let timings = window.track_presentations();
        Self {
            started: config.started,
            sidecar_spawned: config.sidecar_spawned,
            event_loop_ready: config.event_loop_ready,
            window_start,
            opened,
            first_frame: timings.watch_since(opened),
            ready_id: config.ready_id.clone(),
            ready: None,
            timings,
        }
    }

    pub(super) fn observe(&mut self, tree: &Tree, last_commit: Option<Instant>) {
        if self.ready_id.is_empty()
            || self
                .ready
                .as_ref()
                .is_some_and(|(_, frame)| frame.get().is_some())
        {
            return;
        }
        let Some(commit) = last_commit else { return };
        let mounted = tree.nodes.iter().any(|(&id, node)| {
            node.props.id.as_deref() == Some(self.ready_id.as_str())
                && std::iter::successors(Some(id), |id| tree.nodes.get(id)?.parent)
                    .any(|id| id == BODY)
        });
        if mounted {
            self.ready
                .get_or_insert_with(|| (commit, self.timings.watch_since(commit)));
        } else {
            // A forced layout can build a scene that a later commit replaces before presentation.
            self.ready = None;
        }
    }

    fn snapshot(&self) -> Value {
        let elapsed = |at: Instant| at.duration_since(self.started).as_secs_f64() * 1000.0;
        let frame = |frame: &Presentation| {
            let (gpu_ms, status) = match frame.completion() {
                Some(Completion::Finished(at)) => (Some(elapsed(at)), "complete"),
                Some(Completion::Unavailable) => (None, "unavailable"),
                None => (None, "pending"),
            };
            json!({
                "drawStartMs": elapsed(frame.draw_started),
                "presentStartMs": elapsed(frame.present_started),
                "gpuCompleteMs": gpu_ms,
                "gpuStatus": status,
            })
        };
        json!({
            "sidecarSpawnedMs": elapsed(self.sidecar_spawned),
            "eventLoopReadyMs": elapsed(self.event_loop_ready),
            "windowReceivedMs": elapsed(self.window_start.received),
            "windowRequestedMs": elapsed(self.window_start.requested),
            "windowOpenedMs": elapsed(self.opened),
            "firstFrame": self.first_frame.get().map(frame),
            "readyId": (!self.ready_id.is_empty()).then_some(&self.ready_id),
            "readyCommitMs": self.ready.as_ref().map(|(at, _)| elapsed(*at)),
            "readyFrame": self.ready.as_ref().and_then(|(_, watch)| watch.get()).map(frame),
        })
    }
}

pub(super) struct InputMeasurement {
    started: Instant,
    timings: FrameTimings,
    reply: Reply,
}

impl BenchState {
    pub(super) fn input_handled(&self, sample: InputMeasurement, cx: &App) {
        let effects = self
            .last_commit
            .filter(|at| *at > sample.started)
            .unwrap_or(sample.started);
        cx.spawn(async move |cx| {
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut frame = None;
            let completion = loop {
                if frame.is_none() {
                    frame = sample.timings.presented_since(effects);
                }
                if let Some(completion) = frame.as_ref().and_then(|frame| frame.completion()) {
                    break Some(completion);
                }
                if Instant::now() >= deadline {
                    break None;
                }
                cx.background_executor().timer(Duration::from_millis(1)).await;
            };
            let elapsed_ms = |at: Instant| at.duration_since(sample.started).as_secs_f64() * 1000.0;
            let mut reply = match completion {
                Some(Completion::Finished(at)) => json!({ "ms": elapsed_ms(at) }),
                Some(Completion::Unavailable) => json!({ "ms": null, "reason": "gpu-unavailable" }),
                None => json!({ "ms": null, "reason": if frame.is_some() { "gpu-timeout" } else { "no-frame" } }),
            };
            if let Some(frame) = frame {
                reply["drawStartMs"] = json!(elapsed_ms(frame.draw_started));
                reply["presentStartMs"] = json!(elapsed_ms(frame.present_started));
            }
            sample.reply.send(reply);
        }).detach();
    }
}

impl Root {
    fn bench_input_state(
        &self,
        position: Option<gpui::Point<gpui::Pixels>>,
        window: &Window,
        cx: &App,
    ) -> serde_json::Value {
        let describe = |id: u64| {
            let id = id & !crate::scrollbar::THUMB_HIT;
            let node = self.tree.nodes.get(&id);
            json!({
                "id": id,
                "tag": node.map(|node| &node.tag),
                "elementId": node.and_then(|node| node.props.id.as_ref()),
                "disabled": self.tree.disabled_state(id),
            })
        };
        let native_focus = self.inputs.iter().map(|(&id, input)| (id, &input.focus))
            .chain(self.ranges.iter().map(|(&id, range)| (id, &range.focus)))
            .find_map(|(id, focus)| focus.is_focused(window).then_some(id));
        let native_input = native_focus.and_then(|id| self.inputs.get(&id).map(|input| input.entity.read(cx).bench_state()));
        let pointer = window.mouse_position();
        json!({
            "frame": self.frame.get(),
            "window": window_metrics(window),
            "windowActive": window.is_window_active(),
            "windowShown": window.is_window_shown(),
            "windowHovered": window.is_window_hovered(),
            "pointer": [f32::from(pointer.x), f32::from(pointer.y)],
            "hit": position.and_then(|position| window.hitbox_tag_at(position)).map(describe),
            "hoverTarget": window.hover_target().map(describe),
            "cssHover": self.css_hover.iter().copied().map(describe).collect::<Vec<_>>(),
            "downTarget": self.reported.down_target.get().map(describe),
            "nativeFocus": native_focus.map(describe),
            "nativeInput": native_input,
            "jsFocus": self.js_focused.map(describe),
            "pendingFocus": self.pending_focus.map(|id| json!({ "target": id.map(describe) })),
            "layoutPending": self.dirty || window.needs_draw(),
        })
    }

    /// One benchmark driver command (see `bench`). Runs outside any entity update: injected
    /// input runs the window's listeners, which update the root.
    pub(super) fn bench_command(
        this: &WeakEntity<Root>,
        request: bench::Request,
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        let Some(root) = this.upgrade() else {
            return;
        };
        let bench::Request {
            sequence,
            what,
            reply,
        } = request;
        match what {
            bench::What::Startup => {
                let startup = root
                    .read(cx)
                    .bench
                    .as_ref()
                    .and_then(|bench| bench.startup.as_ref());
                let mut output = match startup {
                    Some(startup) => startup.snapshot(),
                    None => json!({ "error": "set GPUIJS_BENCH_STARTUP before launching GPUiJS" }),
                };
                output["window"] = window_metrics(window);
                reply.send(output);
            }
            bench::What::RenderState => {
                let root = root.read(cx);
                if let Some(bench) = &root.bench {
                    // Only a draw started after this commit and submitted to the surface
                    // counts. An offscreen capture or forced layout alone can't satisfy it.
                    let timings = window.track_presentations();
                    let present_ms = bench.last_commit.and_then(|commit| {
                        let frame = timings.presented_since(commit)?;
                        Some(frame.present_started.duration_since(commit).as_secs_f64() * 1000.)
                    });
                    reply.send(json!({
                        "frame": root.frame.get(),
                        "commits": bench.commits,
                        "commitToPresentMs": present_ms,
                        "presentationHeld": window.presentation_held(),
                        "inputPending": window.has_deferred_input(),
                        "inputUnsettled": root.bridge.unsettled(),
                        "layoutSettlements": bench.layout_settlements,
                        "window": window_metrics(window),
                    }));
                }
            }
            bench::What::Query { selector, index } => root.update(cx, |root, _| {
                if let Some(bench) = &mut root.bench {
                    bench.queries.insert(sequence, reply);
                }
                let query = json!({ "req": sequence, "selector": selector, "index": index });
                root.bridge.event(HTML, "benchQuery", query);
            }),
            bench::What::Screenshot { path, diagnostics } => {
                // Offscreen capture (see `Window::capture_frame`): redraws the
                // current scene settled, so it is fresh even if no frame was
                // presented since the last input.
                let mut output = match window.capture_frame(cx) {
                    Some((width, height, rgba)) => match bench::write_png(&path, width, height, &rgba) {
                        Ok(()) => json!({ "screenshot": { "path": path, "width": width, "height": height } }),
                        Err(error) => json!({ "error": error }),
                    },
                    None => json!({ "error": "frame capture is not supported on this platform" }),
                };
                if diagnostics {
                    output["diagnostics"] = root.read(cx).bench_input_state(Some(window.mouse_position()), window, cx);
                }
                reply.send(output);
            }
            bench::What::Input { input, acknowledge, diagnostics } => {
                // Hidden, it draws nothing (minimised, covered, the display asleep).
                if !window.is_window_visible() {
                    reply.send(json!({ "error": "the gpuijs window is hidden" }));
                    return;
                }
                // A commit can reach the root just before a driver command or while drawing
                // is deferred for a synchronous read. Pointer input needs that commit's hit
                // boxes even when its first frame has not been presented.
                let position = input.position();
                if position.is_some() && (root.read(cx).dirty || window.needs_draw()) {
                    window.draw_settled(cx).clear();
                }
                let before = (acknowledge && diagnostics)
                    .then(|| root.read(cx).bench_input_state(position, window, cx));
                let focused = root
                    .read(cx)
                    .inputs
                    .values()
                    .find(|i| i.focus.is_focused(window))
                    .map(|i| i.entity.clone());
                let field = focused.is_some();
                let timings = (!acknowledge).then(|| window.track_presentations());
                let start = bench::inject(&input, focused, window, cx);
                // Typed into focused editable content as the platform's input handler would.
                if let (Some(text), false) = (input.text_insertion(), field) {
                    root.update(cx, |root, cx| {
                        if root.edit.host.is_some() {
                            gpui::EntityInputHandler::replace_text_in_range(root, None, text, window, cx);
                        }
                    });
                }
                let Some(timings) = timings else {
                    let mut result = json!({ "injected": true });
                    if let Some(before) = before {
                        result["diagnostics"] = json!({
                            "before": before,
                            "after": root.read(cx).bench_input_state(position, window, cx),
                        });
                    }
                    reply.send(result);
                    return;
                };
                root.update(cx, |root, _| {
                    if let Some(bench) = &mut root.bench {
                        bench.injected.insert(sequence, InputMeasurement { started: start, timings, reply });
                    }
                    // Sent after the events the input caused: JS answers once it has handled them.
                    root.bridge.event(HTML, "benchSettle", json!({ "req": sequence }));
                });
            }
        }
    }
}
