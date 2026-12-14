#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod background;
mod bench;
mod css;
mod cull;
mod deeplink;
mod editing;
mod geometry;
mod input;
mod ipc;
#[cfg(target_os = "macos")]
mod media;
#[cfg(not(target_os = "macos"))]
#[path = "media_ffmpeg.rs"]
mod media;
mod native;
mod notify;
mod protocol;
mod render;
mod scrollbar;
mod single_instance;
mod sticky;
mod svg;
mod transition;
mod tray;
mod tree;

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use futures::StreamExt;
use gpui::{AppContext, Application};
use serde::Deserialize;

use crate::protocol::Msg;
use crate::render::{Bridge, Root};

/// A message read from JS, routed by the window id in its frame header.
struct Incoming {
    window: u64,
    msg: Msg,
    window_received: Option<Instant>,
}

/// A packaged app's `Contents/Resources/gpuijs.json`, written by `gpuijs build`.
#[derive(Deserialize)]
struct AppInfo {
    name: String,
    /// The bundle identifier, which names the app's data and cache directories.
    id: String,
}

/// The JavaScript runtime, bundled with its npm dependencies so a cargo-installed host can run
/// without a gpuijs source checkout or `node_modules`. `@napi-rs/canvas` stays external and is
/// only required if an application uses a 2D canvas.
const EMBEDDED_RUNTIME: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/embedded-runtime.js"));

/// Extracts the embedded runtime beside the other temporary launch files. The content hash keeps
/// host versions apart, and writing a uniquely named file before renaming it makes concurrent
/// first launches safe.
fn embedded_runtime() -> Result<PathBuf> {
    let mut hash = DefaultHasher::new();
    EMBEDDED_RUNTIME.hash(&mut hash);
    let file_name = format!("gpuijs-embedded-runtime-{:016x}.js", hash.finish());
    let target = std::env::temp_dir().join(&file_name);
    if target.is_file() {
        return Ok(target);
    }

    let staging = std::env::temp_dir().join(format!(".{file_name}.staging-{}", std::process::id()));
    std::fs::write(&staging, EMBEDDED_RUNTIME)
        .with_context(|| format!("writing {}", staging.display()))?;
    match std::fs::rename(&staging, &target) {
        Ok(()) => Ok(target),
        Err(_) if target.is_file() => {
            let _ = std::fs::remove_file(&staging);
            Ok(target)
        }
        Err(error) => Err(error).with_context(|| {
            format!(
                "installing embedded runtime from {} to {}",
                staging.display(),
                target.display()
            )
        }),
    }
}

/// The path JavaScript uses for one local IPC endpoint: a filesystem socket/FIFO path on Unix,
/// a named-pipe path on Windows.
fn ipc_path(name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        ipc::windows_pipe_path(&format!("{}-{name}", std::process::id()))
    }
    #[cfg(not(windows))]
    {
        std::env::temp_dir().join(format!("gpuijs-{}.{name}", std::process::id()))
    }
}

fn main() -> Result<()> {
    let started = Instant::now();
    // `gpuijs <bundle.js>` in development, run under Bun; with no bundle argument, a packaged
    // app. Arguments after the bundle — or instead of it, when a desktop entry launches a
    // packaged app with the clicked URL (`Exec=… %u`) — are forwarded to the JS sidecar, whose
    // startup scan surfaces URL-looking ones as `open-url` (see `deeplink::split_launch_args`).
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (entry, forwarded) = deeplink::split_launch_args(&argv);
    let (mut sidecar, app) = match entry {
        Some(entry) => {
            let mut bun =
                Command::new(std::env::var("GPUIJS_BUN").unwrap_or_else(|_| "bun".into()));
            bun.arg(entry)
                .args(&forwarded)
                .env("GPUIJS_EMBEDDED_BUNDLE", embedded_runtime()?);
            (bun, None)
        }
        None => {
            let (mut sidecar, app) = packaged()?;
            sidecar.args(&forwarded);
            (sidecar, app)
        }
    };
    let socket = ipc_path("socket");
    let _ = std::fs::remove_file(&socket);
    let listener = ipc::bind(&socket).with_context(|| format!("binding {}", socket.display()))?;

    // JS writes its messages to a pipe with blocking writes, so they are out by the time it waits
    // for a layout answer (a socket write can sit in Bun's event loop). Answers come back on a
    // second pipe JS can block on, held open read-write here so neither side's open blocks. On
    // Windows both are byte-mode named pipes behind the same path-based JavaScript APIs.
    let input = ipc_path("in");
    let sync = ipc_path("sync");
    let input_pipe = ipc::create_input_pipe(&input).with_context(|| format!("creating {}", input.display()))?;
    let sync_pipe = ipc::create_sync_pipe(&sync).with_context(|| format!("creating {}", sync.display()))?;

    let mut child = sidecar
        .env("GPUIJS_SOCKET", &socket)
        .env("GPUIJS_IN", &input)
        .env("GPUIJS_SYNC", &sync)
        .env("GPUIJS_CSS_SUPPORTS", "1")
        .env("GPUIJS_RANGE_RECTS", "1")
        .env("GPUIJS_CARET_POSITION", "1")
        .spawn()
        .with_context(|| format!("spawning {sidecar:?}"))?;
    let sidecar_spawned = Instant::now();
    // Reads from the start: JS writes its first messages (the stylesheet) as soon as it starts.
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let (child_tx, child_rx) = std::sync::mpsc::channel::<Child>();
    let status = Arc::new(AtomicI32::new(0));
    let child_status = status.clone();
    let mut supports_pipe = sync_pipe.try_clone().context("cloning the host answer pipe")?;
    std::thread::spawn(move || {
        // Opens once JS opens its end; ends when JS exits.
        let mut reader = match input_pipe.open_read() {
            Ok(file) => BufReader::new(file),
            Err(e) => return eprintln!("[gpuijs] opening the js input pipe: {e}"),
        };
        // Frames: a u8 kind (0 a JSON `Msg`, 1 a binary commit, 2 a canvas's pixels), the u32
        // length of the rest, then the u32 id of the window the message is for.
        let mut head = [0u8; 9];
        while reader.read_exact(&mut head).is_ok() {
            let len = u32::from_le_bytes(head[1..5].try_into().unwrap()) as usize;
            let window = u32::from_le_bytes(head[5..9].try_into().unwrap()) as u64;
            // Past this the stream is out of step (or JS sent something absurd): stop reading.
            if len > 1 << 30 {
                eprintln!("[gpuijs] bad frame from js: {len} bytes");
                break;
            }
            let mut body = vec![0; len];
            if reader.read_exact(&mut body).is_err() {
                break;
            }
            let parsed = match head[0] {
                0 => serde_json::from_slice::<Msg>(&body).map_err(anyhow::Error::from),
                1 => protocol::decode_commit(&body).map(|ops| Msg::Commit { ops }),
                _ => protocol::decode_pixels(&body),
            };
            match parsed {
                Ok(Msg::Supports { query, value }) => {
                    let supported = css::supports::query(&query, value.as_deref());
                    if let Err(error) = writeln!(supports_pipe, "{supported}") {
                        eprintln!("[gpuijs] failed to answer CSS.supports: {error}");
                    }
                }
                Ok(msg) => {
                    let window_received = matches!(&msg, Msg::Window { .. }).then(Instant::now);
                    if tx
                        .unbounded_send(Incoming { window, msg, window_received })
                        .is_err()
                    {
                        break;
                    }
                }
                Err(e) => eprintln!("[gpuijs] bad message from js: {e}"),
            }
        }
        if let Ok(mut child) = child_rx.recv() {
            match child.wait() {
                Ok(status) => {
                    eprintln!("[gpuijs] js process exited: {status}");
                    if !status.success() {
                        child_status.store(status.code().unwrap_or(1), Ordering::Relaxed);
                    }
                }
                Err(e) => {
                    eprintln!("[gpuijs] js process wait failed: {e}");
                    child_status.store(1, Ordering::Relaxed);
                }
            }
        }
        // Dropping `tx` here ends the UI's message stream, which quits the app.
    });
    // The event loop starts before JS connects, not after: on macOS a cold
    // deep link is delivered by AppKit, which only runs inside `run` below,
    // so waiting for JS's connection first deadlocked an app whose first
    // window is opened by its `open-url` listener (host waiting for the
    // connection, JS waiting for the URL). The deferred bridge queues any
    // event sent before the socket attaches and flushes it in order; JS
    // connects when its first `open-url` listener registers (native.ts), and
    // at the latest when it first sends. Accepting stays fail-fast on a sidecar
    // that dies before connecting, just on its own thread now.
    let (bridge, stream_tx) = Bridge::deferred();
    std::thread::spawn(move || {
        match accept(listener, &mut child) {
            Ok(stream) => {
                let _ = std::fs::remove_file(&socket);
                if stream_tx.send(stream).is_err() {
                    eprintln!("[gpuijs] js connected after the host stopped listening for it");
                }
                let _ = child_tx.send(child);
            }
            Err(error) => {
                eprintln!("[gpuijs] {error:?}");
                std::process::exit(1);
            }
        }
    });
    let app_name = app.as_ref().map(|a| a.name.clone());

    let application = Application::new();
    // The dock icon clicked: JS's `app` hears `activate`.
    let reopen = bridge.clone();
    application.on_reopen(move |_| {
        reopen.event(tree::HTML, "app", serde_json::json!({ "name": "activate" }));
    });
    // URLs LaunchServices hands a running (or just-launched) app: JS's `app` hears
    // `open-url` for each. On Linux gpui stores this callback but never invokes it —
    // there the URL arrives as an argv entry instead (see above) — and on macOS it
    // fires only for schemes the bundle declares (`CFBundleURLTypes`, written by
    // `gpuijs build` from `gpuijs.protocols`) or registered at runtime. The
    // event loop is already running by the time JS connects (see the deferred
    // bridge above), so a just-launched app's URL is queued on the bridge and
    // delivered as soon as JS attaches its socket — and buffered again JS-side
    // until an `open-url` listener exists.
    let open_urls = bridge.clone();
    application.on_open_urls(move |urls| {
        for url in urls {
            open_urls.event(tree::HTML, "open-url", serde_json::json!({ "url": url }));
        }
    });
    let exit_status = status.clone();
    application.run(move |cx| {
        if let Ok(ready_id) = std::env::var("GPUIJS_BENCH_STARTUP") {
            cx.set_global(bench::Startup {
                started,
                sidecar_spawned,
                event_loop_ready: Instant::now(),
                ready_id,
            });
        }
        cx.bind_keys(input::bindings());
        cx.bind_keys(input::range_bindings());
        native::init(&bridge, cx);
        // `GPUIJS_WINDOW_SIZE=1440x900`, as a browser window's viewport is sized.
        let fixed_size = std::env::var("GPUIJS_WINDOW_SIZE").ok().and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
        });
        let shell = bridge.clone();
        let senders = Rc::new(RefCell::new(HashMap::<
            u64,
            futures::channel::mpsc::UnboundedSender<Msg>,
        >::new()));
        let handles = Rc::new(RefCell::new(HashMap::<u64, gpui::AnyWindowHandle>::new()));
        let order = Rc::new(RefCell::new(Vec::<u64>::new()));
        let dispatcher_senders = senders.clone();
        let dispatcher_handles = handles.clone();
        let dispatcher_order = order.clone();
        cx.spawn(async move |cx| {
            while let Some(Incoming {
                window,
                msg,
                window_received,
            }) = rx.next().await
            {
                // Shell calls that do not name a window go to the first one open.
                let window = if window == 0 {
                    dispatcher_order.borrow().first().copied().unwrap_or(1)
                } else {
                    window
                };
                if let Msg::Window { options } = msg {
                    let start = bench::WindowStart {
                        received: window_received.expect("window message timestamped on receipt"),
                        requested: Instant::now(),
                    };
                    if dispatcher_senders.borrow().contains_key(&window) {
                        eprintln!("[gpuijs] js created window {window} twice");
                        continue;
                    }
                    let (window_tx, window_rx) = futures::channel::mpsc::unbounded();
                    let opened =
                        sync_pipe
                            .try_clone()
                            .map_err(anyhow::Error::from)
                            .and_then(|sync| {
                                cx.update(|cx| {
                                    open_window(
                                        start,
                                        options.clone(),
                                        app_name.clone(),
                                        fixed_size,
                                        bridge.for_window(window),
                                        sync,
                                        window_rx,
                                        cx,
                                    )
                                })
                                .map_err(anyhow::Error::from)
                                .and_then(|opened| opened)
                            });
                    match opened {
                        Ok(handle) => {
                            dispatcher_senders.borrow_mut().insert(window, window_tx);
                            dispatcher_handles
                                .borrow_mut()
                                .insert(window, handle.into());
                            dispatcher_order.borrow_mut().push(window);
                        }
                        Err(e) => eprintln!("[gpuijs] failed to open window {window}: {e}"),
                    }
                    continue;
                }
                if let Msg::Native(call) = msg {
                    let direct = dispatcher_handles.borrow().get(&window).copied();
                    // A late close confirmation must never target a different window.
                    if direct.is_none() && matches!(call, native::Call::Win { .. }) {
                        continue;
                    }
                    let shell = bridge.clone();
                    let _ = cx.update(|cx| {
                        let window = direct
                            .or_else(|| cx.active_window())
                            .or_else(|| cx.windows().first().copied());
                        native::handle(call, window, &shell, cx);
                    });
                    continue;
                }
                let target = {
                    let windows = dispatcher_senders.borrow();
                    if windows.contains_key(&window) {
                        Some(window)
                    } else {
                        dispatcher_order
                            .borrow()
                            .first()
                            .copied()
                            .filter(|first| windows.contains_key(first))
                    }
                };
                if let Some(target) = target {
                    let sent = dispatcher_senders.borrow()[&target].unbounded_send(msg);
                    if sent.is_err() {
                        dispatcher_senders.borrow_mut().remove(&target);
                        dispatcher_handles.borrow_mut().remove(&target);
                        dispatcher_order.borrow_mut().retain(|id| *id != target);
                    }
                }
            }
            // The JS side went away; there is nothing left to drive the UI.
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
        let closed = shell.clone();
        cx.on_window_closed(move |cx| {
            let open = cx.windows();
            let dead: Vec<u64> = handles
                .borrow()
                .iter()
                .filter_map(|(id, handle)| (!open.contains(handle)).then_some(*id))
                .collect();
            for id in dead {
                // Only actual removal tears down the JS renderer and emits `closed`.
                closed.for_window(id).event(
                    tree::HTML,
                    "window",
                    serde_json::json!({ "name": "close" }),
                );
                senders.borrow_mut().remove(&id);
                handles.borrow_mut().remove(&id);
                order.borrow_mut().retain(|open_id| *open_id != id);
            }
            if cx.windows().is_empty() {
                closed.event(
                    tree::HTML,
                    "app",
                    serde_json::json!({ "name": "window-all-closed" }),
                );
            }
        })
        .detach();
        cx.on_app_quit(move |_| {
            let _ = std::fs::remove_file(&input);
            let _ = std::fs::remove_file(&sync);
            // AppKit may terminate without returning from its event loop. Preserve a known
            // sidecar failure after cleanup there as well as on platforms where run() returns.
            exit_with_sidecar_status(&exit_status);
            async {}
        })
        .detach();
        cx.activate(true);
    });
    exit_with_sidecar_status(&status);
    Ok(())
}

fn exit_with_sidecar_status(status: &AtomicI32) {
    let code = status.load(Ordering::Relaxed);
    if code != 0 {
        std::process::exit(code);
    }
}

/// Opens one native window with its own renderer tree, sharing the app's event socket and sync pipe.
fn open_window(
    start: bench::WindowStart,
    spec: native::WindowSpec,
    title: Option<String>,
    fixed_size: Option<(f32, f32)>,
    bridge: Bridge,
    sync_pipe: ipc::IpcStream,
    rx: futures::channel::mpsc::UnboundedReceiver<Msg>,
    cx: &mut gpui::App,
) -> Result<gpui::WindowHandle<Root>> {
    let id = bridge.window_id();
    let options = spec.options(title, fixed_size, cx);
    cx.open_window(options, |window, cx| {
        cx.new(|cx| {
            cx.observe_window_visibility(window, |root: &mut Root, window, _| {
                root.visibility_changed(window)
            })
            .detach();
            // gpui doesn't redraw for it: restyle `prefers-color-scheme` and `light-dark()`.
            cx.observe_window_appearance(window, |_, _, cx| cx.notify())
                .detach();
            // What JS's `Window` reports and emits.
            cx.observe_window_activation(window, |root: &mut Root, window, _| {
                let name = if window.is_window_active() {
                    "focus"
                } else {
                    "blur"
                };
                root.window_event(name, window)
            })
            .detach();
            // A snapshot hint, not an event name: JS derives `resize`/`move`
            // (and the state events) from what changed since the last snapshot,
            // so a move isn't reported as a resize and focus doesn't look like one.
            cx.observe_window_bounds(window, |root: &mut Root, window, _| {
                root.window_event("bounds", window)
            })
            .detach();
            cx.observe_window_state_change(window, |root: &mut Root, window, _| {
                root.window_event("state-change", window)
            })
            .detach();
            let root = cx.weak_entity();
            window.on_window_should_close(cx, move |window, cx| {
                // JS can cancel synchronously in its close listener. Otherwise
                // it sends the same removal command as win.destroy().
                root.update(cx, |root, _| root.window_event("close-request", window)).is_err()
            });
            let root = Root::new(bridge, sync_pipe, rx, window, start, cx);
            root.window_event("ready-to-show", window);
            root
        })
    })
    .with_context(|| format!("opening window {id}"))
}

/// A packaged app (`gpuijs build`): the host is `Contents/MacOS/<name>` in a macOS bundle or
/// `bin/<name>` in a Linux package, and the compiled JS sidecar and the files it reads are in
/// `Contents/Resources` or `<pkg>/Resources` — either way the parent of the executable's parent.
/// The app keeps its data in the user's Library or the XDG directories.
fn packaged() -> Result<(Command, Option<AppInfo>)> {
    let exe = std::env::current_exe()?;
    let resources = exe
        .parent()
        .and_then(Path::parent)
        .context("locating the app bundle")?
        .join("Resources");
    let info = resources.join("gpuijs.json");
    let info: AppInfo = std::fs::read(&info)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| Ok(serde_json::from_slice(&bytes)?))
        .with_context(|| {
            format!(
                "reading {} (usage: gpuijs <bundle.js>, or run an app `gpuijs build` made)",
                info.display()
            )
        })?;
    // The app's data, cache and logs: the user's Library on macOS, the XDG dirs on Linux —
    // a desktop launcher starts apps with output on /dev/null either way, so host and JS output
    // goes to a log instead, replaced each launch. The sidecar inherits both.
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .context("HOME or USERPROFILE is not set")?;
    let xdg = |var: &str, fallback: &str| -> PathBuf {
        std::env::var_os(var)
            .filter(|v| !v.is_empty() && Path::new(v).is_absolute())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(fallback))
    };
    let (data, cache, logs) = if cfg!(target_os = "macos") {
        let library = home.join("Library");
        (
            library.join("Application Support").join(&info.id),
            library.join("Caches").join(&info.id),
            library.join("Logs"),
        )
    } else if cfg!(target_os = "windows") {
        let roaming = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Local"));
        let cache = local.join(&info.id);
        (roaming.join(&info.id), cache.clone(), cache.join("Logs"))
    } else {
        (
            xdg("XDG_DATA_HOME", ".local/share").join(&info.id),
            xdg("XDG_CACHE_HOME", ".cache").join(&info.id),
            xdg("XDG_STATE_HOME", ".local/state"),
        )
    };
    std::fs::create_dir_all(&logs)?;
    let _log = std::fs::File::create(logs.join(format!("{}.log", info.name)))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn dup2(from: i32, to: i32) -> i32;
        }
        for fd in [1, 2] {
            // SAFETY: both are open descriptors; dup2 only swaps what `fd` refers to.
            if unsafe { dup2(_log.as_raw_fd(), fd) } < 0 {
                bail!(
                    "redirecting output to the log: {}",
                    std::io::Error::last_os_error()
                );
            }
        }
    }

    let sidecar_name = if cfg!(target_os = "windows") { "app.exe" } else { "app" };
    let mut sidecar = Command::new(resources.join(sidecar_name));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        sidecar.stdout(_log.try_clone()?).stderr(_log).creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    sidecar
        .env("GPUIJS_APP_NAME", &info.name)
        .env("GPUIJS_BUNDLE_ID", &info.id)
        .env("GPUIJS_PUBLIC", resources.join("public"))
        .env("GPUIJS_DATA_DIR", data)
        .env("GPUIJS_CACHE_DIR", cache);
    let css = resources.join("app.css");
    if css.exists() {
        sidecar.env("GPUIJS_CSS", css);
    }
    Ok((sidecar, Some(info)))
}

/// Waits for the JS side to connect, failing fast if it dies first. Windows named-pipe accepts
/// only block in `std`, so the accept itself lives on a helper thread while this one polls the
/// sidecar. When the sidecar death is fatal the process exits immediately, making the leaked
/// blocking accept irrelevant.
fn accept(listener: ipc::IpcListener, child: &mut Child) -> Result<ipc::IpcStream> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(listener.accept());
    });
    loop {
        match rx.try_recv() {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => return Err(error.into()),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => bail!("ipc accept stopped"),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if let Some(status) = child.try_wait()? {
                    if status.success() {
                        // A launcher can finish before opening a window when it forwards a deep
                        // link or another launch request to an already-running instance.
                        std::process::exit(0);
                    }
                    bail!("js process exited before connecting: {status}");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[cfg(test)]
mod runtime_tests {
    use super::*;

    #[test]
    fn embedded_runtime_extracts_the_bundle() {
        let file = embedded_runtime().unwrap();
        assert_eq!(std::fs::read(file).unwrap(), EMBEDDED_RUNTIME);
    }
}
