//! Platform local IPC behind the small surface the host needs.
//!
//! Unix uses filesystem sockets and FIFOs. Windows has neither in `std`, so the same endpoints are
//! byte-mode named pipes; JavaScript reaches them through the same `net.connect(path)` and
//! `fs.openSync(path)` APIs it already uses on Unix.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// One connected local stream. The host's Unix socket, FIFOs and Windows named pipes all reduce
/// to synchronous `Read`/`Write` endpoints; keeping them behind one type leaves the renderer and
/// benchmark code platform-neutral.
pub struct IpcStream(IpcStreamInner);

enum IpcStreamInner {
    File(File),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
    /// The server end of a Windows named pipe. Unlike a connected client, it may still need its
    /// blocking `ConnectNamedPipe` handshake before the first write.
    #[cfg(windows)]
    PipeServer(File, std::sync::Arc<std::sync::OnceLock<i32>>),
}

impl Read for IpcStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.0 {
            IpcStreamInner::File(file) => file.read(buf),
            #[cfg(unix)]
            IpcStreamInner::Unix(stream) => stream.read(buf),
            #[cfg(windows)]
            IpcStreamInner::PipeServer(file, _) => file.read(buf),
        }
    }
}

impl Write for IpcStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.0 {
            IpcStreamInner::File(file) => file.write(buf),
            #[cfg(unix)]
            IpcStreamInner::Unix(stream) => stream.write(buf),
            #[cfg(windows)]
            IpcStreamInner::PipeServer(file, state) => {
                wait_pipe_connected(file, state)?;
                file.write(buf)
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.0 {
            IpcStreamInner::File(file) => file.flush(),
            #[cfg(unix)]
            IpcStreamInner::Unix(stream) => stream.flush(),
            #[cfg(windows)]
            IpcStreamInner::PipeServer(file, _) => file.flush(),
        }
    }
}

impl IpcStream {
    pub fn try_clone(&self) -> io::Result<Self> {
        match &self.0 {
            IpcStreamInner::File(file) => file
                .try_clone()
                .map(|file| Self(IpcStreamInner::File(file))),
            #[cfg(unix)]
            IpcStreamInner::Unix(stream) => stream
                .try_clone()
                .map(|stream| Self(IpcStreamInner::Unix(stream))),
            #[cfg(windows)]
            IpcStreamInner::PipeServer(file, state) => file
                .try_clone()
                .map(|file| Self(IpcStreamInner::PipeServer(file, state.clone()))),
        }
    }

    /// Connects as a client. Production clients are JavaScript; Rust uses this to wake a listener
    /// during shutdown and in tests.
    pub fn connect(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            std::os::unix::net::UnixStream::connect(path)
                .map(|stream| Self(IpcStreamInner::Unix(stream)))
        }
        #[cfg(windows)]
        {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map(|file| Self(IpcStreamInner::File(file)))
        }
    }

    /// The platform null device, for tests that need a writable answer pipe they never inspect.
    pub fn null() -> io::Result<Self> {
        let path = if cfg!(windows) { "NUL" } else { "/dev/null" };
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .map(|file| Self(IpcStreamInner::File(file)))
    }

    /// A connected pair for tests. On Windows the server side is a short-lived named pipe because
    /// anonymous pipes do not have a filesystem path JavaScript can open.
    #[allow(dead_code)]
    pub fn pair() -> io::Result<(Self, Self)> {
        #[cfg(unix)]
        {
            let (a, b) = std::os::unix::net::UnixStream::pair()?;
            Ok((Self(IpcStreamInner::Unix(a)), Self(IpcStreamInner::Unix(b))))
        }
        #[cfg(windows)]
        {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = windows_pipe_path(&format!(
                "pair-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let server = create_pipe_server(&path)?;
            let client = Self::connect(&path)?;
            server.wait_connected()?;
            Ok((server, client))
        }
    }

    /// Waits until this server end has a client. Unix FIFOs encode that in their blocking opens,
    /// so this is only a Windows named-pipe operation.
    pub fn wait_connected(&self) -> io::Result<()> {
        match &self.0 {
            #[cfg(windows)]
            IpcStreamInner::PipeServer(file, state) => wait_pipe_connected(file, state),
            _ => Ok(()),
        }
    }

    /// Best-effort half-close used when replacing a benchmark client.
    pub fn shutdown(&self, _how: std::net::Shutdown) -> io::Result<()> {
        match &self.0 {
            #[cfg(unix)]
            IpcStreamInner::Unix(stream) => stream.shutdown(_how),
            #[cfg(windows)]
            IpcStreamInner::PipeServer(file, _) => {
                use windows_sys::Win32::System::Pipes::DisconnectNamedPipe;
                if unsafe { DisconnectNamedPipe(file.as_raw_handle() as _) } == 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        }
    }

    #[allow(dead_code)]
    pub fn set_read_timeout(&self, _timeout: Option<std::time::Duration>) -> io::Result<()> {
        match &self.0 {
            #[cfg(unix)]
            IpcStreamInner::Unix(stream) => stream.set_read_timeout(_timeout),
            _ => Ok(()),
        }
    }
}

/// A listener for local stream connections.
pub struct IpcListener(IpcListenerInner);

enum IpcListenerInner {
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixListener),
    #[cfg(windows)]
    NamedPipe(PathBuf, std::sync::Mutex<Option<IpcStream>>),
}

impl IpcListener {
    pub fn bind(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            std::os::unix::net::UnixListener::bind(path)
                .map(|listener| Self(IpcListenerInner::Unix(listener)))
        }
        #[cfg(windows)]
        {
            // JS can connect before the accept thread starts. Keep the first instance alive.
            let first = create_pipe_server(path)?;
            Ok(Self(IpcListenerInner::NamedPipe(
                path.to_owned(),
                std::sync::Mutex::new(Some(first)),
            )))
        }
    }

    pub fn accept(&self) -> io::Result<IpcStream> {
        match &self.0 {
            #[cfg(unix)]
            IpcListenerInner::Unix(listener) => listener
                .accept()
                .map(|(stream, _)| IpcStream(IpcStreamInner::Unix(stream))),
            #[cfg(windows)]
            IpcListenerInner::NamedPipe(path, pending) => {
                let stream = match pending.lock().unwrap().take() {
                    Some(first) => first,
                    None => create_pipe_server(path)?,
                };
                stream.wait_connected()?;
                Ok(stream)
            }
        }
    }
}

/// The JS-facing event socket and benchmark socket share one listener implementation.
pub fn bind(path: &Path) -> io::Result<IpcListener> {
    IpcListener::bind(path)
}

/// Creates the answer pipe's server end before the sidecar starts. Unix FIFO creation is visible
/// in the filesystem; a Windows named pipe exists once its first server instance does.
pub fn create_sync_pipe(path: &Path) -> io::Result<IpcStream> {
    #[cfg(unix)]
    {
        create_fifo(path)?;
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map(|file| IpcStream(IpcStreamInner::File(file)))
    }
    #[cfg(windows)]
    {
        create_pipe_server(path)
    }
}

/// The input pipe differs from the answer pipe on Unix: opening it read/write here would keep a
/// writer open forever and hide JS's exit, so only the FIFO is created up front.
pub struct InputPipe(InputPipeInner);

enum InputPipeInner {
    #[cfg(unix)]
    UnixFifo(PathBuf),
    #[cfg(windows)]
    Server(IpcStream),
}

pub fn create_input_pipe(path: &Path) -> io::Result<InputPipe> {
    #[cfg(unix)]
    {
        create_fifo(path)?;
        Ok(InputPipe(InputPipeInner::UnixFifo(path.to_path_buf())))
    }
    #[cfg(windows)]
    {
        create_pipe_server(path).map(|server| InputPipe(InputPipeInner::Server(server)))
    }
}

impl InputPipe {
    /// Blocks until JS opens the other end, then yields the host's read end.
    pub fn open_read(self) -> io::Result<IpcStream> {
        match self.0 {
            #[cfg(unix)]
            InputPipeInner::UnixFifo(path) => {
                File::open(path).map(|file| IpcStream(IpcStreamInner::File(file)))
            }
            #[cfg(windows)]
            InputPipeInner::Server(stream) => {
                stream.wait_connected()?;
                Ok(stream)
            }
        }
    }
}

#[cfg(unix)]
fn create_fifo(path: &Path) -> io::Result<()> {
    let _ = std::fs::remove_file(path);
    if std::process::Command::new("mkfifo")
        .arg(path)
        .status()?
        .success()
    {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "mkfifo {} failed",
            path.display()
        )))
    }
}

/// The host-generated name for one Windows named pipe. Pipe names are not filesystem paths, but
/// Rust's `Path` is a convenient immutable OS-string container and JavaScript accepts the string.
#[cfg(windows)]
pub fn windows_pipe_path(name: &str) -> PathBuf {
    PathBuf::from(format!(r"\\.\pipe\gpuijs-{name}"))
}

#[cfg(windows)]
fn create_pipe_server(path: &Path) -> io::Result<IpcStream> {
    create_named_pipe(path)
        .map(|file| IpcStream(IpcStreamInner::PipeServer(file, Default::default())))
}

#[cfg(windows)]
fn create_named_pipe(path: &Path) -> io::Result<File> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let handle = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            std::ptr::null(),
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: `handle` is a live named-pipe server handle whose ownership is transferred here.
        Ok(unsafe { File::from_raw_handle(handle as _) })
    }
}

#[cfg(windows)]
fn wait_pipe_connected(file: &File, state: &std::sync::OnceLock<i32>) -> io::Result<()> {
    match *state.get_or_init(|| {
        connect_pipe(file)
            .err()
            .and_then(|e| e.raw_os_error())
            .unwrap_or(0)
    }) {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}

#[cfg(windows)]
fn connect_pipe(file: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError};
    use windows_sys::Win32::System::Pipes::ConnectNamedPipe;

    if unsafe { ConnectNamedPipe(file.as_raw_handle() as _, std::ptr::null_mut()) } != 0 {
        return Ok(());
    }
    let error = unsafe { GetLastError() };
    if error == ERROR_PIPE_CONNECTED {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error as i32))
    }
}

// `as_raw_handle` is used through the trait in the shutdown method above; importing it there alone
// would leave this conditional import disconnected on Unix builds.
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;

#[cfg(all(test, windows))]
#[test]
fn client_can_connect_before_accept() {
    let path = windows_pipe_path(&format!("early-client-{}", std::process::id()));
    let listener = bind(&path).unwrap();
    let mut client = IpcStream::connect(&path).unwrap();
    let mut server = listener.accept().unwrap();
    server.write_all(b"hello").unwrap();
    server.try_clone().unwrap().write_all(b"!").unwrap();
    let mut message = [0; 6];
    client.read_exact(&mut message).unwrap();
    assert_eq!(&message, b"hello!");
}
