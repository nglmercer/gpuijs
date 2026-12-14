//! Input-to-pixels benchmarking, on when `GPUIJS_BENCH_SOCKET` names a socket path. A driver
//! connects and sends JSON lines; each gets one reply line with the same `id`:
//!
//! - `{"id":1,"cmd":"query","selector":".menu-item","index":2}` →
//!   `{"id":1,"rect":{"x":..,"y":..,"width":..,"height":..,"value":..}}` (`null` when nothing
//!   matches; `value` is a field's text). Replies also carry the JS viewport and
//!   `devicePixelRatio`, for comparison with the native window metrics below;
//! - `{"id":2,"cmd":"input","input":{"kind":"move","x":10,"y":20}}` → `{"id":2,"ms":4.2}`: from
//!   injecting the input until the GPU finished the first frame drawn after JS handled it.
//!   `drawStartMs` and `presentStartMs` give the CPU milestones for that same frame. `ms` is null
//!   with a `reason` if the window did not present or GPU completion could not be measured.
//!   Set `"acknowledge":true` to receive `{"id":2,"injected":true}` immediately after injection.
//!   An input of `{"kind":"leave"}` simulates the pointer leaving the window. An input of
//!   `{"kind":"filedrop","x":10,"y":20,"paths":["C:/tmp/a.txt"]}` simulates an OS file
//!   drag entering, moving over and dropping at that point.
//!   With `"diagnostics":true`, this acknowledgement also includes native hit, hover, focus and
//!   window-shown state before and after dispatch, sampled without another layout.
//! - `{"id":3,"cmd":"screenshot","path":"/tmp/frame.png"}` →
//!   `{"id":3,"screenshot":{"path":"/tmp/frame.png","width":1400,"height":1000}}`: the current
//!   frame rendered offscreen by the host and written as a PNG (no compositor involved, so it
//!   works while the window is occluded, minimized, or under a headless display server).
//!   Set `"diagnostics":true` to include the native hit, hover, focus and window-shown state of
//!   that frame.
//! - `{"id":4,"cmd":"renderstate"}` reports the last layout frame and whether its presentation
//!   is held. `commits` counts applied commits. `commitToPresentMs` measures the first
//!   tracked submission drawn after the latest commit, or null until presented.
//!   Read once before input to start tracking. No layout or draw is requested. Includes the
//!   native `window` metrics: `scaleFactor`, logical viewport size, rounded device size and
//!   window bounds. Input/screenshot diagnostics carry the same `window` object.
//! - `{"id":5,"cmd":"startup"}` reads native startup milestones. Set `GPUIJS_BENCH_STARTUP`
//!   to an empty value to time the first frame, or to an element ID to also time its first frame.
//!   Includes the same native `window` metrics.
//!
//! Inputs enter where the platform's do (`Window::simulate_platform_input`); typing also inserts the text
//! into the focused field as macOS's text input does.
//! Set `GPUIJS_BENCH_ISOLATE_POINTER=1` to drive a benchmark window's pointer exclusively
//! through injected events, for tests where a physical pointer could invalidate the result.

use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;

use crate::ipc::{IpcListener, IpcStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    App, EntityInputHandler, ExternalPaths, FileDropEvent, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseExitEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollWheelEvent, TouchPhase, Window,
    point, px,
};
use serde::Deserialize;
use serde_json::Value;

use crate::input::TextInput;

#[derive(Deserialize, Debug)]
struct Command {
    id: u64,
    #[serde(flatten)]
    what: What,
}

pub struct Request {
    pub sequence: u64,
    pub what: What,
    pub reply: Reply,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum What {
    RenderState,
    Startup,
    /// The `index`th match (default the first).
    Query {
        selector: String,
        #[serde(default)]
        index: usize,
    },
    Input {
        input: Input,
        #[serde(default)]
        acknowledge: bool,
        #[serde(default)]
        diagnostics: bool,
    },
    /// Capture the current frame offscreen (see the module docs).
    Screenshot {
        path: String,
        #[serde(default)]
        diagnostics: bool,
    },
}

pub(crate) struct Startup {
    pub(crate) started: Instant,
    pub(crate) sidecar_spawned: Instant,
    pub(crate) event_loop_ready: Instant,
    pub(crate) ready_id: String,
}

impl gpui::Global for Startup {}

pub(crate) struct WindowStart {
    pub(crate) received: Instant,
    pub(crate) requested: Instant,
}

/// An input, at window coordinates in CSS pixels.
#[derive(Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Input {
    Move {
        x: f32,
        y: f32,
        /// A held button reported with the move.
        #[serde(default)]
        button: Option<ClickButton>,
    },
    Leave,
    /// A press and release for the given button, timed from the release.
    Click(MouseButtonInput),
    /// A press without a release.
    MouseDown(MouseButtonInput),
    /// A release that can be sent independently of a press.
    MouseUp(MouseButtonInput),
    /// `dy` as a DOM wheel event's `deltaY`: positive scrolls down.
    Wheel {
        x: f32,
        y: f32,
        dy: f32,
        /// Start a new gesture even if the preceding wheel just latched to a scroller.
        #[serde(default)]
        start: bool,
    },
    /// A left-button drag from `(x, y)` by `(dx, dy)`, with intermediate moves.
    Drag {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    /// An OS file drag entering, moving over and dropping at `(x, y)`.
    FileDrop {
        x: f32,
        y: f32,
        paths: Vec<PathBuf>,
    },
    /// One key typed: its key-down, its text into the focused field when printable, then
    /// its key-up — a physical tap, as a person presses and releases.
    Key {
        text: String,
        #[serde(default)]
        modifiers: Modifiers,
    },
    /// A physical press with no release and no text (pair with `KeyUp` to time a held key).
    KeyDown {
        text: String,
        #[serde(default)]
        modifiers: Modifiers,
    },
    /// A physical release.
    KeyUp {
        text: String,
        #[serde(default)]
        modifiers: Modifiers,
    },
}

#[derive(Debug, Deserialize, Copy, Clone)]
pub struct MouseButtonInput {
    x: f32,
    y: f32,
    #[serde(default)]
    button: ClickButton,
    /// Native click count for this transition (one by default).
    #[serde(default, rename = "clickCount")]
    click_count: Option<usize>,
}

#[derive(Debug, Default, Deserialize, Copy, Clone)]
#[serde(rename_all = "lowercase")]
pub enum ClickButton {
    #[default]
    Left,
    Right,
    Middle,
}

impl From<ClickButton> for MouseButton {
    fn from(button: ClickButton) -> Self {
        match button {
            ClickButton::Left => Self::Left,
            ClickButton::Right => Self::Right,
            ClickButton::Middle => Self::Middle,
        }
    }
}

struct Client {
    generation: u64,
    stream: IpcStream,
}

/// A reply belongs to the client and request that initiated it, even after a driver reconnects.
pub struct Reply {
    clients: Arc<Mutex<Option<Client>>>,
    generation: u64,
    id: u64,
}

impl Reply {
    pub fn send(self, mut reply: Value) {
        reply["id"] = self.id.into();
        if let Ok(mut slot) = self.clients.lock()
            && let Some(client) = slot.as_mut().filter(|client| client.generation == self.generation)
            && let Err(e) = writeln!(client.stream, "{reply}")
        {
            eprintln!("[gpuijs bench] failed to reply: {e}");
        }
    }
}

pub struct BenchServer {
    path: PathBuf,
    stopped: Arc<AtomicBool>,
    clients: Arc<Mutex<Option<Client>>>,
}

impl Drop for BenchServer {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Ok(mut active) = self.clients.lock()
            && let Some(client) = active.take()
        {
            let _ = client.stream.shutdown(Shutdown::Both);
        }
        // Wake the listener if no client is currently connected.
        let _ = IpcStream::connect(&self.path);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The first window uses the configured socket. Later windows use the same path
/// with their numeric window ID appended, keeping the first driver's connection alive.
pub fn listen(window: u64) -> Option<(UnboundedReceiver<Request>, BenchServer)> {
    let mut path = std::env::var_os("GPUIJS_BENCH_SOCKET")?;
    if window != 1 {
        path.push(format!(".{window}"));
    }
    let path = PathBuf::from(path);
    let _ = std::fs::remove_file(&path);
    let listener = match IpcListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!(
                "[gpuijs bench] can't listen on {}: {e}",
                path.to_string_lossy()
            );
            return None;
        }
    };
    let clients = Arc::new(Mutex::new(None));
    let active = clients.clone();
    let stopped = Arc::new(AtomicBool::new(false));
    let shutdown = stopped.clone();
    let (tx, rx) = unbounded();
    std::thread::spawn(move || {
        // One driver often performs several independent probes. Keep accepting after one
        // disconnects instead of making the socket useless for the rest of the app's run.
        let mut sequence = 0;
        for generation in 1.. {
            let Ok(stream) = listener.accept() else { break };
            let Ok(mut slot) = active.lock() else { break };
            if shutdown.load(Ordering::Relaxed) {
                break;
            }
            let Ok(sink) = stream.try_clone() else { continue };
            *slot = Some(Client { generation, stream: sink });
            drop(slot);
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str::<Command>(&line) {
                    Ok(command) => {
                        sequence += 1;
                        let reply = Reply { clients: active.clone(), generation, id: command.id };
                        if tx.unbounded_send(Request { sequence, what: command.what, reply }).is_err() {
                            break;
                        }
                    }
                    Err(e) => eprintln!("[gpuijs bench] bad command {line:?}: {e}"),
                }
            }
            if let Ok(mut slot) = active.lock() {
                slot.take();
            }
            if shutdown.load(Ordering::Relaxed) {
                break;
            }
        }
    });
    let server = BenchServer { path, stopped, clients };
    Some((rx, server))
}

impl Input {
    pub(super) fn position(&self) -> Option<Point<Pixels>> {
        match *self {
            Self::Move { x, y, .. }
            | Self::Click(MouseButtonInput { x, y, .. })
            | Self::MouseDown(MouseButtonInput { x, y, .. })
            | Self::MouseUp(MouseButtonInput { x, y, .. })
            | Self::Wheel { x, y, .. }
            | Self::Drag { x, y, .. } => {
                Some(point(px(x), px(y)))
            }
            _ => None,
        }
    }

    /// Text the platform input handler inserts for this input, if any. Modified shortcuts and
    /// named keys are key events only.
    pub fn text_insertion(&self) -> Option<&str> {
        match self {
            Input::Key { text, modifiers }
                if text.chars().count() == 1
                    && !modifiers.control
                    && !modifiers.alt
                    && !modifiers.platform =>
            {
                Some(text)
            }
            _ => None,
        }
    }
}

/// Sends `input` into the window as the platform would; `focused` is the text field typing goes
/// into. Returns when its timing starts: a click's at the release, as a browser's `click` event.
pub fn inject(
    input: &Input,
    focused: Option<gpui::Entity<TextInput>>,
    window: &mut Window,
    cx: &mut App,
) -> Instant {
    let mut start = Instant::now();
    match *input {
        Input::Move { x, y, button } => {
            let modifiers = Modifiers::default();
            window.simulate_platform_input(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(px(x), px(y)),
                    pressed_button: button.map(MouseButton::from),
                    modifiers,
                }),
                cx,
            );
        }
        Input::Leave => {
            window.simulate_platform_input(
                PlatformInput::MouseExited(MouseExitEvent {
                    position: window.mouse_position(),
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
        }
        Input::Click(mouse) | Input::MouseDown(mouse) | Input::MouseUp(mouse) => {
            let modifiers = Modifiers::default();
            let position = point(px(mouse.x), px(mouse.y));
            let button = mouse.button.into();
            let click_count = mouse.click_count.unwrap_or(1);
            if matches!(input, Input::Click(_)) {
                // A complete click includes the pointer's arrival, as in ordinary platform input.
                window.simulate_platform_input(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers,
                    }),
                    cx,
                );
            }
            if !matches!(input, Input::MouseUp(_)) {
                window.simulate_platform_input(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button,
                        position,
                        modifiers,
                        click_count,
                        first_mouse: false,
                    }),
                    cx,
                );
            }
            if !matches!(input, Input::MouseDown(_)) {
                start = Instant::now();
                window.simulate_platform_input(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button,
                        position,
                        modifiers,
                        click_count,
                    }),
                    cx,
                );
            }
        }
        Input::Drag { x, y, dx, dy } => {
            let modifiers = Modifiers::default();
            let from = point(px(x), px(y));
            let to = point(px(x + dx), px(y + dy));
            window.simulate_platform_input(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: from,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            for step in 1..=8 {
                let ratio = step as f32 / 8.0;
                window.simulate_platform_input(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: point(from.x + px(dx * ratio), from.y + px(dy * ratio)),
                        pressed_button: Some(MouseButton::Left),
                        modifiers,
                    }),
                    cx,
                );
            }
            start = Instant::now();
            window.simulate_platform_input(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: to,
                    modifiers,
                    click_count: 1,
                }),
                cx,
            );
        }
        Input::FileDrop { x, y, ref paths } => {
            let position = point(px(x), px(y));
            window.simulate_platform_input(
                PlatformInput::FileDrop(FileDropEvent::Entered {
                    position,
                    paths: ExternalPaths::new(paths.iter().cloned()),
                }),
                cx,
            );
            window.simulate_platform_input(
                PlatformInput::FileDrop(FileDropEvent::Pending { position }),
                cx,
            );
            start = Instant::now();
            window.simulate_platform_input(
                PlatformInput::FileDrop(FileDropEvent::Submit { position }),
                cx,
            );
        }
        Input::Wheel { x, y, dy, start } => {
            let modifiers = Modifiers::default();
            window.simulate_platform_input(
                PlatformInput::ScrollWheel(ScrollWheelEvent {
                    position: point(px(x), px(y)),
                    // gpui's deltas move the content: down the page is negative.
                    delta: ScrollDelta::Pixels(point(px(0.), px(-dy))),
                    modifiers,
                    touch_phase: if start { TouchPhase::Started } else { TouchPhase::Moved },
                }),
                cx,
            );
        }
        Input::Key {
            ref text,
            modifiers,
        } => {
            let insertion = input.text_insertion();
            let keystroke = Keystroke {
                modifiers,
                key: text.to_lowercase(),
                key_char: insertion.map(str::to_owned),
            };
            window.simulate_platform_input(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                }),
                cx,
            );
            // When the press itself queued behind JS, its platform text insertion is queued with
            // it and replayed on dispatch. Inserting here as well would type the character twice.
            let keydown_queued = window.has_deferred_input();
            if let (Some(field), Some(text)) = (focused, insertion)
                && !keydown_queued
            {
                field.update(cx, |field, cx| {
                    field.replace_text_in_range(None, text, window, cx)
                });
            }
            // A typed key is released too: its key-up follows the text, as a tap does.
            window.simulate_platform_input(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
        }
        Input::KeyDown { ref text, modifiers } => {
            let key_char = (text.chars().count() == 1
                && !modifiers.control
                && !modifiers.alt
                && !modifiers.platform)
                .then(|| text.clone());
            window.simulate_platform_input(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers,
                        key: text.to_lowercase(),
                        key_char,
                    },
                    is_held: false,
                }),
                cx,
            );
        }
        Input::KeyUp { ref text, modifiers } => {
            let key_char = (text.chars().count() == 1
                && !modifiers.control
                && !modifiers.alt
                && !modifiers.platform)
                .then(|| text.clone());
            window.simulate_platform_input(
                PlatformInput::KeyUp(KeyUpEvent {
                    keystroke: Keystroke {
                        modifiers,
                        key: text.to_lowercase(),
                        key_char,
                    },
                }),
                cx,
            );
        }
    }
    start
}

/// Writes captured RGBA pixels as a PNG (the `screenshot` command's output).
pub fn write_png(path: &str, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    use image::ImageEncoder;
    let file = std::fs::File::create(path).map_err(|e| format!("create {path}: {e}"))?;
    let encoder = image::codecs::png::PngEncoder::new(file);
    encoder
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("encode {path}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reply_to_a_disconnected_driver_cannot_resolve_a_new_request() {
        let (_old_reader, old_stream) = IpcStream::pair().unwrap();
        let clients = Arc::new(Mutex::new(Some(Client { generation: 1, stream: old_stream })));
        let old_reply = Reply { clients: clients.clone(), generation: 1, id: 1 };

        let (reader, stream) = IpcStream::pair().unwrap();
        reader.set_read_timeout(Some(std::time::Duration::from_secs(1))).unwrap();
        *clients.lock().unwrap() = Some(Client { generation: 2, stream });
        old_reply.send(json!({ "ms": 12 }));
        Reply { clients, generation: 2, id: 1 }.send(json!({ "frame": 2 }));

        let line = BufReader::new(reader).lines().next().unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), json!({ "id": 1, "frame": 2 }));
    }
}
