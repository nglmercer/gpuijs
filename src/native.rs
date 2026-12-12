//! The app's native shell, driven from JS with Electron's API (`js/src/native/native.ts`): the window's
//! options, the application, dock and context menus, window and app operations, and dialogs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use base64::Engine as _;
use gpui::{
    Action, AnyWindowHandle, App, Bounds, ClipboardEntry, ClipboardItem, ClipboardString,
    DummyKeyboardMapper, Image, ImageFormat, KeyBinding, Keystroke, Menu, MenuItem,
    NewPathPromptOptions, OsAction, PathPromptOptions, PromptButton, PromptLevel, SystemMenuType,
    TitlebarOptions, Window, WindowBounds, WindowOptions, point, px, size,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::input;
use crate::render::Bridge;
use crate::tree::HTML;

/// `new Window(options)`: what the window opens with, in Electron's names.
#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct WindowSpec {
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub min_width: Option<f32>,
    pub min_height: Option<f32>,
    pub title: Option<String>,
    pub resizable: Option<bool>,
    pub minimizable: Option<bool>,
    /// `hidden` / `hiddenInset`: no title bar, the content under the traffic lights.
    pub title_bar_style: Option<String>,
    pub traffic_light_position: Option<Xy>,
}

#[derive(Deserialize, Clone, Copy, Debug)]
pub struct Xy {
    pub x: f32,
    pub y: f32,
}

impl WindowSpec {
    /// `title` when the options name none (a packaged app's name); `fixed_size` wins over theirs.
    pub fn options(
        &self,
        title: Option<String>,
        fixed_size: Option<(f32, f32)>,
        cx: &App,
    ) -> WindowOptions {
        let (width, height) =
            fixed_size.unwrap_or((self.width.unwrap_or(1024.), self.height.unwrap_or(768.)));
        let style = self.title_bar_style.as_deref();
        // shortcut: `hiddenInset` only moves the traffic lights in; Electron also deepens the bar.
        let inset = (style == Some("hiddenInset")).then(|| point(px(20.), px(20.)));
        let min = (self.min_width.is_some() || self.min_height.is_some()).then(|| {
            size(
                px(self.min_width.unwrap_or(0.)),
                px(self.min_height.unwrap_or(0.)),
            )
        });
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(width), px(height)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: self.title.clone().or(title).map(Into::into),
                appears_transparent: matches!(style, Some("hidden" | "hiddenInset")),
                traffic_light_position: self
                    .traffic_light_position
                    .map(|p| point(px(p.x), px(p.y)))
                    .or(inset),
            }),
            is_resizable: self.resizable.unwrap_or(true),
            is_minimizable: self.minimizable.unwrap_or(true),
            window_min_size: min,
            ..Default::default()
        }
    }
}

/// A menu item as JS sends it: Electron's `MenuItem`, with menu roles already expanded.
#[derive(Clone, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: u64,
    pub label: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub role: Option<String>,
    pub accelerator: Option<String>,
    pub checked: bool,
    pub enabled: bool,
    #[serde(default)]
    pub submenu: Vec<Item>,
}

/// What JS asks of the shell.
#[derive(Deserialize, Debug)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Call {
    /// `Menu.setApplicationMenu`: the menu bar's menus.
    Menu { items: Vec<Item> },
    /// `app.dock.setMenu`.
    Dockmenu { items: Vec<Item> },
    /// The latest tray state, or null to remove the icon.
    Tray { tray: u64, state: Option<crate::tray::Spec> },
    /// `menu.popup()`: a context menu at `x`/`y` or the pointer; `menu-closed` answers once it closes.
    Popup {
        req: u64,
        items: Vec<Item>,
        x: Option<f64>,
        y: Option<f64>,
    },
    /// A `Window` method: `setTitle`, `minimize`, `maximize`...
    Win {
        op: String,
        #[serde(default)]
        arg: Value,
    },
    /// An `app` method: `quit`, `hide`, `show`...
    App {
        op: String,
        #[serde(default)]
        arg: Value,
    },
    /// `dialog.showOpenDialog` (`open`), `showSaveDialog` (`save`) or `showMessageBox` (`message`);
    /// `dialog` answers with `req`.
    Dialog {
        req: u64,
        kind: String,
        #[serde(default)]
        options: Value,
    },
    /// `new Notification(title, options)` (`show`, answered with `req`) or `close()`
    /// (`close`, fire-and-forget). See `notify`.
    Notification {
        #[serde(default)]
        req: Option<u64>,
        op: String,
        #[serde(default)]
        nid: u64,
        #[serde(default)]
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        icon: String,
        #[serde(default)]
        tag: String,
        #[serde(default)]
        silent: bool,
        #[serde(default, rename = "appName")]
        app_name: String,
    },
    /// `app.setAsDefaultProtocolClient(scheme, path?, args?)` (`register`);
    /// `protocol` answers with `req` and `ok`, or an `error`. See `deeplink`.
    Protocol {
        req: u64,
        op: String,
        #[serde(default)]
        scheme: String,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default, rename = "appName")]
        app_name: String,
    },
    /// `app.requestSingleInstanceLock`: `single-instance` answers with `req` and `ok`,
    /// or an `error`. A failing second launch has already forwarded `args` when possible.
    SingleInstance {
        req: u64,
        #[serde(default)]
        key: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        cwd: String,
    },
    /// `navigator.clipboard.writeText` (`write`, with `text`) or `readText` (`read`);
    /// `clipboard` answers with `req` and the text read, or an `error`.
    Clipboard {
        req: u64,
        op: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default, rename = "imageType")]
        image_type: Option<String>,
        #[serde(default)]
        image: Option<String>,
    },
}

/// A menu item JS made: JS runs its `click`.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = gpuijs, no_json)]
pub struct MenuClick {
    pub id: u64,
}

/// An Electron `role` the host carries out (`quit`, `minimize`...).
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = gpuijs, no_json)]
pub struct MenuRole {
    pub role: String,
}

const HOST_ROLES: [&str; 9] = [
    "quit",
    "hide",
    "hideOthers",
    "unhide",
    "front",
    "minimize",
    "zoom",
    "close",
    "togglefullscreen",
];

/// Menu actions go back to JS (clicks) or are done here (roles). Window roles act on the active
/// window, falling back to the first one still open.
pub fn init(bridge: &Bridge, cx: &mut App) {
    let bridge = bridge.clone();
    // Linux displays the fallback menu in the page. Only accelerator dispatch
    // reaches this action there, so clicks and key presses stay distinguishable.
    cx.on_action(move |a: &MenuClick, _| {
        bridge.event(HTML, "menu", json!({
            "item": a.id,
            "triggeredByAccelerator": cfg!(target_os = "linux"),
        }))
    });
    cx.on_action(move |a: &MenuRole, cx| {
        let window = cx.active_window().or_else(|| cx.windows().first().copied());
        match a.role.as_str() {
            "quit" => cx.quit(),
            "hide" => cx.hide(),
            "hideOthers" => cx.hide_other_apps(),
            "unhide" => cx.unhide_other_apps(),
            "front" => cx.activate(true),
            "close" if let Some(window) = window.and_then(|w| w.downcast::<crate::Root>()) => {
                let _ = window.update(cx, |root, window, _| root.window_event("close-request", window));
            }
            "zoom" if let Some(window) = window => window_op(window, "zoom", &Value::Null, cx),
            "togglefullscreen" if let Some(window) = window => {
                window_op(window, "toggleFullScreen", &Value::Null, cx)
            }
            op if let Some(window) = window => window_op(window, op, &Value::Null, cx),
            _ => {}
        }
    });
}

/// JS bounce ids to the request ids AppKit returned.
fn attention_requests() -> &'static Mutex<HashMap<u64, usize>> {
    static REQUESTS: OnceLock<Mutex<HashMap<u64, usize>>> = OnceLock::new();
    REQUESTS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn handle(call: Call, window: Option<AnyWindowHandle>, bridge: &Bridge, cx: &mut App) {
    match call {
        Call::Menu { items } => {
            let mut keys = Vec::new();
            let menus = items
                .iter()
                .filter_map(|item| match menu_item(item, &mut keys) {
                    MenuItem::Submenu(menu) => Some(menu),
                    _ => None, // Electron's menu bar shows submenus only.
                })
                .collect();
            // The new menu's accelerators replace the old one's.
            cx.clear_key_bindings();
            cx.bind_keys(input::bindings());
            cx.bind_keys(input::range_bindings());
            cx.bind_keys(keys);
            cx.set_menus(menus);
        }
        Call::Dockmenu { items } => cx.set_dock_menu(menu_items(&items, &mut Vec::new())),
        Call::Tray { tray, state } => crate::tray::update(tray, state, bridge, cx),
        Call::Popup { req, items, x, y } => {
            // Electron's popup x/y are content coordinates in the target window; gpui's menu
            // takes screen coordinates. `bounds` is the outer frame, so add its titlebar height.
            let at = x.zip(y).and_then(|(x, y)| {
                window.and_then(|window| {
                    window
                        .update(cx, |_, window, _| {
                            let bounds = window.bounds();
                            let titlebar = f32::from(bounds.size.height)
                                - f32::from(window.viewport_size().height);
                            (
                                f32::from(bounds.origin.x) as f64 + x,
                                (f32::from(bounds.origin.y) + titlebar.max(0.)) as f64 + y,
                            )
                        })
                        .ok()
                })
            });
            let closed = cx.popup_menu(menu_items(&items, &mut Vec::new()), at);
            let bridge = bridge.clone();
            cx.spawn(async move |_| {
                closed.await;
                bridge.event(HTML, "menu-closed", json!({ "req": req }));
            })
            .detach();
        }
        Call::Win { op, arg } => {
            if let Some(window) = window {
                window_op(window, &op, &arg, cx);
            }
        }
        Call::App { op, arg } => match op.as_str() {
            "quit" => cx.quit(),
            "hide" => cx.hide(),
            "show" | "focus" => cx.activate(true),
            "setDockBadge" => {
                let badge = arg.as_str().filter(|badge| !badge.is_empty());
                cx.set_dock_badge(badge);
            }
            "dockBounce" => {
                let critical = arg["type"].as_str() == Some("critical");
                let native = cx.request_user_attention(critical);
                if let Some(js) = arg["id"].as_u64() {
                    attention_requests().lock().unwrap().insert(js, native);
                }
            }
            "cancelDockBounce" => {
                if let Some(request) = arg
                    .as_u64()
                    .and_then(|js| attention_requests().lock().unwrap().remove(&js))
                {
                    cx.cancel_user_attention(request);
                }
            }
            // The app name is fixed in the bundle; JS still uses it for later menu labels.
            "setName" => {}
            _ => eprintln!("[gpuijs] unknown app call: {op} (arg {arg})"),
        },
        Call::Dialog { req, kind, options } => {
            dialog(req, &kind, &options, window, bridge, cx);
        }
        Call::Notification {
            req,
            op,
            nid,
            title,
            body,
            icon,
            tag,
            silent,
            app_name,
        } => match op.as_str() {
            "show" => crate::notify::show(
                req.unwrap_or(0),
                nid,
                crate::notify::Spec {
                    app_name: if app_name.is_empty() {
                        "gpuijs".into()
                    } else {
                        app_name
                    },
                    title,
                    body,
                    icon,
                    tag,
                    silent,
                },
                window,
                bridge,
                cx,
            ),
            "close" => crate::notify::close(nid),
            _ => eprintln!("[gpuijs] unknown notification call: {op}"),
        },
        Call::SingleInstance { req, key, args, cwd } => {
            let (ok, error) = match crate::single_instance::request(&key, args, cwd, bridge, cx) {
                Ok(ok) => (ok, None),
                Err(error) => (false, Some(error)),
            };
            let mut result = json!({ "req": req, "ok": ok });
            if let Some(error) = error {
                result["error"] = json!(error);
            }
            bridge.event(HTML, "single-instance", result);
        }
        Call::Clipboard { req, op, text, image_type, image } => {
            clipboard(req, &op, text, image_type, image, bridge, cx)
        }
        Call::Protocol {
            req,
            op,
            scheme,
            path,
            args,
            app_name,
        } => protocol(req, &op, &scheme, path.as_deref(), &args, &app_name, bridge, cx),
    }
}

/// `app.setAsDefaultProtocolClient`: registration is the host's job (it knows
/// the executable to put in a desktop entry), answered as `protocol` with `ok`.
/// Linux writes the entry and calls `xdg-mime` (`deeplink::register`); macOS
/// asks LaunchServices through gpui's `register_url_scheme`, which needs a
/// bundled, installed app on macOS 12+ and reports failure honestly otherwise.
/// The branches are `cfg!`, not `#[cfg]`, so the macOS call typechecks in
/// Linux builds too (CI builds macOS; this text was checked against vendored
/// gpui's `App::register_url_scheme`).
fn protocol(
    req: u64,
    op: &str,
    scheme: &str,
    path: Option<&str>,
    args: &[String],
    app_name: &str,
    bridge: &Bridge,
    cx: &mut App,
) {
    let reply = |ok: bool, error: Option<String>| {
        let mut result = json!({ "req": req, "ok": ok });
        if let Some(error) = error {
            result["error"] = json!(error);
        }
        bridge.event(HTML, "protocol", result);
    };
    if op != "register" {
        reply(false, Some(format!("unknown protocol op: {op}")));
        return;
    }
    let Some(scheme) = crate::deeplink::normalized_scheme(scheme) else {
        reply(false, Some(format!("invalid protocol scheme: {scheme:?}")));
        return;
    };
    if cfg!(any(target_os = "linux", target_os = "windows")) {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match crate::deeplink::register(&scheme, app_name, path, &args) {
            Ok(()) => reply(true, None),
            Err(error) => reply(false, Some(error)),
        }
    } else if cfg!(target_os = "macos") {
        // Electron's `path`/`args` have no gpui equivalent: LaunchServices
        // registers this bundle itself. The reply comes back when it answers.
        let registering = cx.register_url_scheme(&scheme);
        let bridge = bridge.clone();
        cx.spawn(async move |_| {
            let (ok, error) = match registering.await {
                Ok(()) => (true, None),
                Err(e) => (false, Some(format!("{e}"))),
            };
            let mut result = json!({ "req": req, "ok": ok });
            if let Some(error) = error {
                result["error"] = json!(error);
            }
            bridge.event(HTML, "protocol", result);
        })
        .detach();
    } else {
        reply(
            false,
            Some("protocol registration is not supported on this platform".into()),
        );
    }
}

/// The host answer to a clipboard write: success only when the write was actually
/// handed to the OS (a Wayland write with no focused window/serial is dropped by
/// the platform and must not report false success), so JS rejects `NotAllowedError`.
fn clipboard_write_result(written: bool) -> Value {
    if written {
        json!({})
    } else {
        json!({ "error": "writing to the clipboard failed" })
    }
}

/// Builds the clipboard item for a browser-style write. An image representation is
/// base64 on the socket; its MIME type selects the GPUI image format. When text is
/// present too both representations ride in the same item, which Windows publishes
/// as simultaneous clipboard formats.
fn clipboard_write_item(
    text: Option<String>,
    image_type: Option<String>,
    image: Option<String>,
) -> Result<ClipboardItem, String> {
    let Some(image) = image else {
        return Ok(ClipboardItem::new_string(text.unwrap_or_default()));
    };
    let image_type = image_type.as_deref().unwrap_or("image/png");
    let format = ImageFormat::from_mime_type(image_type)
        .ok_or_else(|| format!("unsupported clipboard image type: {image_type}"))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image)
        .map_err(|error| format!("invalid clipboard image data: {error}"))?;
    if bytes.is_empty() {
        return Err("empty clipboard image data".into());
    }
    let mut item = ClipboardItem::new_image(&Image::from_bytes(format, bytes));
    if let Some(text) = text {
        item = item.with_entry(ClipboardEntry::String(ClipboardString::new(text)));
    }
    Ok(item)
}

fn clipboard_read_result(item: Option<ClipboardItem>) -> Value {
    let mut result = json!({ "text": null });
    let Some(item) = item else {
        return result;
    };
    if let Some(text) = item.text() {
        result["text"] = json!(text);
    }
    let mut images = item.entries().iter().filter_map(|entry| match entry {
        ClipboardEntry::Image(image) => Some(image),
        ClipboardEntry::String(_) => None,
    });
    let image = images
        .clone()
        .find(|image| image.format == ImageFormat::Png)
        .or_else(|| images.next());
    if let Some(image) = image {
        result["imageType"] = json!(image.format.mime_type());
        result["image"] = json!(base64::engine::general_purpose::STANDARD.encode(image.bytes()));
    }
    result
}

/// `navigator.clipboard`: the same gpui clipboard the editing path uses (`src/input/`).
/// A read with no text on the clipboard answers `null`, which JS reads as `""`.
fn clipboard(
    req: u64,
    op: &str,
    text: Option<String>,
    image_type: Option<String>,
    image: Option<String>,
    bridge: &Bridge,
    cx: &mut App,
) {
    let result = match op {
        "write" => match clipboard_write_item(text, image_type, image) {
            Ok(item) => clipboard_write_result(cx.write_to_clipboard(item)),
            Err(error) => json!({ "error": error }),
        },
        "read" => clipboard_read_result(cx.read_from_clipboard()),
        other => json!({ "error": format!("unknown clipboard op: {other}") }),
    };
    let mut result = result;
    result["req"] = json!(req);
    bridge.event(HTML, "clipboard", result);
}

/// The window's state, which JS's `Window` reports from (`isMaximized()`, `getBounds()`...) and
/// derives events from (`maximize`, `enter-full-screen`...).
pub fn window_state(name: &str, window: &Window) -> Value {
    let b = window.bounds();
    let mut state = json!({
        "name": name,
        "focused": window.is_window_active(),
        "maximized": window.is_maximized(),
        "minimized": window.is_minimized(),
        "fullScreen": window.is_fullscreen(),
        "bounds": {
            "x": f32::from(b.origin.x),
            "y": f32::from(b.origin.y),
            "width": f32::from(b.size.width),
            "height": f32::from(b.size.height),
        },
    });
    // gpuijs patch: shown (not withdrawn), where the platform tracks it —
    // a minimized or covered window is still shown. Absent where it does
    // not, and JS keeps its optimistic `show()`/`hide()` tracking there.
    if let Some(shown) = window.is_window_shown() {
        state["visible"] = json!(shown);
    }
    state
}

fn window_op(window: AnyWindowHandle, op: &str, arg: &Value, cx: &mut App) {
    let _ = window.update(cx, |_, window, _| match op {
        "setTitle" => window.set_window_title(arg.as_str().unwrap_or_default()),
        "minimize" => window.minimize_window(),
        "restore" => window.unminimize_window(),
        "zoom" => window.zoom_window(),
        "maximize" if !window.is_maximized() => window.zoom_window(),
        "unmaximize" if window.is_maximized() => window.zoom_window(),
        "toggleFullScreen" => window.toggle_fullscreen(),
        "setFullScreen" if arg.as_bool() != Some(window.is_fullscreen()) => {
            window.toggle_fullscreen()
        }
        "close" => window.remove_window(),
        "focus" | "show" => window.activate_window(),
        "hide" => window.hide_window(),
        "setSize" => {
            if let (Some(w), Some(h)) = (arg[0].as_f64(), arg[1].as_f64()) {
                window.resize(size(px(w as f32), px(h as f32)));
            }
        }
        "setBounds" => {
            if let (Some(x), Some(y)) = (arg["x"].as_f64(), arg["y"].as_f64()) {
                window.move_window(point(px(x as f32), px(y as f32)));
            }
            if let (Some(w), Some(h)) = (arg["width"].as_f64(), arg["height"].as_f64()) {
                if w > 0. && h > 0. {
                    window.resize(size(px(w as f32), px(h as f32)));
                }
            }
        }
        "setPosition" => {
            if let (Some(x), Some(y)) = (arg[0].as_f64(), arg[1].as_f64()) {
                window.move_window(point(px(x as f32), px(y as f32)));
            }
        }
        "setAlwaysOnTop" => window.set_always_on_top(arg.as_bool().unwrap_or(false)),
        "maximize" | "unmaximize" | "setFullScreen" => {}
        _ => eprintln!("[gpuijs] unknown window call: {op}"),
    });
}

fn menu_items(items: &[Item], keys: &mut Vec<KeyBinding>) -> Vec<MenuItem> {
    items.iter().map(|item| menu_item(item, keys)).collect()
}

/// One item, its accelerator added to `keys`.
fn menu_item(item: &Item, keys: &mut Vec<KeyBinding>) -> MenuItem {
    let label = item.label.clone();
    match (item.kind.as_str(), item.role.as_deref()) {
        ("separator", _) => return MenuItem::separator(),
        (_, Some("services")) => return MenuItem::os_submenu(label, SystemMenuType::Services),
        ("submenu", _) => {
            let mut disabled_keys = Vec::new();
            return MenuItem::submenu(Menu {
                name: label.into(),
                items: menu_items(&item.submenu, if item.enabled { keys } else { &mut disabled_keys }),
            });
        }
        _ => {}
    }
    let key = item.accelerator.as_deref().filter(|_| item.enabled).and_then(keystroke);
    // Win32 menus display the shortcut after a tab. GPUI handles dispatch.
    #[cfg(windows)]
    let label = match item.accelerator.as_deref() {
        Some(shortcut) if keystroke(shortcut).is_some() => {
            let shortcut = shortcut.replace("CmdOrCtrl", "Ctrl").replace("CommandOrControl", "Ctrl");
            format!("{label}\t{shortcut}")
        }
        _ => label,
    };
    let mut bind = |action: &dyn Action| {
        if let Some(key) = &key {
            // `key` parsed already, so loading it can't fail.
            let binding = KeyBinding::load(
                key,
                action.boxed_clone(),
                None,
                false,
                None,
                &DummyKeyboardMapper,
            );
            keys.extend(binding.ok());
        }
    };
    // Text editing goes through the text inputs' own actions, which carry their own keys.
    let made = match item.role.as_deref() {
        Some("cut") => MenuItem::os_action(label, input::Cut, OsAction::Cut),
        Some("copy") => MenuItem::os_action(label, input::Copy, OsAction::Copy),
        Some("paste") => MenuItem::os_action(label, input::Paste, OsAction::Paste),
        Some("selectAll") => MenuItem::os_action(label, input::SelectAll, OsAction::SelectAll),
        Some("about") => MenuItem::os_action(label, MenuClick { id: item.id }, OsAction::About),
        Some(role) if HOST_ROLES.contains(&role) => {
            let action = MenuRole {
                role: role.to_owned(),
            };
            bind(&action);
            MenuItem::action(label, action)
        }
        _ => {
            let action = MenuClick { id: item.id };
            bind(&action);
            MenuItem::action(label, action)
        }
    };
    made.checked(item.checked).disabled(!item.enabled)
}

/// An Electron accelerator (`CmdOrCtrl+Shift+S`) as a platform-specific gpui keystroke, or `None`
/// for one gpui can't bind.
pub fn keystroke(accelerator: &str) -> Option<String> {
    let parts: Vec<&str> = accelerator.split('+').collect();
    let (key, modifiers) = parts.split_last()?;
    let mut out = Vec::new();
    for m in modifiers {
        out.push(match m.trim().to_ascii_lowercase().as_str() {
            "commandorcontrol" | "cmdorctrl" => if cfg!(target_os = "macos") { "cmd" } else { "ctrl" },
            "command" | "cmd" | "super" | "meta" => "cmd",
            "control" | "ctrl" => "ctrl",
            "alt" | "option" | "altgr" => "alt",
            "shift" => "shift",
            _ => return None,
        });
    }
    let key = key.trim().to_ascii_lowercase();
    let key = match key.as_str() {
        "return" | "enter" => "enter",
        "esc" | "escape" => "escape",
        "plus" => "+",
        "space" => "space",
        "tab" | "backspace" | "delete" | "up" | "down" | "left" | "right" | "home" | "end"
        | "pageup" | "pagedown" => key.as_str(),
        f if f.starts_with('f') && f[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) => f,
        k if k.chars().count() == 1 => k,
        _ => return None,
    };
    out.push(key);
    let keystroke = out.join("-");
    Keystroke::parse(&keystroke).ok()?;
    Some(keystroke)
}

/// Electron's open-dialog `defaultPath` as the folder its panel opens in: the path itself when
/// it names an existing directory, else its parent (a file path), else the working directory
/// for a bare file name; `None` when no non-empty `defaultPath` was given.
fn dialog_initial_directory(options: &Value) -> Option<PathBuf> {
    let default = options["defaultPath"].as_str().filter(|p| !p.is_empty())?;
    let path = Path::new(default);
    if path.is_dir() {
        return Some(path.to_path_buf());
    }
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => Some(parent.to_path_buf()),
        _ => std::env::current_dir().ok(),
    }
}

/// Where a save panel starts: `defaultPath` split into folder and suggested file name. A bare
/// name (or `defaultPath` naming none) starts in `home`, as Electron's does.
fn dialog_save_target(options: &Value, home: &Path) -> (PathBuf, Option<PathBuf>) {
    let default = options["defaultPath"]
        .as_str()
        .map(PathBuf::from)
        .unwrap_or_default();
    let name = default.file_name().map(PathBuf::from);
    match default.parent() {
        Some(dir) if dir != Path::new("") => (dir.to_owned(), name),
        _ => (home.to_owned(), name),
    }
}

/// A selected path that is not valid UTF-8 cannot be represented in the JSON reply (a JSON
/// string), as in Electron, whose paths are UTF-8 strings too. It must never be answered with a
/// lossy conversion: that silently names a different path than the one picked, and a caller opening
/// or overwriting it would act on a file the user did not select.
const NON_UTF8_PATH_ERROR: &str =
    "selected path is not valid UTF-8 and cannot be represented in the dialog result";

fn dialog_open_result(result: Result<Option<Vec<PathBuf>>, String>) -> Value {
    match result {
        Ok(Some(paths)) => {
            let mut file_paths = Vec::with_capacity(paths.len());
            for path in &paths {
                match path.to_str() {
                    Some(path) => file_paths.push(path.to_owned()),
                    None => {
                        return json!({
                            "canceled": true,
                            "filePaths": [],
                            "error": NON_UTF8_PATH_ERROR,
                        });
                    }
                }
            }
            json!({ "canceled": false, "filePaths": file_paths })
        }
        Ok(None) => json!({ "canceled": true, "filePaths": [] }),
        Err(error) => json!({ "canceled": true, "filePaths": [], "error": error }),
    }
}

fn dialog_save_result(result: Result<Option<PathBuf>, String>) -> Value {
    match result {
        Ok(Some(path)) => match path.to_str() {
            Some(path) => json!({ "canceled": false, "filePath": path }),
            None => json!({ "canceled": true, "filePath": "", "error": NON_UTF8_PATH_ERROR }),
        },
        Ok(None) => json!({ "canceled": true, "filePath": "" }),
        Err(error) => json!({ "canceled": true, "filePath": "", "error": error }),
    }
}

/// Electron's message-box `type` as a gpui prompt level (`question`/`none` are `info`: gpui
/// has no question styling).
fn dialog_prompt_level(options: &Value) -> PromptLevel {
    match options["type"].as_str() {
        Some("warning") => PromptLevel::Warning,
        Some("error") => PromptLevel::Critical,
        _ => PromptLevel::Info,
    }
}

/// Electron's message-box `buttons` (string labels), defaulting to `["OK"]`.
fn dialog_button_labels(options: &Value) -> Vec<String> {
    let mut labels: Vec<String> = options["buttons"]
        .as_array()
        .map(|bs| {
            bs.iter()
                .filter_map(|b| b.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if labels.is_empty() {
        labels.push("OK".into());
    }
    labels
}

/// An Electron button index (`defaultId`/`cancelId`) naming one of `len` buttons.
fn dialog_index(value: &Value, len: usize) -> Option<usize> {
    value
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|ix| *ix < len)
}

/// The button that is the cancel button: Electron's `cancelId` when it names a button, else
/// the first button labelled "cancel" (Electron's default). Unlike `dialog_cancel_index`, no
/// first-button fallback — marking the default button as Cancel would steal its Enter key.
fn dialog_cancel_button(options: &Value, labels: &[String]) -> Option<usize> {
    dialog_index(&options["cancelId"], labels.len())
        .or_else(|| labels.iter().position(|l| l.eq_ignore_ascii_case("cancel")))
}

/// The button a prompt that cannot be shown answers with: the cancel button, else the first.
fn dialog_cancel_index(options: &Value, labels: &[String]) -> Option<usize> {
    dialog_cancel_button(options, labels).or_else(|| (!labels.is_empty()).then_some(0))
}

/// `labels` as gpui prompt buttons: `defaultId`'s is the Ok (default) button and `cancelId`'s
/// the Cancel one, so a platform wires Enter/Esc to them (the fallback renderer does too).
/// Labels stay verbatim — `PromptButton`'s `&str` conversion would rewrite "OK" to "Ok".
///
/// When `defaultId` and the cancel button name the SAME button, it stays the default (Ok):
/// an explicit `defaultId` says Enter activates that button, and dropping to Cancel would leave
/// the fallback prompt's Enter (Ok, else button zero) confirming a different button than the
/// caller chose as default. The cancel role is about Escape; `dialog_cancel_index` answers that
/// same index when no prompt can be shown, and the fallback renderer treats a lone or
/// Cancel-labelled Ok as Escape-able too (the native-alert patches in vendored gpui keep it the
/// Enter default there).
fn dialog_prompt_buttons(options: &Value, labels: &[String]) -> Vec<PromptButton> {
    let default = dialog_index(&options["defaultId"], labels.len());
    let cancel = dialog_cancel_button(options, labels);
    labels
        .iter()
        .enumerate()
        .map(|(ix, label)| {
            if Some(ix) == default {
                PromptButton::ok(label.clone())
            } else if Some(ix) == cancel {
                PromptButton::cancel(label.clone())
            } else {
                PromptButton::new(label.clone())
            }
        })
        .collect()
}

/// Electron's open-dialog filters as the extensions a native panel accepts.
fn dialog_file_types(options: &Value) -> Vec<String> {
    let mut types: Vec<String> = options["filters"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|filter| filter["extensions"].as_array().into_iter().flatten())
        .filter_map(|extension| extension.as_str())
        .map(|extension| extension.trim_start_matches('.').to_ascii_lowercase())
        .filter(|extension| !extension.is_empty() && extension != "*")
        .collect();
    types.sort();
    types.dedup();
    types
}

/// The `showErrorBox` reply's `error` when nothing could be displayed for it: distinct from a
/// displayed error box, whose reply carries no `error` (JS rejects on this field). The error text
/// itself has been written to stderr by then (see `error_box_not_shown_stderr`).
const ERROR_BOX_NOT_SHOWN_ERROR: &str = "showErrorBox could not be displayed: no open window, and \
    no zenity or kdialog found to show it on; the error was written to stderr instead";

/// The last-resort command for a windowless `showErrorBox` on Linux, given the resolved
/// `zenity`/`kdialog` paths (zenity preferred, as listed in the docs): its program and arguments.
/// `None` when neither tool is available — the caller then falls back to stderr rather than
/// pretending the box was shown. Pure, so the choice and each tool's argument shape are testable
/// without a desktop: zenity takes the text as `--text`, kdialog as the `--error` argument.
fn error_box_command(
    zenity: Option<&Path>,
    kdialog: Option<&Path>,
    title: &str,
    content: &str,
) -> Option<(PathBuf, Vec<String>)> {
    let text = if content.is_empty() { title } else { content };
    if let Some(zenity) = zenity {
        let mut args = vec!["--error".to_owned()];
        if !title.is_empty() {
            args.push("--title".into());
            args.push(title.into());
        }
        args.push("--text".into());
        args.push(text.into());
        Some((zenity.to_owned(), args))
    } else {
        let kdialog = kdialog?;
        let mut args = vec!["--error".to_owned(), text.into()];
        if !title.is_empty() {
            args.push("--title".into());
            args.push(title.into());
        }
        Some((kdialog.to_owned(), args))
    }
}

/// The host reply for a windowless `showErrorBox` that fell back to an external tool (or not):
/// no `error` field when something was handed to the desktop to display, an `error` when nothing
/// could be shown, so JS never resolves as if a box the user never saw had been dismissed.
fn error_box_fallback_reply(displayed: bool) -> Value {
    if displayed {
        json!({ "response": 0, "checkboxChecked": false })
    } else {
        json!({ "error": ERROR_BOX_NOT_SHOWN_ERROR })
    }
}

/// The prominent stderr lines for an error box nothing could display: a last-resort error box's
/// whole purpose is being seen, so the text goes to the log where a terminal user (or a captured
/// app log) still finds it, title first.
fn error_box_not_shown_stderr(title: &str, content: &str) -> String {
    let mut text = "[gpuijs] showErrorBox: no open window and no zenity/kdialog to display it; \
                    nothing was shown:\n"
        .to_string();
    if !title.is_empty() {
        text.push_str(&format!("[gpuijs] {title}\n"));
    }
    let shown = if content.is_empty() { title } else { content };
    text.push_str(&format!("[gpuijs] {shown}"));
    text
}

/// `program` resolved on `PATH`, if it is there as a file.
fn find_on_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

/// Best-effort last resort for `dialog.showErrorBox` with no open window on Linux (macOS
/// has a windowless alert, and a windowed call prompts in its window): spawn zenity or kdialog,
/// when one is on `PATH`, detached with the error text, reaping it on a side thread so it does
/// not outstay as a zombie. Returns whether anything was actually handed to the desktop; when it
/// was not, the error text has been written to stderr. Detached means the caller does not wait
/// for dismissal — this is best-effort UX for an error that would otherwise vanish, not a prompt
/// whose answer matters.
fn spawn_error_box_fallback(title: &str, content: &str) -> bool {
    let zenity = find_on_path("zenity");
    let kdialog = find_on_path("kdialog");
    let Some((program, args)) =
        error_box_command(zenity.as_deref(), kdialog.as_deref(), title, content)
    else {
        eprintln!("{}", error_box_not_shown_stderr(title, content));
        return false;
    };
    match std::process::Command::new(&program)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(error) => {
            eprintln!(
                "{}\n[gpuijs] failed to launch {}: {error}",
                error_box_not_shown_stderr(title, content),
                program.display()
            );
            false
        }
    }
}

fn dialog(
    req: u64,
    kind: &str,
    options: &Value,
    window: Option<AnyWindowHandle>,
    bridge: &Bridge,
    cx: &mut App,
) {
    let bridge = bridge.clone();
    let reply = move |mut result: Value| {
        result["req"] = json!(req);
        bridge.event(HTML, "dialog", result);
    };
    let text = |key: &str| options[key].as_str().map(str::to_owned);
    match kind {
        "open" => {
            let has = |p: &str| {
                options["properties"]
                    .as_array()
                    .is_some_and(|ps| ps.iter().any(|v| v == p))
            };
            let file_types = dialog_file_types(options);
            let paths = cx.prompt_for_paths(PathPromptOptions {
                files: has("openFile") || !has("openDirectory"),
                directories: has("openDirectory"),
                multiple: has("multiSelections"),
                prompt: text("buttonLabel").map(Into::into),
                file_types,
                initial_directory: dialog_initial_directory(options),
                title: text("title").map(Into::into),
            });
            cx.spawn(async move |_| {
                // A panel that could not be shown (on Linux, no file-chooser portal) answers
                // canceled with the failure named, never silently as a user cancel.
                let result = paths
                    .await
                    .map_err(|_| "dialog was closed".to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()));
                reply(dialog_open_result(result));
            })
            .detach();
        }
        "save" => {
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from)
                .unwrap_or_default();
            let (dir, suggested) = dialog_save_target(options, &home);
            let path = cx.prompt_for_new_path(
                &dir,
                suggested.as_deref().and_then(|p| p.to_str()),
                &NewPathPromptOptions {
                    prompt: text("buttonLabel").map(Into::into),
                    title: text("title").map(Into::into),
                    file_types: dialog_file_types(options),
                },
            );
            cx.spawn(async move |_| {
                let result = path
                    .await
                    .map_err(|_| "dialog was closed".to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()));
                reply(dialog_save_result(result));
            })
            .detach();
        }
        "message" | "errorbox" => {
            // `errorbox` is `showErrorBox`: a critical, single-Ok prompt whose `message` is the
            // content and whose `title` matters only to the windowless fallback below. It is its
            // own kind (not a `message`) so that fallback is not applied to a `showMessageBox`
            // that merely looks like one — a message box needs its button answer, a spawned
            // zenity/kdialog cannot give one.
            let error_box = kind == "errorbox";
            let level = if error_box {
                PromptLevel::Critical
            } else {
                dialog_prompt_level(options)
            };
            let labels = if error_box {
                vec!["OK".to_owned()]
            } else {
                dialog_button_labels(options)
            };
            let buttons = if error_box {
                vec![PromptButton::ok("OK")]
            } else {
                dialog_prompt_buttons(options, &labels)
            };
            let cancel = if error_box {
                0
            } else {
                dialog_cancel_index(options, &labels).unwrap_or(0)
            };
            let last = labels.len().saturating_sub(1);
            let message = text("message").unwrap_or_default();
            let detail = text("detail");
            let title = text("title").unwrap_or_default();
            // `title`, `checkboxLabel`/`checkboxChecked` and `icon` have no slot in gpui's
            // prompt (message/detail/buttons only), so they are not shown there; a checkbox
            // answer stays `false`. The windowless error-box fallback is the one place `title`
            // is shown. See docs/pages/dialogs.md.
            // A windowless call prompts in the first open window when there is one (on Linux
            // that is the fallback renderer; gpui has no windowless prompt there).
            let owner = window.or_else(|| cx.windows().first().copied());
            let answer = if let Some(owner) = owner {
                Some(
                    owner
                        .update(cx, |_, window, cx| {
                            window.prompt(level, &message, detail.as_deref(), &buttons, cx)
                        })
                        .unwrap_or_else(|_| {
                            let (tx, rx) = futures::channel::oneshot::channel();
                            let _ = tx.send(cancel);
                            rx
                        }),
                )
            } else if cfg!(any(target_os = "macos", windows)) {
                // App-modal NSAlert or an ownerless Windows task dialog.
                Some(cx.prompt(level, &message, detail.as_deref(), &buttons))
            } else if error_box {
                // No window to prompt in, and gpui's windowless prompt has no implementation
                // on Linux: spawn zenity/kdialog detached if one is available, else
                // last-resort stderr — and say which happened in the reply (an `error` when
                // nothing was displayed), never resolving as if the box had been dismissed.
                let shown = spawn_error_box_fallback(&title, &message);
                reply(error_box_fallback_reply(shown));
                None
            } else {
                // gpui's windowless prompt has no implementation on Linux and would
                // silently answer the first button; answer the cancel button instead, as if
                // the user had pressed Esc.
                eprintln!("[gpuijs] showMessageBox with no open window: answering the cancel button");
                let (tx, rx) = futures::channel::oneshot::channel();
                let _ = tx.send(cancel);
                Some(rx)
            };
            if let Some(answer) = answer {
                cx.spawn(async move |_| {
                    let response = answer.await.unwrap_or(cancel).min(last);
                    reply(json!({ "response": response, "checkboxChecked": false }));
                })
                .detach();
            }
        }
        _ => {
            eprintln!("[gpuijs] unknown dialog: {kind}");
            reply(json!({ "error": format!("unknown dialog: {kind}") }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Call, ERROR_BOX_NOT_SHOWN_ERROR, NON_UTF8_PATH_ERROR, PromptButton, clipboard_read_result,
        clipboard_write_item, clipboard_write_result, dialog_button_labels, dialog_cancel_index,
        dialog_file_types, dialog_initial_directory,
        dialog_open_result, dialog_prompt_buttons, dialog_prompt_level, dialog_save_result,
        dialog_save_target, error_box_command, error_box_fallback_reply,
        error_box_not_shown_stderr, keystroke,
    };
    use gpui::{ClipboardEntry, ImageFormat, PromptLevel};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn clipboard_calls_parse_as_written() {
        let Call::Clipboard { req, op, text, .. } =
            serde_json::from_str(r#"{"t":"clipboard","req":7,"op":"write","text":"hi"}"#).unwrap()
        else {
            panic!("not a clipboard call");
        };
        assert_eq!((req, op.as_str(), text.as_deref()), (7, "write", Some("hi")));
        let Call::Clipboard { req, op, text, .. } =
            serde_json::from_str(r#"{"t":"clipboard","req":8,"op":"read"}"#).unwrap()
        else {
            panic!("not a clipboard call");
        };
        assert_eq!((req, op.as_str(), text), (8, "read", None));
    }

    #[test]
    fn single_instance_calls_parse_as_written() {
        let Call::SingleInstance { req, key, args, cwd } = serde_json::from_str(
            r#"{"t":"singleinstance","req":9,"key":"fixture","args":["myapp://open","--flag"],"cwd":"C:\\work"}"#,
        )
        .unwrap()
        else {
            panic!("not a single-instance call");
        };
        assert_eq!(req, 9);
        assert_eq!(key, "fixture");
        assert_eq!(args, vec!["myapp://open".to_string(), "--flag".to_string()]);
        assert_eq!(cwd, r"C:\work");
    }

    #[test]
    fn protocol_calls_parse_as_written() {
        let Call::Protocol {
            req,
            op,
            scheme,
            path,
            args,
            app_name,
        } = serde_json::from_str(
            r#"{"t":"protocol","req":7,"op":"register","scheme":"myapp","path":null,"args":[],"appName":"Fixture","window":0}"#,
        )
        .unwrap()
        else {
            panic!("not a protocol call");
        };
        assert_eq!(
            (req, op.as_str(), scheme.as_str(), path.as_deref(), args.len(), app_name.as_str()),
            (7, "register", "myapp", None, 0, "Fixture")
        );
        // Electron's executable override rides along when given.
        let Call::Protocol { path, args, .. } = serde_json::from_str(
            r#"{"t":"protocol","req":8,"op":"register","scheme":"myapp","path":"/opt/fixture","args":["--flag"],"appName":"Fixture"}"#,
        )
        .unwrap()
        else {
            panic!("not a protocol call");
        };
        assert_eq!((path.as_deref(), args), (Some("/opt/fixture"), vec!["--flag".to_string()]));
    }

    #[test]
    fn clipboard_write_answers_error_only_when_the_write_was_dropped() {
        assert_eq!(clipboard_write_result(true), json!({}));
        assert_eq!(
            clipboard_write_result(false),
            json!({ "error": "writing to the clipboard failed" }),
            "a dropped write (e.g. Wayland with no focus/serial) must not report success"
        );
    }

    #[test]
    fn clipboard_images_are_multi_representation_items() {
        let item = clipboard_write_item(
            Some("caption".to_string()),
            Some("image/png".to_string()),
            Some("cG5nIGJ5dGVz".to_string()),
        )
        .unwrap();
        assert_eq!(item.entries().len(), 2);
        assert!(item.entries().iter().any(|entry| matches!(entry, ClipboardEntry::String(_))));
        assert!(item.entries().iter().any(|entry| matches!(
            entry,
            ClipboardEntry::Image(image) if image.format == ImageFormat::Png && image.bytes() == b"png bytes"
        )));

        let result = clipboard_read_result(Some(item));
        assert_eq!(result["text"], json!("caption"));
        assert_eq!(result["imageType"], json!("image/png"));
        assert_eq!(result["image"], json!("cG5nIGJ5dGVz"));

        assert!(clipboard_write_item(None, Some("application/json".into()), Some("aGk".into())).is_err());
        assert!(clipboard_write_item(None, Some("image/png".into()), Some("not base64".into())).is_err());
        assert!(clipboard_write_item(None, Some("image/png".into()), Some("".into())).is_err());
    }

    #[test]
    fn accelerators_become_keystrokes() {
        assert_eq!(
            keystroke("CmdOrCtrl+Shift+S").as_deref(),
            Some(if cfg!(target_os = "macos") { "cmd-shift-s" } else { "ctrl-shift-s" })
        );
        let quit = if cfg!(target_os = "macos") { "cmd-q" } else { "ctrl-q" };
        assert_eq!(keystroke("CmdOrCtrl+Q").as_deref(), Some(quit));
        assert_eq!(keystroke("CommandOrControl+Q").as_deref(), Some(quit));
        assert_eq!(keystroke("Alt+F4").as_deref(), Some("alt-f4"));
        assert_eq!(keystroke("Command+Return").as_deref(), Some("cmd-enter"));
        assert_eq!(keystroke("Ctrl+Plus").as_deref(), Some("ctrl-+"));
        assert_eq!(keystroke("Cmd+,").as_deref(), Some("cmd-,"));
        assert_eq!(keystroke("Hyper+K"), None);
        assert_eq!(keystroke("Cmd+MediaPlayPause"), None);
    }

    #[test]
    fn electron_open_filters_become_native_extensions() {
        let options = json!({
            "filters": [
                { "name": "Images", "extensions": [".PNG", "jpg", "*"] },
                { "name": "Documents", "extensions": ["md", ".jpg"] },
            ]
        });
        assert_eq!(dialog_file_types(&options), ["jpg", "md", "png"]);
        assert!(dialog_file_types(&json!({})).is_empty());
    }

    #[test]
    fn open_default_path_becomes_its_folder() {
        let temp = std::env::temp_dir();
        // An existing directory is its own folder; a file path's parent is the folder.
        assert_eq!(dialog_initial_directory(&json!({ "defaultPath": temp })), Some(temp.clone()));
        assert_eq!(
            dialog_initial_directory(&json!({ "defaultPath": temp.join("note.md") })),
            Some(temp)
        );
        // A bare file name opens in the working directory.
        assert_eq!(
            dialog_initial_directory(&json!({ "defaultPath": "note.md" })),
            std::env::current_dir().ok()
        );
        assert_eq!(dialog_initial_directory(&json!({})), None);
        assert_eq!(dialog_initial_directory(&json!({ "defaultPath": "" })), None);
        assert_eq!(dialog_initial_directory(&json!({ "defaultPath": 3 })), None);
    }

    #[test]
    fn save_default_path_splits_into_folder_and_name() {
        let home = Path::new("/home/tester");
        let temp = std::env::temp_dir();
        assert_eq!(
            dialog_save_target(&json!({ "defaultPath": temp.join("note.md") }), home),
            (temp.clone(), Some(Path::new("note.md").to_path_buf()))
        );
        // As before, a bare name starts in the home folder.
        assert_eq!(
            dialog_save_target(&json!({ "defaultPath": "note.md" }), home),
            (home.to_path_buf(), Some(Path::new("note.md").to_path_buf()))
        );
        assert_eq!(dialog_save_target(&json!({}), home), (home.to_path_buf(), None));
    }

    #[test]
    fn panel_answers_distinguish_cancel_from_failure() {
        let picked = std::env::temp_dir().join("note.md");
        assert_eq!(
            dialog_open_result(Ok(Some(vec![picked.clone()]))),
            json!({ "canceled": false, "filePaths": [picked.to_string_lossy()] })
        );
        assert_eq!(dialog_open_result(Ok(None)), json!({ "canceled": true, "filePaths": [] }));
        assert_eq!(
            dialog_open_result(Err("no portal".into())),
            json!({ "canceled": true, "filePaths": [], "error": "no portal" })
        );
        assert_eq!(
            dialog_save_result(Ok(Some(picked.clone()))),
            json!({ "canceled": false, "filePath": picked.to_string_lossy() })
        );
        assert_eq!(dialog_save_result(Ok(None)), json!({ "canceled": true, "filePath": "" }));
        assert_eq!(
            dialog_save_result(Err("no portal".into())),
            json!({ "canceled": true, "filePath": "", "error": "no portal" })
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_picked_path_is_an_error_not_a_corrupted_success() {
        use std::os::unix::ffi::OsStringExt;
        // 0xff is never valid UTF-8; a lossy conversion would answer a different path as picked.
        let bad = std::path::PathBuf::from(std::ffi::OsString::from_vec(vec![b'/', 0xff, b'x']));
        let good = std::env::temp_dir().join("note.md");
        assert_eq!(
            dialog_open_result(Ok(Some(vec![good.clone(), bad.clone()]))),
            json!({ "canceled": true, "filePaths": [], "error": NON_UTF8_PATH_ERROR }),
            "one unrepresentable path poisons the whole answer, valid ones included"
        );
        assert_eq!(
            dialog_save_result(Ok(Some(bad))),
            json!({ "canceled": true, "filePath": "", "error": NON_UTF8_PATH_ERROR })
        );
        // Valid paths are unaffected (covered above too): still a plain success.
        assert_eq!(
            dialog_open_result(Ok(Some(vec![good.clone()]))),
            json!({ "canceled": false, "filePaths": [good.to_string_lossy()] })
        );
    }

    #[test]
    fn a_default_and_cancel_on_the_same_button_stay_the_default() {
        // Regression: cancel used to win, leaving no Ok button, so the fallback prompt's Enter
        // (Ok, else button zero) confirmed button zero instead of the caller's default.
        let options = json!({ "buttons": ["Delete", "Cancel"], "defaultId": 1, "cancelId": 1 });
        let labels = dialog_button_labels(&options);
        let buttons = dialog_prompt_buttons(&options, &labels);
        assert!(matches!(&buttons[0], PromptButton::Other(label) if label == "Delete"));
        assert!(matches!(&buttons[1], PromptButton::Ok(label) if label == "Cancel"));

        // The same by label fallback alone: no cancelId, but the default is the "cancel" label.
        let options = json!({ "buttons": ["Yes", "No"], "defaultId": 1, "cancelId": 1 });
        let labels = dialog_button_labels(&options);
        let buttons = dialog_prompt_buttons(&options, &labels);
        assert!(matches!(&buttons[1], PromptButton::Ok(label) if label == "No"));

        // showErrorBox's shape (single button named default and cancel) stays the default.
        let options = json!({ "buttons": ["OK"], "defaultId": 0, "cancelId": 0 });
        let labels = dialog_button_labels(&options);
        let buttons = dialog_prompt_buttons(&options, &labels);
        assert!(matches!(&buttons[0], PromptButton::Ok(label) if label == "OK"));

        // And when no prompt can be shown, that same index is still the cancel answer.
        assert_eq!(
            dialog_cancel_index(
                &json!({ "buttons": ["Delete", "Cancel"], "defaultId": 1, "cancelId": 1 }),
                &["Delete".to_string(), "Cancel".to_string()]
            ),
            Some(1)
        );
    }

    #[test]
    fn windowless_error_box_fallback_prefers_zenity_then_kdialog_then_nothing() {
        let zenity = Path::new("/usr/bin/zenity");
        let kdialog = Path::new("/usr/bin/kdialog");
        // zenity wins when both are there; its text rides --text.
        assert_eq!(
            error_box_command(Some(zenity), Some(kdialog), "Save failed", "The disk is full."),
            Some((
                zenity.to_path_buf(),
                vec![
                    "--error".to_string(),
                    "--title".to_string(),
                    "Save failed".to_string(),
                    "--text".to_string(),
                    "The disk is full.".to_string(),
                ]
            ))
        );
        // kdialog takes the text as the --error argument itself.
        assert_eq!(
            error_box_command(None, Some(kdialog), "Save failed", "The disk is full."),
            Some((
                kdialog.to_path_buf(),
                vec![
                    "--error".to_string(),
                    "The disk is full.".to_string(),
                    "--title".to_string(),
                    "Save failed".to_string(),
                ]
            ))
        );
        // No title: no --title (the tool's own default title stands). No content: the title is
        // the text shown. Neither tool: no command — the caller writes stderr instead.
        assert_eq!(
            error_box_command(None, Some(kdialog), "", "Boom"),
            Some((kdialog.to_path_buf(), vec!["--error".to_string(), "Boom".to_string()]))
        );
        assert_eq!(
            error_box_command(Some(zenity), None, "Boom", ""),
            Some((
                zenity.to_path_buf(),
                vec![
                    "--error".to_string(),
                    "--title".to_string(),
                    "Boom".to_string(),
                    "--text".to_string(),
                    "Boom".to_string(),
                ]
            ))
        );
        assert_eq!(error_box_command(None, None, "T", "C"), None);
    }

    #[test]
    fn windowless_error_box_reply_and_stderr_say_whether_anything_was_shown() {
        // Displayed somehow (a window, the macOS alert, or a spawned tool): no `error` field.
        assert_eq!(
            error_box_fallback_reply(true),
            json!({ "response": 0, "checkboxChecked": false })
        );
        // Nothing could be shown: an `error`, so JS rejects instead of resolving as dismissed.
        assert_eq!(
            error_box_fallback_reply(false),
            json!({ "error": ERROR_BOX_NOT_SHOWN_ERROR })
        );
        // And the last-resort stderr text carries the title and content it could not show.
        let stderr = error_box_not_shown_stderr("Save failed", "The disk is full.");
        assert!(stderr.contains("Save failed") && stderr.contains("The disk is full."), "{stderr}");
        assert!(stderr.contains("nothing was shown"), "{stderr}");
    }

    #[test]
    fn message_buttons_map_default_and_cancel_ids() {
        let options = json!({ "buttons": ["Delete", "Cancel", "Help"], "defaultId": 2, "cancelId": 1 });
        let labels = dialog_button_labels(&options);
        let buttons = dialog_prompt_buttons(&options, &labels);
        assert!(matches!(&buttons[0], PromptButton::Other(label) if label == "Delete"));
        assert!(matches!(&buttons[1], PromptButton::Cancel(label) if label == "Cancel"));
        assert!(matches!(&buttons[2], PromptButton::Ok(label) if label == "Help"));

        // Labels stay verbatim: a default "OK" is not rewritten to "Ok".
        let options = json!({ "buttons": ["OK"], "defaultId": 0 });
        let labels = dialog_button_labels(&options);
        let buttons = dialog_prompt_buttons(&options, &labels);
        assert!(matches!(&buttons[0], PromptButton::Ok(label) if label == "OK"));

        // No buttons at all is Electron's single OK.
        assert_eq!(dialog_button_labels(&json!({})), ["OK"]);
        assert_eq!(dialog_button_labels(&json!({ "buttons": [1, null] })), ["OK"]);
    }

    #[test]
    fn message_cancel_id_falls_back_to_a_cancel_label_then_the_first_button() {
        let labels = ["OK".to_string(), "Cancel".to_string()];
        // An explicit cancelId wins over the label.
        assert_eq!(dialog_cancel_index(&json!({ "cancelId": 0 }), &labels), Some(0));
        // Out-of-range and negative ids are ignored, then the "cancel" label answers.
        assert_eq!(dialog_cancel_index(&json!({ "cancelId": 9 }), &labels), Some(1));
        assert_eq!(dialog_cancel_index(&json!({ "cancelId": -1 }), &labels), Some(1));
        let shouting = ["OK".to_string(), "CANCEL".to_string()];
        assert_eq!(dialog_cancel_index(&json!({}), &shouting), Some(1));
        // With neither, the first button is the cancel answer (no window to prompt in).
        assert_eq!(dialog_cancel_index(&json!({}), &labels[..1]), Some(0));
        assert_eq!(dialog_cancel_index(&json!({}), &[]), None);
    }

    #[test]
    fn message_type_maps_to_a_prompt_level() {
        assert_eq!(dialog_prompt_level(&json!({ "type": "warning" })), PromptLevel::Warning);
        assert_eq!(dialog_prompt_level(&json!({ "type": "error" })), PromptLevel::Critical);
        assert_eq!(dialog_prompt_level(&json!({ "type": "question" })), PromptLevel::Info);
        assert_eq!(dialog_prompt_level(&json!({})), PromptLevel::Info);
    }
}
