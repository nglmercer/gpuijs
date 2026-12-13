//! Opt-in single-instance forwarding.
//!
//! Windows uses a session-local mutex and named pipe. Linux uses a file lock and a Unix socket.
//! The first process keeps the lock for its lifetime. A later process writes its launch
//! arguments as one JSON line and is expected to quit when its lock request answers false.

use crate::render::Bridge;

#[cfg(windows)]
use std::path::PathBuf;
#[cfg(any(windows, target_os = "linux"))]
use {
    crate::{ipc, tree::HTML},
    gpui::App,
    serde_json::{Value, json},
    std::{
        collections::HashMap,
        io::{BufRead, BufReader, Write},
        sync::{Mutex, OnceLock},
        time::Duration,
    },
};

#[cfg(any(windows, target_os = "linux"))]
#[derive(Debug)]
struct Launch {
    args: Vec<String>,
    cwd: String,
}

#[cfg(any(windows, target_os = "linux"))]
struct Owner {
    // Keeping the raw handle in the owner map documents that the process owns the mutex for life.
    // Windows releases it if the process exits, even without an explicit CloseHandle.
    #[cfg(windows)]
    _mutex_handle: usize,
    #[cfg(target_os = "linux")]
    _lock_file: std::fs::File,
}

#[cfg(any(windows, target_os = "linux"))]
fn owners() -> &'static Mutex<HashMap<String, Owner>> {
    static OWNERS: OnceLock<Mutex<HashMap<String, Owner>>> = OnceLock::new();
    OWNERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A stable, platform-independent id for one lock key. FNV-1a, not `DefaultHasher`, whose
/// output is not specified across Rust releases.
pub fn key_id(key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(windows)]
fn pipe_path(key: &str) -> PathBuf {
    ipc::windows_pipe_path(&format!("single-{}", key_id(key)))
}

#[cfg(windows)]
fn mutex_name(key: &str) -> String {
    format!(r"Local\gpuijs-single-{}", key_id(key))
}

#[cfg(windows)]
fn forward_launch(pipe: &PathBuf, args: &[String], cwd: &str) -> Result<(), String> {
    let mut last_error = None;
    for _ in 0..50 {
        match ipc::IpcStream::connect(pipe) {
            Ok(stream) => return write_launch(stream, args, cwd),
            Err(error) => {
                last_error = Some(error);
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    Err(format!(
        "another instance holds the lock but its launch pipe is unavailable: {}",
        last_error
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown error".into())
    ))
}

#[cfg(any(windows, target_os = "linux"))]
fn write_launch(mut stream: ipc::IpcStream, args: &[String], cwd: &str) -> Result<(), String> {
    let payload = json!({ "args": args, "cwd": cwd }).to_string() + "\n";
    stream
        .write_all(payload.as_bytes())
        .and_then(|_| stream.flush())
        .map_err(|error| format!("forwarding launch to the running instance failed: {error}"))
}

/// Requests ownership. The first owner's pipe accepts later launch arguments and forwards them
/// to JS as `second-instance`; a later owner candidate forwards its own arguments and answers false.
#[cfg(windows)]
pub fn request(
    key: &str,
    args: Vec<String>,
    cwd: String,
    bridge: &Bridge,
    cx: &mut App,
) -> Result<bool, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    if key.trim().is_empty() {
        return Err("single-instance key must not be empty".into());
    }
    if owners().lock().unwrap().contains_key(key) {
        return Ok(true);
    }

    let pipe = pipe_path(key);
    let mutex = mutex_name(key);
    let wide: Vec<u16> = std::ffi::OsStr::new(&mutex)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, wide.as_ptr()) };
    if handle.is_null() {
        return Err(format!(
            "creating the single-instance mutex failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(handle) };
        forward_launch(&pipe, &args, &cwd)?;
        return Ok(false);
    }

    let listener = match ipc::bind(&pipe) {
        Ok(listener) => listener,
        Err(error) => {
            unsafe { CloseHandle(handle) };
            return Err(format!(
                "creating the single-instance launch pipe failed: {error}"
            ));
        }
    };
    owners().lock().unwrap().insert(
        key.to_owned(),
        Owner {
            _mutex_handle: handle as usize,
        },
    );
    listen_for_launches(listener, bridge, cx);
    Ok(true)
}

#[cfg(any(windows, target_os = "linux"))]
fn listen_for_launches(listener: ipc::IpcListener, bridge: &Bridge, cx: &mut App) {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Launch>();
    std::thread::spawn(move || {
        while let Ok(stream) = listener.accept() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut line = String::new();
                if BufReader::new(stream).read_line(&mut line).is_err() || line.is_empty() {
                    return;
                }
                let Ok(value) = serde_json::from_str::<Value>(&line) else {
                    return;
                };
                let args = value["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|arg| arg.as_str().map(str::to_owned))
                    .collect();
                let cwd = value["cwd"].as_str().unwrap_or_default().to_owned();
                let _ = tx.unbounded_send(Launch { args, cwd });
            });
        }
    });

    let bridge = bridge.clone();
    cx.spawn(async move |_| {
        use futures::StreamExt as _;
        while let Some(launch) = rx.next().await {
            bridge.event(
                HTML,
                "second-instance",
                json!({
                    "args": launch.args,
                    "cwd": launch.cwd,
                }),
            );
        }
    })
    .detach();
}

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
pub use linux::request;

#[cfg(not(any(windows, target_os = "linux")))]
pub fn request(
    _key: &str,
    _args: Vec<String>,
    _cwd: String,
    _bridge: &Bridge,
    _cx: &mut gpui::App,
) -> Result<bool, String> {
    Err("single-instance locking is supported on Windows and Linux".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_ids_are_stable_and_key_sensitive() {
        assert_eq!(key_id("gpuijs"), key_id("gpuijs"));
        assert_ne!(key_id("gpuijs"), key_id("other"));
        assert_eq!(key_id("gpuijs").len(), 16);
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_are_local_and_keyed() {
        assert!(
            pipe_path("one")
                .to_string_lossy()
                .ends_with(&format!("single-{}", key_id("one")))
        );
        assert!(mutex_name("one").starts_with(r"Local\gpuijs-single-"));
    }
}
