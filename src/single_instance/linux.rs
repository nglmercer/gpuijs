use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{self, ErrorKind},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use super::{App, Bridge, Duration, Owner, ipc, key_id, listen_for_launches, owners, write_launch};

fn is_private_dir(path: &Path, uid: u32) -> bool {
    path.symlink_metadata()
        .is_ok_and(|meta| meta.is_dir() && meta.uid() == uid && meta.mode() & 0o777 == 0o700)
}

fn runtime_dir() -> io::Result<PathBuf> {
    // SAFETY: geteuid has no arguments or other preconditions.
    let uid = unsafe { libc::geteuid() };
    if let Some(path) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
        && path.is_absolute()
        && is_private_dir(&path, uid)
    {
        return Ok(path);
    }

    let system_runtime = PathBuf::from(format!("/run/user/{uid}"));
    if is_private_dir(&system_runtime, uid) {
        return Ok(system_runtime);
    }

    // Standalone X11 sessions and some WSL configurations lack a private runtime directory.
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| {
            path.is_absolute()
                && path.metadata().is_ok_and(|meta| {
                    meta.is_dir() && meta.uid() == uid && meta.mode() & 0o022 == 0
                })
        })
        .ok_or_else(|| {
            io::Error::new(
                ErrorKind::PermissionDenied,
                "set XDG_RUNTIME_DIR to a private writable directory",
            )
        })?;
    // Homes can be shared across machines. Use one stable machine identity even when
    // launches have different views of procfs.
    let machine_id = fs::read_to_string("/etc/machine-id")?;
    let machine_id = machine_id.trim();
    if machine_id.len() != 32
        || !machine_id.bytes().all(|byte| byte.is_ascii_hexdigit())
        || machine_id.bytes().all(|byte| byte == b'0')
    {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "invalid /etc/machine-id",
        ));
    }
    let fallback = home
        .join(".gpuijs-runtime")
        .join(key_id(&format!("gpuijs-single-instance:{machine_id}")));
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&fallback)
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("could not create the home runtime directory: {error}. Set XDG_RUNTIME_DIR to a private writable directory"),
            )
        })?;
    if !is_private_dir(&fallback, uid) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "gpuijs runtime directory must be private and owned by the current user",
        ));
    }
    Ok(fallback)
}

fn socket_path(directory: &File, stem: &str) -> PathBuf {
    // sockaddr_un limits the supplied path to 107 bytes. Each process can use its own
    // short directory-descriptor path to reach the same filesystem socket.
    PathBuf::from(format!(
        "/proc/self/fd/{}/{stem}.sock",
        directory.as_raw_fd()
    ))
}

fn claim(lock: &File, socket: &Path) -> io::Result<Option<ipc::IpcListener>> {
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    // A process exit releases the file lock but may leave the filesystem socket behind.
    match fs::remove_file(socket) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    ipc::bind(socket).map(Some)
}

pub fn request(
    key: &str,
    args: Vec<String>,
    cwd: String,
    bridge: &Bridge,
    cx: &mut App,
) -> Result<bool, String> {
    if key.trim().is_empty() {
        return Err("single-instance key must not be empty".into());
    }
    if owners().lock().unwrap().contains_key(key) {
        return Ok(true);
    }

    let dir = runtime_dir().map_err(|error| {
        format!("locating the single-instance runtime directory failed: {error}")
    })?;
    let stem = format!("gpuijs-single-{}", key_id(key));
    let directory = File::open(&dir).map_err(|error| {
        format!("opening the single-instance runtime directory failed: {error}")
    })?;
    let socket = socket_path(&directory, &stem);
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join(format!("{stem}.lock")))
        .map_err(|error| format!("opening the single-instance lock file failed: {error}"))?;

    let mut last_error = None;
    for _ in 0..50 {
        if let Some(listener) = claim(&lock, &socket)
            .map_err(|error| format!("claiming the single-instance lock failed: {error}"))?
        {
            owners()
                .lock()
                .unwrap()
                .insert(key.to_owned(), Owner { _lock_file: lock });
            listen_for_launches(listener, bridge, cx);
            return Ok(true);
        }
        match ipc::IpcStream::connect(&socket) {
            Ok(stream) => {
                write_launch(stream, &args, &cwd)?;
                return Ok(false);
            }
            Err(error) => {
                last_error = Some(error);
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    Err(format!(
        "another instance holds the lock but its launch socket is unavailable: {}",
        last_error.expect("one connection attempt was made")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    #[test]
    fn lock_excludes_a_second_owner_and_recovers_a_stale_socket() {
        let test_dir = runtime_dir()
            .unwrap()
            .join(format!("gpuijs-test-{}", std::process::id()));
        let dir = test_dir.join("long-path".repeat(16));
        fs::create_dir_all(&dir).unwrap();
        let stem = "test-launch";
        let lock_path = dir.join(format!("{stem}.lock"));
        let primary_dir = File::open(&dir).unwrap();
        let secondary_dir = File::open(&dir).unwrap();
        let socket = socket_path(&primary_dir, stem);
        let client_socket = socket_path(&secondary_dir, stem);
        let open_lock = || {
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&lock_path)
                .unwrap()
        };
        let first = open_lock();
        let second = open_lock();
        let listener = claim(&first, &socket).unwrap().unwrap();
        assert!(claim(&second, &socket).unwrap().is_none());

        let args = vec![
            "demo://hello/world".to_owned(),
            "--from another launch".to_owned(),
        ];
        write_launch(
            ipc::IpcStream::connect(&client_socket).unwrap(),
            &args,
            "/work dir",
        )
        .unwrap();
        let mut payload = String::new();
        BufReader::new(listener.accept().unwrap())
            .read_line(&mut payload)
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&payload).unwrap(),
            serde_json::json!({ "args": args, "cwd": "/work dir" })
        );

        drop(listener);
        drop(first);
        assert!(socket.exists());
        assert!(claim(&second, &socket).unwrap().is_some());
        drop(second);
        fs::remove_dir_all(test_dir).unwrap();
    }
}
