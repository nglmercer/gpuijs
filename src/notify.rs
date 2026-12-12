//! Desktop notifications for JS's web `Notification` (`js/src/native/native.ts`).
//!
//! Linux talks to `org.freedesktop.Notifications` on the session bus with zbus (the same
//! version vendored gpui's ashpd portals already pull in): `Notify` shows, `CloseNotification`
//! dismisses, and the `NotificationClosed` / `ActionInvoked` signals come back as events.
//! Windows uses WinRT toasts. Clicking one focuses its window. On macOS, `show` reports an error
//! until the app integrates UNUserNotificationCenter and bundle entitlements.

use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::sync::{Mutex, OnceLock};

#[cfg(windows)]
mod windows;

use gpui::{AnyWindowHandle, App};
#[cfg(target_os = "linux")]
use gpui::Window;
use serde_json::json;

use crate::render::Bridge;
use crate::tree::HTML;

/// What JS sends for one `new Notification(title, options)`.
#[derive(Debug, Clone, Default)]
pub struct Spec {
    pub app_name: String,
    pub title: String,
    pub body: String,
    /// A freedesktop icon name or absolute path, as the web `icon` string is passed through.
    pub icon: String,
    pub tag: String,
    pub silent: bool,
}

/// How long the server keeps a notification up; `-1` is its own default expiry (web semantics:
/// the user or the daemon dismisses it, not the app). The pure helpers below are used by the
/// Linux agent and exercised by tests everywhere.
#[allow(dead_code)]
pub const EXPIRE_TIMEOUT: i32 = -1;

/// The actions every notification is shown with: the `default` action a body click invokes,
/// with no button label of its own.
#[allow(dead_code)]
pub fn actions() -> Vec<String> {
    vec!["default".into(), String::new()]
}

/// The hints a notification is shown with: `silent` suppresses the daemon's sound.
#[allow(dead_code)]
pub fn hints(silent: bool) -> Vec<(&'static str, bool)> {
    if silent {
        vec![("suppress-sound", true)]
    } else {
        Vec::new()
    }
}

/// Whether a daemon's `GetCapabilities` list advertises markup in the body. A daemon that
/// does interprets tags/entities there, so a body meant as plain text must be escaped first.
#[allow(dead_code)]
pub fn has_body_markup(capabilities: &[String]) -> bool {
    capabilities
        .iter()
        .any(|capability| capability == "body-markup")
}

/// XML-escapes text for a markup-aware daemon (`&` first, so existing entities stay literal).
#[allow(dead_code)]
pub fn escape_markup(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The body as sent to the daemon: escaped when it advertises `body-markup`, unchanged otherwise.
#[allow(dead_code)]
pub fn body_for_daemon(body: &str, body_markup: bool) -> String {
    if body_markup {
        escape_markup(body)
    } else {
        body.to_string()
    }
}

/// The live notifications: JS id ↔ freedesktop id, tag → freedesktop id (for `replaces_id`),
/// and the window a click should focus. Pure bookkeeping; the dbus agent below drives it.
#[derive(Default)]
#[allow(dead_code)]
pub struct Registry {
    by_native: HashMap<u32, u64>,
    by_js: HashMap<u64, u32>,
    by_tag: HashMap<String, u32>,
    windows: HashMap<u64, AnyWindowHandle>,
}

#[allow(dead_code)]
impl Registry {
    /// The live notification `replaces_id` for `tag` (0 when none, and always for no tag:
    /// untagged notifications never replace).
    pub fn replaces_id(&self, tag: &str) -> u32 {
        if tag.is_empty() {
            0
        } else {
            self.by_tag.get(tag).copied().unwrap_or(0)
        }
    }

    /// Records a shown notification; when its tag was already live, the displaced JS id is
    /// returned (its desktop entry was replaced, so JS hears `close` for it).
    ///
    /// The daemon may reuse the displaced entry's native id for the replacement (same-id
    /// replacement): the displaced JS id's reverse lookup and window entry must still go,
    /// or closing the replacement (which only clears its own records) leaks them. The tag
    /// stays mapped to the replacement either way.
    pub fn register(
        &mut self,
        js_id: u64,
        tag: &str,
        native_id: u32,
        window: Option<AnyWindowHandle>,
    ) -> Option<u64> {
        let displaced_native = if tag.is_empty() {
            None
        } else {
            self.by_tag.insert(tag.into(), native_id)
        };
        let mut displaced_js = None;
        // The JS id the tag pointed at before this registration, even when the native id
        // is unchanged: evict its reverse/window records (the tag already maps onward).
        if let Some(old_native) = displaced_native
            && let Some(old_js) = self.by_native.remove(&old_native)
            && old_js != js_id
        {
            self.by_js.remove(&old_js);
            self.windows.remove(&old_js);
            displaced_js = Some(old_js);
        }
        // Whoever currently holds this native id (a same-id tagged predecessor was removed
        // just above; this covers collisions the tag did not name): evict it too, and any
        // tag of its that still points here — except the tag being registered, which is
        // the replacement's.
        if let Some(current_js) = self.by_native.get(&native_id).copied()
            && current_js != js_id
        {
            self.by_native.remove(&native_id);
            self.by_js.remove(&current_js);
            self.windows.remove(&current_js);
            displaced_js = displaced_js.or(Some(current_js));
            let stale_tags: Vec<String> = self
                .by_tag
                .iter()
                .filter(|(name, id)| **id == native_id && name.as_str() != tag)
                .map(|(name, _)| name.clone())
                .collect();
            for stale in stale_tags {
                self.by_tag.remove(&stale);
            }
        }
        self.by_native.insert(native_id, js_id);
        self.by_js.insert(js_id, native_id);
        if let Some(window) = window {
            self.windows.insert(js_id, window);
        }
        displaced_js
    }

    pub fn js_for_native(&self, native_id: u32) -> Option<u64> {
        self.by_native.get(&native_id).copied()
    }

    pub fn window_for_native(&self, native_id: u32) -> Option<AnyWindowHandle> {
        self.by_native
            .get(&native_id)
            .and_then(|js| self.windows.get(js).copied())
    }

    /// Forgets a closed notification, returning its JS id and tag.
    pub fn remove_native(&mut self, native_id: u32) -> Option<(u64, String)> {
        let js_id = self.by_native.remove(&native_id)?;
        self.by_js.remove(&js_id);
        self.windows.remove(&js_id);
        let tag = self
            .by_tag
            .iter()
            .find(|(_, id)| **id == native_id)
            .map(|(tag, _)| tag.clone());
        if let Some(tag) = &tag {
            self.by_tag.remove(tag);
        }
        Some((js_id, tag.unwrap_or_default()))
    }

    /// Forgets a notification closed from JS, returning its freedesktop id.
    pub fn remove_js(&mut self, js_id: u64) -> Option<u32> {
        let native_id = self.by_js.remove(&js_id)?;
        self.by_native.remove(&native_id);
        self.windows.remove(&js_id);
        if let Some(tag) = self
            .by_tag
            .iter()
            .find(|(_, id)| **id == native_id)
            .map(|(tag, _)| tag.clone())
        {
            self.by_tag.remove(&tag);
        }
        Some(native_id)
    }
}

fn reply_error(bridge: &Bridge, req: u64, nid: u64, error: &str) {
    bridge.event(
        HTML,
        "notification",
        json!({ "req": req, "nid": nid, "error": error }),
    );
}

/// `new Notification(...)` from JS: show through the platform notification service.
pub fn show(
    req: u64,
    nid: u64,
    spec: Spec,
    window: Option<AnyWindowHandle>,
    bridge: &Bridge,
    cx: &mut App,
) {
    #[cfg(target_os = "linux")]
    {
        let tx = agent_sender(cx, bridge);
        if tx
            .unbounded_send(Command::Show {
                req,
                nid,
                spec,
                window,
            })
            .is_err()
        {
            reply_error(bridge, req, nid, "notification agent stopped");
        }
    }
    #[cfg(windows)]
    if let Err(err) = windows::show(req, nid, spec, window, bridge, cx) {
        reply_error(bridge, req, nid, &err.to_string());
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (spec, window, cx);
        reply_error(
            bridge,
            req,
            nid,
            "desktop notifications are not supported on this platform yet",
        );
    }
}

/// `notification.close()` from JS. Fire-and-forget: JS has already fired its `close` event.
pub fn close(nid: u64) {
    #[cfg(target_os = "linux")]
    if let Some(tx) = agent_sender_if_started() {
        let _ = tx.unbounded_send(Command::Close { nid });
    }
    #[cfg(windows)]
    windows::close(nid);
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = nid;
}

#[cfg(target_os = "linux")]
enum Command {
    Show {
        req: u64,
        nid: u64,
        spec: Spec,
        window: Option<AnyWindowHandle>,
    },
    Close {
        nid: u64,
    },
}

#[cfg(target_os = "linux")]
type Sender = futures::channel::mpsc::UnboundedSender<Command>;

#[cfg(target_os = "linux")]
fn agent_slot() -> &'static Mutex<Option<Sender>> {
    static SLOT: OnceLock<Mutex<Option<Sender>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

#[cfg(target_os = "linux")]
fn agent_sender_if_started() -> Option<Sender> {
    agent_slot().lock().unwrap().clone()
}

/// A session-bus connection with a method timeout: without one, a daemon that never replies
/// (some are activatable waiters, e.g. KDE's `plasma_waitforname`, when the real daemon is not
/// running) hangs `Notify` — and JS's `show` — forever instead of failing into `error`.
#[cfg(target_os = "linux")]
async fn session_connection() -> zbus::Result<zbus::Connection> {
    zbus::conn::Builder::session()?
        .method_timeout(std::time::Duration::from_secs(10))
        .build()
        .await
}

/// The daemon's capabilities, cached for the lifetime of one connection: whether it
/// advertises `body-markup` decides if bodies are XML-escaped (see `body_for_daemon`).
/// A failed query falls back to plain text rather than failing the notification.
#[cfg(target_os = "linux")]
async fn capabilities_body_markup(conn: &zbus::Connection) -> bool {
    match conn
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "GetCapabilities",
            &(),
        )
        .await
    {
        Ok(reply) => match reply.body().deserialize::<Vec<String>>() {
            Ok(capabilities) => has_body_markup(&capabilities),
            Err(e) => {
                eprintln!("[gpuijs] notifications: bad GetCapabilities reply: {e}");
                false
            }
        },
        Err(e) => {
            eprintln!("[gpuijs] notifications: GetCapabilities failed: {e}");
            false
        }
    }
}

/// The unique bus name currently owning `org.freedesktop.Notifications`, via the bus
/// driver's `GetNameOwner`. The bus stamps this (never a client-supplied) name as the
/// sender of the daemon's messages, so it is the identity `handle_signal` trusts.
/// `None` when no daemon owns the name (or the query fails): callers fail closed and
/// accept no signals until a later connection resolves an owner.
#[cfg(target_os = "linux")]
async fn daemon_unique_name(conn: &zbus::Connection) -> Option<String> {
    match conn
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &"org.freedesktop.Notifications",
        )
        .await
    {
        Ok(reply) => match reply.body().deserialize::<zbus::names::OwnedUniqueName>() {
            Ok(owner) => Some(owner.as_str().to_owned()),
            Err(e) => {
                eprintln!("[gpuijs] notifications: bad GetNameOwner reply: {e}");
                None
            }
        },
        Err(e) => {
            eprintln!("[gpuijs] notifications: GetNameOwner failed: {e}");
            None
        }
    }
}

/// One session-bus connection with the signal subscription on it, established *before* any
/// `Notify` goes out over it — and used for both methods and signals. GNOME delivers
/// `NotificationClosed`/`ActionInvoked` only to the unique name that posted the
/// notification, so a second connection listening for signals would miss them all.
/// Capabilities are queried (and thus cached in the caller for this connection's lifetime)
/// after subscribing, still before the first `Notify`; the daemon's unique name is resolved
/// after that query, because a call to the well-known name may auto-activate the daemon.
///
/// The returned daemon sender is resolved once, at establishment. Residual gap: if the
/// daemon restarts while this connection stays up it returns under a new unique name and
/// its signals fail closed (are ignored) until the connection is re-established — the
/// agent re-establishes (and re-resolves) after a stream failure, on the next command.
#[cfg(target_os = "linux")]
async fn establish_connection()
-> zbus::Result<(zbus::Connection, zbus::MessageStream, bool, Option<String>)> {
    use zbus::{MatchRule, MessageStream, message::Type};

    let conn = session_connection().await?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface("org.freedesktop.Notifications")?
        .build();
    let stream = MessageStream::for_match_rule(rule, &conn, Some(64)).await?;
    let body_markup = capabilities_body_markup(&conn).await;
    let daemon_sender = daemon_unique_name(&conn).await;
    Ok((conn, stream, body_markup, daemon_sender))
}

/// Carries out one agent command on `conn` (the connection signals are subscribed on):
/// `Show` posts `Notify` (registering the result, and reporting a displaced tag predecessor
/// as `close` with `replaced`), `Close` dismisses through `CloseNotification`.
#[cfg(target_os = "linux")]
async fn handle_command(
    command: Command,
    conn: &zbus::Connection,
    body_markup: bool,
    registry: &std::sync::Arc<Mutex<Registry>>,
    bridge: &Bridge,
) {
    match command {
        Command::Show {
            req,
            nid,
            spec,
            window,
        } => {
            let replaces_id = registry.lock().unwrap().replaces_id(&spec.tag);
            let shown = conn
                .call_method(
                    Some("org.freedesktop.Notifications"),
                    "/org/freedesktop/Notifications",
                    Some("org.freedesktop.Notifications"),
                    "Notify",
                    &notify_args(&spec, replaces_id, body_markup),
                )
                .await
                .and_then(|reply| reply.body().deserialize::<u32>());
            match shown {
                Ok(native_id) => {
                    let displaced = registry
                        .lock()
                        .unwrap()
                        .register(nid, &spec.tag, native_id, window);
                    if let Some(old) = displaced {
                        bridge.event(
                            HTML,
                            "notification",
                            json!({ "nid": old, "name": "close", "replaced": true }),
                        );
                    }
                    bridge.event(
                        HTML,
                        "notification",
                        json!({ "req": req, "nid": nid, "nativeId": native_id }),
                    );
                }
                Err(e) => reply_error(bridge, req, nid, &format!("{e}")),
            }
        }
        Command::Close { nid } => {
            let native_id = registry.lock().unwrap().remove_js(nid);
            if let Some(native_id) = native_id {
                let _ = conn
                    .call_method(
                        Some("org.freedesktop.Notifications"),
                        "/org/freedesktop/Notifications",
                        Some("org.freedesktop.Notifications"),
                        "CloseNotification",
                        &native_id,
                    )
                    .await;
            }
        }
    }
}

/// Whether `msg` may be trusted as a daemon signal: the bus-stamped sender unique name
/// must be `daemon_sender`, the owner of `org.freedesktop.Notifications` resolved when
/// the connection was established (see `daemon_unique_name`). A missing sender, a
/// foreign sender, or an unresolved daemon (`None`) all fail closed — any local client
/// can emit these signals, but only the bus can stamp the daemon's unique name on one.
#[cfg(target_os = "linux")]
fn is_daemon_sender(msg: &zbus::Message, daemon_sender: Option<&str>) -> bool {
    matches!(
        (daemon_sender, msg.header().sender()),
        (Some(expected), Some(sender)) if sender.as_str() == expected
    )
}

/// One daemon signal: `NotificationClosed` → DOM `close` (with the freedesktop `reason`),
/// `ActionInvoked("default")` → `focus` (the notification's window), then DOM `click`.
/// Signals not from `daemon_sender` are ignored before parsing.
#[cfg(target_os = "linux")]
fn handle_signal(
    msg: &zbus::Message,
    registry: &Mutex<Registry>,
    bridge: &Bridge,
    daemon_sender: Option<&str>,
    focus: impl FnOnce(Option<AnyWindowHandle>),
) {
    if !is_daemon_sender(msg, daemon_sender) {
        return;
    }
    match parse_signal(msg) {
        Some(Signal::Closed { id, reason }) => {
            let nid = registry.lock().unwrap().remove_native(id).map(|(js, _)| js);
            if let Some(nid) = nid {
                bridge.event(
                    HTML,
                    "notification",
                    json!({ "nid": nid, "name": "close", "reason": reason }),
                );
            }
        }
        Some(Signal::ActionInvoked { id, key }) if key == "default" => {
            let (nid, window) = {
                let registry = registry.lock().unwrap();
                (registry.js_for_native(id), registry.window_for_native(id))
            };
            if let Some(nid) = nid {
                focus(window);
                bridge.event(
                    HTML,
                    "notification",
                    json!({ "nid": nid, "name": "click", "action": key }),
                );
            }
        }
        _ => {}
    }
}

/// Starts the dbus agent on first use and returns its sender. One task on gpui's executor,
/// owning one connection: commands (shown/closed, replies) are handled between signal
/// polls, and the connection — with its signal subscription, cached capabilities and the
/// daemon's resolved unique sender name — is established before the first `Notify` and
/// reused for every method and signal after.
/// Signals arriving while a `Notify` is in flight stay queued in the stream and are
/// handled after the registration they refer to. A failed (re)connect fails only the
/// notification that triggered it (an `error` reply); the next command retries.
/// Connections are zbus's own (internal executor), so awaiting them here does not block
/// the driver threads.
#[cfg(target_os = "linux")]
fn agent_sender(cx: &mut App, bridge: &Bridge) -> Sender {
    let mut slot = agent_slot().lock().unwrap();
    if slot.is_none() {
        use futures::StreamExt;

        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Command>();
        let registry = std::sync::Arc::new(Mutex::new(Registry::default()));
        let bridge = bridge.clone();
        cx.spawn(async move |cx| {
            let mut conn: Option<zbus::Connection> = None;
            let mut stream: Option<zbus::MessageStream> = None;
            let mut body_markup = false;
            let mut daemon_sender: Option<String> = None;
            loop {
                if conn.is_none() {
                    // No connection (yet, or the stream ended): the next command triggers
                    // (re)establishment, so a missing bus only fails that notification.
                    let Some(command) = rx.next().await else {
                        break;
                    };
                    match establish_connection().await {
                        Ok((fresh, fresh_stream, markup, fresh_sender)) => {
                            conn = Some(fresh);
                            stream = Some(fresh_stream);
                            body_markup = markup;
                            daemon_sender = fresh_sender;
                            handle_command(
                                command,
                                conn.as_ref().unwrap(),
                                body_markup,
                                &registry,
                                &bridge,
                            )
                            .await;
                        }
                        Err(e) => {
                            eprintln!("[gpuijs] notifications: {e}");
                            if let Command::Show { req, nid, .. } = command {
                                reply_error(&bridge, req, nid, "no session bus for notifications");
                            }
                        }
                    }
                    continue;
                }
                futures::select! {
                    command = rx.next() => {
                        let Some(command) = command else { return };
                        handle_command(
                            command,
                            conn.as_ref().unwrap(),
                            body_markup,
                            &registry,
                            &bridge,
                        )
                        .await;
                    }
                    msg = stream.as_mut().unwrap().next() => {
                        match msg {
                            Some(Ok(msg)) => handle_signal(
                                &msg,
                                &registry,
                                &bridge,
                                daemon_sender.as_deref(),
                                |window| {
                                    let _ = cx.update(|cx| match window {
                                        Some(window) => {
                                            let _ = window.update(
                                                cx,
                                                |_, window: &mut Window, _| {
                                                    window.activate_window();
                                                },
                                            );
                                        }
                                        None => cx.activate(true),
                                    });
                                },
                            ),
                            Some(Err(e)) => {
                                eprintln!("[gpuijs] notifications: signal stream ended: {e}");
                                conn = None;
                                stream = None;
                                daemon_sender = None;
                            }
                            None => {
                                conn = None;
                                stream = None;
                                daemon_sender = None;
                            }
                        }
                    }
                }
            }
        })
        .detach();
        *slot = Some(tx);
    }
    slot.as_ref().unwrap().clone()
}

/// One `Notify` call's arguments: `(app_name, replaces_id, app_icon, summary, body, actions,
/// hints, expire_timeout)`, per the freedesktop Notifications spec. The body is XML-escaped
/// when the daemon advertised `body-markup` (`body_markup`), plain text otherwise.
#[cfg(target_os = "linux")]
fn notify_args(
    spec: &Spec,
    replaces_id: u32,
    body_markup: bool,
) -> (
    String,
    u32,
    String,
    String,
    String,
    Vec<String>,
    HashMap<String, zbus::zvariant::OwnedValue>,
    i32,
) {
    use zbus::zvariant::{OwnedValue, Value};
    let hints = hints(spec.silent)
        .into_iter()
        .map(|(name, value)| {
            (
                name.to_string(),
                OwnedValue::try_from(Value::Bool(value)).expect("a bool hint"),
            )
        })
        .collect();
    (
        spec.app_name.clone(),
        replaces_id,
        spec.icon.clone(),
        spec.title.clone(),
        body_for_daemon(&spec.body, body_markup),
        actions(),
        hints,
        EXPIRE_TIMEOUT,
    )
}

/// A `NotificationClosed` / `ActionInvoked` signal from the daemon.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq)]
enum Signal {
    Closed { id: u32, reason: u32 },
    ActionInvoked { id: u32, key: String },
}

/// Parses one incoming dbus message; `None` for anything that is not one of the two signals
/// (the stream carries the whole interface, and the bus other traffic).
#[cfg(target_os = "linux")]
fn parse_signal(msg: &zbus::Message) -> Option<Signal> {
    match msg.header().member()?.as_str() {
        "NotificationClosed" => {
            let (id, reason): (u32, u32) = msg.body().deserialize().ok()?;
            Some(Signal::Closed { id, reason })
        }
        "ActionInvoked" => {
            let (id, key): (u32, String) = msg.body().deserialize().ok()?;
            Some(Signal::ActionInvoked { id, key })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untagged_notifications_never_replace() {
        let mut registry = Registry::default();
        registry.register(1, "", 10, None);
        registry.register(2, "", 11, None);
        assert_eq!(registry.replaces_id(""), 0);
        assert_eq!(registry.replaces_id("missing"), 0);
    }

    #[test]
    fn a_tag_replaces_the_live_notification_with_it() {
        let mut registry = Registry::default();
        assert_eq!(registry.register(1, "chat", 10, None), None);
        assert_eq!(registry.replaces_id("chat"), 10);

        // The replacement takes the tag over; the first notification is displaced.
        assert_eq!(registry.register(2, "chat", 11, None), Some(1));
        assert_eq!(registry.replaces_id("chat"), 11);
        assert_eq!(registry.js_for_native(10), None);
        assert_eq!(registry.js_for_native(11), Some(2));
    }

    #[gpui::test]
    fn a_same_id_tag_replacement_leaves_no_stale_records(cx: &mut gpui::TestAppContext) {
        use gpui::VisualContext as _;

        let first_window = cx.add_empty_window().window_handle();
        let second_window = cx.add_empty_window().window_handle();
        let mut registry = Registry::default();
        assert_eq!(registry.register(1, "chat", 10, Some(first_window)), None);

        // The daemon reuses the same native id for the tagged replacement: the displaced
        // JS id is still reported, the tag maps to the replacement, and none of the first
        // notification's records survive.
        assert_eq!(
            registry.register(2, "chat", 10, Some(second_window)),
            Some(1)
        );
        assert_eq!(registry.replaces_id("chat"), 10);
        assert_eq!(registry.js_for_native(10), Some(2));
        assert_eq!(
            registry.window_for_native(10).map(|w| w.window_id()),
            Some(second_window.window_id())
        );
        assert!(!registry.by_js.contains_key(&1));
        assert!(!registry.windows.contains_key(&1));

        // Closing the replacement leaves nothing behind — in particular not the first
        // notification's reverse lookup, which would resurface as a stale `remove_js`.
        assert_eq!(registry.remove_js(2), Some(10));
        assert_eq!(registry.remove_js(1), None);
        assert_eq!(registry.js_for_native(10), None);
        assert!(registry.window_for_native(10).is_none());
        assert_eq!(registry.replaces_id("chat"), 0);
        assert_eq!(registry.remove_native(10), None);
        assert!(
            registry.by_native.is_empty()
                && registry.by_js.is_empty()
                && registry.by_tag.is_empty()
                && registry.windows.is_empty()
        );
    }

    #[test]
    fn closing_forgets_the_tag() {
        let mut registry = Registry::default();
        registry.register(1, "chat", 10, None);
        assert_eq!(registry.remove_native(10), Some((1, "chat".into())));
        assert_eq!(registry.replaces_id("chat"), 0);
        assert_eq!(registry.remove_native(10), None);

        registry.register(2, "chat", 11, None);
        assert_eq!(registry.remove_js(2), Some(11));
        assert_eq!(registry.replaces_id("chat"), 0);
        assert_eq!(registry.remove_js(2), None);
    }

    #[test]
    fn the_body_is_escaped_only_when_the_daemon_advertises_body_markup() {
        let markup = ["actions".to_string(), "body-markup".to_string()];
        assert!(has_body_markup(&markup));
        assert!(!has_body_markup(&["actions".to_string()]));
        assert!(!has_body_markup(&[]));

        // `&` first: text that already looks like an entity stays literal after escaping.
        assert_eq!(escape_markup("&lt;<b>"), "&amp;lt;&lt;b&gt;");
        assert_eq!(
            escape_markup("a<b> & \"q\" 'r'"),
            "a&lt;b&gt; &amp; &quot;q&quot; &apos;r&apos;"
        );
        assert_eq!(body_for_daemon("a<b> &", true), "a&lt;b&gt; &amp;");
        assert_eq!(body_for_daemon("a<b> &", false), "a<b> &");
    }

    #[test]
    fn every_notification_offers_the_default_action() {
        assert_eq!(actions(), ["default", ""]);
        assert_eq!(hints(false), Vec::<(&str, bool)>::new());
        assert_eq!(hints(true), [("suppress-sound", true)]);
        assert_eq!(EXPIRE_TIMEOUT, -1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn signals_parse_from_the_dbus_messages_the_daemon_sends() {
        use zbus::Message;
        let closed = Message::signal(
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "NotificationClosed",
        )
        .unwrap()
        .build(&(7u32, 2u32))
        .unwrap();
        assert_eq!(
            parse_signal(&closed),
            Some(Signal::Closed { id: 7, reason: 2 })
        );

        let invoked = Message::signal(
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "ActionInvoked",
        )
        .unwrap()
        .build(&(9u32, "default"))
        .unwrap();
        assert_eq!(
            parse_signal(&invoked),
            Some(Signal::ActionInvoked {
                id: 9,
                key: "default".into()
            })
        );

        let other = Message::signal(
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "SomethingElse",
        )
        .unwrap()
        .build(&(1u32,))
        .unwrap();
        assert_eq!(parse_signal(&other), None);
    }

    /// Only signals whose bus-stamped sender is the daemon owner resolved at
    /// establishment may act: a foreign client's forged `ActionInvoked` must not
    /// focus, its forged `NotificationClosed` must not forget the live notification,
    /// a senderless message is untrusted, and an unresolved daemon (`None`) fails
    /// closed. The daemon's own signals still focus and close.
    #[cfg(target_os = "linux")]
    #[test]
    fn only_signals_from_the_daemons_unique_name_are_accepted() {
        use std::cell::Cell;
        use std::rc::Rc;

        use zbus::Message;

        const DAEMON: &str = ":1.42";
        const ATTACKER: &str = ":1.99";

        fn signal<B>(member: &str, sender: Option<&str>, body: &B) -> Message
        where
            B: serde::ser::Serialize + zbus::zvariant::DynamicType,
        {
            let builder = Message::signal(
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                member,
            )
            .unwrap();
            let builder = match sender {
                Some(sender) => builder.sender(sender).unwrap(),
                None => builder,
            };
            builder.build(body).unwrap()
        }

        let registry = Mutex::new(Registry::default());
        registry.lock().unwrap().register(7, "chat", 10, None);
        let (host_end, _js_end) = crate::ipc::IpcStream::pair().unwrap();
        let bridge = Bridge::new(host_end);
        let focused = Rc::new(Cell::new(false));
        let feed = |msg: &Message, expected: Option<&str>| {
            let focused = focused.clone();
            handle_signal(msg, &registry, &bridge, expected, move |_window| {
                focused.set(true)
            });
        };

        // Forged by another local client: neither click nor close lands.
        feed(
            &signal("ActionInvoked", Some(ATTACKER), &(10u32, "default")),
            Some(DAEMON),
        );
        assert!(!focused.get(), "a foreign ActionInvoked must not focus");
        feed(
            &signal("NotificationClosed", Some(ATTACKER), &(10u32, 2u32)),
            Some(DAEMON),
        );
        assert_eq!(
            registry.lock().unwrap().js_for_native(10),
            Some(7),
            "a foreign NotificationClosed must not forget the notification"
        );

        // No sender at all is equally untrusted.
        feed(
            &signal("NotificationClosed", None, &(10u32, 2u32)),
            Some(DAEMON),
        );
        assert_eq!(registry.lock().unwrap().js_for_native(10), Some(7));

        // The daemon's own signals are processed.
        feed(
            &signal("ActionInvoked", Some(DAEMON), &(10u32, "default")),
            Some(DAEMON),
        );
        assert!(focused.get(), "the daemon's ActionInvoked must focus");

        // But with no resolved daemon owner, even its signals fail closed.
        feed(
            &signal("NotificationClosed", Some(DAEMON), &(10u32, 2u32)),
            None,
        );
        assert_eq!(registry.lock().unwrap().js_for_native(10), Some(7));

        feed(
            &signal("NotificationClosed", Some(DAEMON), &(10u32, 2u32)),
            Some(DAEMON),
        );
        assert_eq!(registry.lock().unwrap().js_for_native(10), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn notify_arguments_follow_the_freedesktop_shape() {
        let spec = Spec {
            app_name: "Fixture".into(),
            title: "Done".into(),
            body: "Build finished".into(),
            icon: "dialog-ok".into(),
            tag: "build".into(),
            silent: true,
        };
        let (app_name, replaces_id, icon, summary, body, actions, hints, expire) =
            notify_args(&spec, 42, false);
        assert_eq!(app_name, "Fixture");
        assert_eq!(replaces_id, 42);
        assert_eq!(icon, "dialog-ok");
        assert_eq!(summary, "Done");
        assert_eq!(body, "Build finished");
        assert_eq!(actions, ["default", ""]);
        assert_eq!(hints.len(), 1);
        let suppressed: bool = hints["suppress-sound"].clone().try_into().unwrap();
        assert!(suppressed);
        assert_eq!(expire, -1);

        let (_, _, _, _, _, _, hints, _) = notify_args(&Spec::default(), 0, false);
        assert!(hints.is_empty());

        // A markup-aware daemon gets the body escaped; a plain one gets it unchanged.
        let spec = Spec {
            body: "a<b> & \"q\"".into(),
            ..Spec::default()
        };
        let (_, _, _, _, body, _, _, _) = notify_args(&spec, 0, true);
        assert_eq!(body, "a&lt;b&gt; &amp; &quot;q&quot;");
        let (_, _, _, _, body, _, _, _) = notify_args(&spec, 0, false);
        assert_eq!(body, "a<b> & \"q\"");
    }
    /// Records what the fake daemon below was sent, for assertions.
    #[cfg(target_os = "linux")]
    struct FakeDaemonState {
        markup: bool,
        caps_queries: u32,
        bodies: Vec<String>,
        senders: Vec<String>,
        next_id: u32,
        /// Whether `Notify` emits its signals itself (the scenario turns this off to
        /// emit forged and genuine signals by hand, in a controlled order).
        emit_on_notify: bool,
    }

    /// A minimal `org.freedesktop.Notifications` daemon: it answers `GetCapabilities`,
    /// records every `Notify` body and its caller's unique name, and — like GNOME —
    /// sends the resulting `ActionInvoked`/`NotificationClosed` signals *only* to that
    /// unique name, from inside the `Notify` call (before its reply).
    #[cfg(target_os = "linux")]
    struct FakeDaemon {
        state: std::sync::Arc<Mutex<FakeDaemonState>>,
    }

    #[cfg(target_os = "linux")]
    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl FakeDaemon {
        fn get_capabilities(&self) -> Vec<String> {
            let state = &mut self.state.lock().unwrap();
            state.caps_queries += 1;
            if state.markup {
                vec!["body-markup".into()]
            } else {
                vec!["actions".into()]
            }
        }

        async fn notify(
            &self,
            #[zbus(connection)] conn: &zbus::Connection,
            #[zbus(header)] header: zbus::message::Header<'_>,
            _app_name: String,
            replaces_id: u32,
            _app_icon: String,
            _summary: String,
            body: String,
            _actions: Vec<String>,
            _hints: HashMap<String, zbus::zvariant::OwnedValue>,
            _expire_timeout: i32,
        ) -> u32 {
            let sender = header.sender().map(|sender| sender.as_str().to_owned());
            let (id, emit_signals) = {
                let mut state = self.state.lock().unwrap();
                state.bodies.push(body);
                if let Some(sender) = &sender {
                    state.senders.push(sender.clone());
                }
                let id = if replaces_id != 0 {
                    replaces_id
                } else {
                    state.next_id += 1;
                    state.next_id
                };
                (id, state.emit_on_notify)
            };
            if emit_signals && let Some(sender) = &sender {
                let _ = conn
                    .emit_signal(
                        Some(sender.as_str()),
                        "/org/freedesktop/Notifications",
                        "org.freedesktop.Notifications",
                        "ActionInvoked",
                        &(id, "default"),
                    )
                    .await;
                let _ = conn
                    .emit_signal(
                        Some(sender.as_str()),
                        "/org/freedesktop/Notifications",
                        "org.freedesktop.Notifications",
                        "NotificationClosed",
                        &(id, 2u32),
                    )
                    .await;
            }
            id
        }
    }

    #[cfg(target_os = "linux")]
    async fn next_directed_signal(stream: &mut zbus::MessageStream) -> zbus::Message {
        use futures::StreamExt;

        let (tx, mut rx) = futures::channel::oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            let _ = tx.send(());
        });
        futures::select! {
            msg = stream.next() => msg.expect("signal stream ended").expect("signal stream error"),
            _ = rx => panic!("timed out waiting for a signal addressed to the notifying connection"),
        }
    }

    /// The agent's own path, against the fake daemon on a private bus: one connection
    /// from `establish_connection` (subscribed before `Notify`, capabilities cached per
    /// connection) carries both the method calls and the signals — which only ever reach
    /// the notifying connection, so a second listening connection would miss them and
    /// time out here. Both daemon kinds (markup / plain) are exercised. Skipped when no
    /// `dbus-daemon` is available to run a private bus.
    #[cfg(target_os = "linux")]
    #[test]
    fn signals_reach_only_the_connection_that_posted_the_notification() {
        let Ok(bus) = std::process::Command::new("dbus-daemon")
            .args(["--session", "--fork", "--print-address=1", "--print-pid=1"])
            .output()
        else {
            return;
        };
        if !bus.status.success() {
            return;
        }
        let text = String::from_utf8_lossy(&bus.stdout);
        let mut lines = text.lines();
        let (Some(address), Some(pid)) = (lines.next(), lines.next()) else {
            return;
        };
        let (address, pid) = (address.trim().to_string(), pid.trim().to_string());
        let previous = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
        // SAFETY: this test is the only one reading the session-bus address, and the
        // previous value is restored below before it returns.
        unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address) };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            zbus::block_on(fake_daemon_scenario())
        }));
        unsafe {
            match &previous {
                Some(value) => std::env::set_var("DBUS_SESSION_BUS_ADDRESS", value),
                None => std::env::remove_var("DBUS_SESSION_BUS_ADDRESS"),
            }
        }
        let _ = std::process::Command::new("kill").arg(&pid).status();
        if let Err(error) = result {
            std::panic::resume_unwind(error);
        }
        result.unwrap().expect("fake daemon scenario");
    }

    #[cfg(target_os = "linux")]
    async fn fake_daemon_scenario() -> zbus::Result<()> {
        use std::cell::Cell;
        use std::rc::Rc;

        let state = std::sync::Arc::new(Mutex::new(FakeDaemonState {
            markup: false,
            caps_queries: 0,
            bodies: Vec::new(),
            senders: Vec::new(),
            next_id: 0,
            emit_on_notify: true,
        }));
        let daemon_conn = zbus::conn::Builder::session()?
            .name("org.freedesktop.Notifications")?
            .serve_at(
                "/org/freedesktop/Notifications",
                FakeDaemon {
                    state: state.clone(),
                },
            )?
            .build()
            .await?;

        for markup in [true, false] {
            {
                let mut state = state.lock().unwrap();
                state.markup = markup;
                state.caps_queries = 0;
                state.bodies.clear();
                state.senders.clear();
                state.emit_on_notify = true;
            }
            // Exactly what the agent does: establish (subscribe + capabilities) first,
            // then send commands on that same connection.
            let (conn, mut stream, advertised, daemon_sender) = establish_connection().await?;
            assert_eq!(advertised, markup);
            assert_eq!(
                daemon_sender.as_deref(),
                daemon_conn.unique_name().map(|name| name.as_str()),
                "establishment resolves the fake daemon's own unique name"
            );
            let registry = std::sync::Arc::new(Mutex::new(Registry::default()));
            let (host_end, _js_end) = crate::ipc::IpcStream::pair()?;
            let bridge = Bridge::new(host_end);
            let focused = Rc::new(Cell::new(false));
            handle_command(
                Command::Show {
                    req: 1,
                    nid: 7,
                    spec: Spec {
                        title: "T".into(),
                        body: "a<b> & \"q\"".into(),
                        tag: "chat".into(),
                        ..Default::default()
                    },
                    window: None,
                },
                &conn,
                advertised,
                &registry,
                &bridge,
            )
            .await;
            let native_id = {
                let state = state.lock().unwrap();
                assert_eq!(
                    state.caps_queries, 1,
                    "capabilities queried once per connection"
                );
                assert_eq!(
                    state.bodies,
                    [if markup {
                        "a&lt;b&gt; &amp; &quot;q&quot;"
                    } else {
                        "a<b> & \"q\""
                    }]
                );
                assert_eq!(
                    state.senders,
                    [conn.unique_name().expect("session name").as_str()]
                );
                state.next_id
            };
            assert_eq!(registry.lock().unwrap().js_for_native(native_id), Some(7));

            // Both signals were emitted inside Notify — before its reply, hence before
            // registration — addressed only to this connection and queued in its
            // stream; draining them now still resolves through the registry.
            for _ in 0..2 {
                let msg = next_directed_signal(&mut stream).await;
                assert_eq!(
                    msg.header().sender().map(|sender| sender.as_str()),
                    daemon_sender.as_deref(),
                    "the Notify-emitted signals carry the daemon's unique name"
                );
                let focused = focused.clone();
                handle_signal(
                    &msg,
                    &registry,
                    &bridge,
                    daemon_sender.as_deref(),
                    move |_w| focused.set(true),
                );
            }
            assert!(focused.get(), "the default action focused a window");
            {
                let registry = registry.lock().unwrap();
                assert_eq!(registry.js_for_native(native_id), None);
                assert_eq!(registry.replaces_id("chat"), 0);
            }

            // Sender authentication, end to end on the private bus: a foreign client
            // (its own connection, no well-known name) forges both signals for a live
            // notification — the bus stamps the attacker's unique name on them and the
            // handler must ignore them — then the daemon's own connection emits the
            // same signals and they must be processed.
            state.lock().unwrap().emit_on_notify = false;
            let attacker = zbus::conn::Builder::session()?.build().await?;
            let agent_name = conn
                .unique_name()
                .expect("session name")
                .as_str()
                .to_owned();
            handle_command(
                Command::Show {
                    req: 2,
                    nid: 8,
                    spec: Spec {
                        title: "T2".into(),
                        body: "second".into(),
                        tag: "chat".into(),
                        ..Default::default()
                    },
                    window: None,
                },
                &conn,
                advertised,
                &registry,
                &bridge,
            )
            .await;
            let forged_native = state.lock().unwrap().next_id;
            assert_eq!(
                registry.lock().unwrap().js_for_native(forged_native),
                Some(8)
            );
            let attacker_name = attacker
                .unique_name()
                .expect("session name")
                .as_str()
                .to_owned();
            let focused = Rc::new(Cell::new(false));
            attacker
                .emit_signal(
                    Some(agent_name.as_str()),
                    "/org/freedesktop/Notifications",
                    "org.freedesktop.Notifications",
                    "ActionInvoked",
                    &(forged_native, "default"),
                )
                .await?;
            attacker
                .emit_signal(
                    Some(agent_name.as_str()),
                    "/org/freedesktop/Notifications",
                    "org.freedesktop.Notifications",
                    "NotificationClosed",
                    &(forged_native, 2u32),
                )
                .await?;
            for _ in 0..2 {
                let msg = next_directed_signal(&mut stream).await;
                assert_eq!(
                    msg.header().sender().map(|sender| sender.as_str()),
                    Some(attacker_name.as_str()),
                    "the forged signals carry the attacker's unique name"
                );
                let focused_cell = focused.clone();
                handle_signal(
                    &msg,
                    &registry,
                    &bridge,
                    daemon_sender.as_deref(),
                    move |_window| focused_cell.set(true),
                );
            }
            assert!(!focused.get(), "a forged ActionInvoked must not focus");
            assert_eq!(
                registry.lock().unwrap().js_for_native(forged_native),
                Some(8),
                "a forged NotificationClosed must not forget the notification"
            );

            daemon_conn
                .emit_signal(
                    Some(agent_name.as_str()),
                    "/org/freedesktop/Notifications",
                    "org.freedesktop.Notifications",
                    "ActionInvoked",
                    &(forged_native, "default"),
                )
                .await?;
            daemon_conn
                .emit_signal(
                    Some(agent_name.as_str()),
                    "/org/freedesktop/Notifications",
                    "org.freedesktop.Notifications",
                    "NotificationClosed",
                    &(forged_native, 2u32),
                )
                .await?;
            for _ in 0..2 {
                let msg = next_directed_signal(&mut stream).await;
                assert_eq!(
                    msg.header().sender().map(|sender| sender.as_str()),
                    daemon_sender.as_deref(),
                    "the genuine signals carry the daemon's unique name"
                );
                let focused_cell = focused.clone();
                handle_signal(
                    &msg,
                    &registry,
                    &bridge,
                    daemon_sender.as_deref(),
                    move |_window| focused_cell.set(true),
                );
            }
            assert!(focused.get(), "the daemon's ActionInvoked must focus");
            let registry = registry.lock().unwrap();
            assert_eq!(registry.js_for_native(forged_native), None);
            assert_eq!(registry.replaces_id("chat"), 0);
        }
        Ok(())
    }
}
