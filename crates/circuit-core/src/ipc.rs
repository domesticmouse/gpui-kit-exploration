use crate::command::{Request, Response};
use anyhow::{Context, Result, bail};
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// macOS `struct sockaddr_un::sun_path` is 104 bytes including NUL terminator.
pub const MAX_MACOS_SUN_PATH_BYTES: usize = 103;
pub const IPC_SOCK_ENV: &str = "GPUI_CIRCUIT_SOCK";

/// Resolve the local AF_UNIX socket path, guaranteeing `< 104` bytes for macOS `sun_path`.
pub fn resolve_socket_path(override_path: Option<&Path>) -> PathBuf {
    if let Some(path) = override_path {
        return path.to_path_buf();
    }
    if let Ok(env_path) = std::env::var(IPC_SOCK_ENV)
        && !env_path.trim().is_empty()
    {
        return PathBuf::from(env_path);
    }

    let candidate = if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR")
        && !xdg.trim().is_empty()
    {
        PathBuf::from(xdg).join("circuit-proto").join("ipc.sock")
    } else if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("circuit-proto")
            .join("ipc.sock")
    } else {
        PathBuf::from("/tmp/circuit-proto/ipc.sock")
    };

    if candidate.as_os_str().as_encoded_bytes().len() <= MAX_MACOS_SUN_PATH_BYTES {
        candidate
    } else {
        let user = std::env::var("USER").unwrap_or_else(|_| "local".to_string());
        PathBuf::from(format!("/tmp/circuit-proto-{user}/ipc.sock"))
    }
}

/// Ensure the socket's parent directory exists with mode `0o700`.
pub fn ensure_socket_dir(sock_path: &Path) -> Result<()> {
    let bytes_len = sock_path.as_os_str().as_encoded_bytes().len();
    if bytes_len > MAX_MACOS_SUN_PATH_BYTES {
        bail!(
            "IPC socket path '{}' is {} bytes (exceeds macOS 103-byte sun_path limit)",
            sock_path.display(),
            bytes_len
        );
    }
    if let Some(parent) = sock_path.parent()
        && !parent.as_os_str().is_empty()
    {
        if !parent.exists() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
                .with_context(|| format!("failed to create socket dir {}", parent.display()))?;
        }
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Acquire a race-free exclusive lock on sibling `ipc.lock` using Rust 1.89+ `File::try_lock()`.
/// Returns `Ok(Some(lock_file))` when this process is the sole owner (and safely unlinks any stale socket).
/// Returns `Ok(None)` if another live GUI instance already holds the lock.
pub fn acquire_ipc_lock(sock_path: &Path) -> Result<Option<File>> {
    ensure_socket_dir(sock_path)?;
    let lock_path = sock_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("ipc.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open IPC lockfile {}", lock_path.display()))?;

    match lock_file.try_lock() {
        Ok(()) => {
            // Safe to remove any stale socket file left by a crashed prior instance.
            let _ = fs::remove_file(sock_path);
            Ok(Some(lock_file))
        }
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => {
            Err(err).with_context(|| format!("failed to lock {}", lock_path.display()))
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IpcClientError {
    #[error("GUI IPC socket is not available at {path}: {source}")]
    NotRunning {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("IPC I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("IPC protocol JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Send one NDJSON `Request` to the running GUI over `AF_UNIX` and read one NDJSON `Response` line.
pub fn send_ipc_request(sock_path: &Path, request: &Request) -> std::result::Result<Response, IpcClientError> {
    let mut stream = UnixStream::connect(sock_path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
            IpcClientError::NotRunning {
                path: sock_path.to_path_buf(),
                source: err,
            }
        }
        _ => IpcClientError::Io(err),
    })?;

    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;

    let mut payload = serde_json::to_string(request)?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        return Err(IpcClientError::Io(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "GUI closed IPC connection before sending a response",
        )));
    }
    let response: Response = serde_json::from_str(&line)?;
    Ok(response)
}
