//! Unix-socket single-instance guard so multiple `legionix-tray` processes
//! never coexist. Autostart, GUI-driven spawn, and manual launches all
//! converge on the same socket path; the second attempt to bind fails
//! and we exit quietly.

use std::os::unix::net::UnixListener;
use std::path::PathBuf;

fn socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("legionix-tray.sock")
}

/// Return `Some(listener)` when we're the sole tray for this session, or
/// `None` when another instance is already alive.
///
/// The listener is intentionally never `.accept()`ed — we just hold it
/// bound for the lifetime of the process. On our exit the kernel closes
/// the fd (which unlinks the bind but not the file); the next launch
/// probes with `connect()` first, so a stale socket file is fine — no
/// live listener means we're free to reclaim it.
pub fn acquire() -> Option<UnixListener> {
    let path = socket_path();
    if std::os::unix::net::UnixStream::connect(&path).is_ok() {
        return None; // live listener already there
    }
    let _ = std::fs::remove_file(&path);
    UnixListener::bind(&path).ok()
}
