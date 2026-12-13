//! Writes host messages to JavaScript without blocking the UI thread.

use std::cell::Cell;
use std::io::Write;
use std::rc::Rc;

use crate::ipc::IpcStream;

use serde_json::json;

/// Writes events back to the JS side. A thread does the writing: JS stops reading the socket while
/// it waits on a layout sync, and a full socket must not block the UI thread that answers the sync.
#[derive(Clone)]
pub struct Bridge(std::sync::mpsc::Sender<String>, Rc<Cell<bool>>, u64);

/// Events that aren't input: JS sends no `settled` for them (see `Msg::Settled`).
const NOT_INPUT: [&str; 24] = [
    "frame",
    "resize",
    "viewportscale",
    "textarea-resize",
    "scroll",
    "benchQuery",
    "benchSettle",
    "visibilitychange",
    "appearance",
    "focusmodality",
    "menu",
    "tray",
    "menu-closed",
    "dialog",
    "clipboard",
    "window",
    "app",
    "media",
    "notification",
    "open-url",
    "protocol",
    "second-instance",
    "single-instance",
    "selection",
];

/// The writer thread behind a `Bridge`: drains queued lines onto JS's socket.
fn spawn_writer(rx: std::sync::mpsc::Receiver<String>, mut stream: IpcStream) {
    std::thread::spawn(move || {
        for line in rx {
            if let Err(e) = writeln!(stream, "{line}") {
                eprintln!("[gpuijs] failed to send a message to js: {e}");
            }
        }
    });
}

impl Bridge {
    /// An already-attached bridge (the tests' socket pairs); production uses
    /// `deferred` so the event loop need not wait for JS to connect.
    #[allow(dead_code)]
    pub fn new(stream: IpcStream) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        spawn_writer(rx, stream);
        Bridge(tx, Rc::default(), 1)
    }

    /// A bridge whose JS socket has not connected yet. The returned sender
    /// attaches the stream when the deferred `accept` gets it; lines sent
    /// before then queue in the channel and flush in order once it attaches.
    /// This lets the host start its event loop (AppKit on macOS, where a cold
    /// deep link is delivered) before JS connects, instead of deadlocking on
    /// an app whose first window is opened by the `open-url` listener itself:
    /// host waiting for the connection, connection waiting for the window,
    /// window waiting for the URL.
    pub fn deferred() -> (Self, std::sync::mpsc::Sender<IpcStream>) {
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let (stream_tx, stream_rx) = std::sync::mpsc::channel::<IpcStream>();
        std::thread::spawn(move || {
            // Blocks until the accept thread hands over JS's connection (or
            // every sender drops, when there will never be one).
            let Ok(stream) = stream_rx.recv() else { return };
            spawn_writer(rx, stream);
        });
        (Bridge(tx, Rc::default(), 1), stream_tx)
    }

    /// The same socket, addressed as one window's events. Input settlement is per window.
    pub fn for_window(&self, window: u64) -> Self {
        Bridge(self.0.clone(), Rc::default(), window)
    }

    pub(crate) fn window_id(&self) -> u64 {
        self.2
    }

    /// JS was sent input it hasn't reported done with (`Msg::Settled`).
    pub(super) fn unsettled(&self) -> bool {
        self.1.get()
    }

    /// The settlement flag shared with the window, so platform input can queue behind JS.
    pub(super) fn unsettled_state(&self) -> Rc<Cell<bool>> {
        self.1.clone()
    }

    pub(super) fn settled(&self) {
        self.1.set(false);
    }

    pub(super) fn send(&self, msg: serde_json::Value) {
        // Fails only once the writer has stopped, which it never does on its own.
        let _ = self.0.send(msg.to_string());
    }

    pub fn event(&self, id: u64, kind: &str, mut extra: serde_json::Value) {
        extra["t"] = json!("event");
        extra["id"] = json!(id);
        extra["type"] = json!(kind);
        extra["window"] = json!(self.2);
        if !NOT_INPUT.contains(&kind) {
            self.1.set(true);
        }
        self.send(extra);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_bridge_queues_until_the_socket_attaches() {
        use std::io::{BufRead, BufReader};
        // A cold deep link can be delivered before JS has connected: the line
        // must queue host-side and flush, in order, once the socket attaches.
        let (host_end, js_end) = crate::ipc::IpcStream::pair().unwrap();
        js_end.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        let (bridge, attach) = Bridge::deferred();
        bridge.event(1, "open-url", serde_json::json!({ "url": "myapp://open" }));
        attach.send(host_end).unwrap();
        let mut line = String::new();
        BufReader::new(js_end).read_line(&mut line).unwrap();
        assert!(line.contains("\"type\":\"open-url\""), "{line}");
        assert!(line.contains("\"url\":\"myapp://open\""), "{line}");
    }

    #[test]
    fn layout_notifications_do_not_leave_input_pending() {
        let (host, _client) = IpcStream::pair().unwrap();
        let bridge = Bridge::new(host);
        for kind in ["viewportscale", "textarea-resize"] {
            bridge.event(1, kind, json!({}));
            assert!(!bridge.unsettled());
        }
        bridge.event(1, "keydown", json!({}));
        bridge.event(1, "viewportscale", json!({}));
        assert!(bridge.unsettled());
        bridge.settled();
        assert!(!bridge.unsettled());
    }
}
