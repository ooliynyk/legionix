//! Single-instance guard over a Unix socket in the runtime dir. The first
//! process listens; later launches connect, send "show" and exit — so clicking
//! the launcher again just raises the existing window instead of spawning a
//! second tray icon.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

fn socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("legionix.sock")
}

/// Returns the listener if this is the primary instance. If another instance
/// already owns the socket, sends "show" to it and returns `None`.
pub fn acquire() -> Option<UnixListener> {
    let path = socket_path();

    if let Ok(mut s) = UnixStream::connect(&path) {
        if let Err(e) = s.write_all(b"show") {
            log::warn!("single-instance: notify existing primary failed: {e}");
        }
        return None; // primary is alive and was notified
    }

    // Either no primary, or a stale socket left by a crash — reclaim it.
    if let Err(e) = std::fs::remove_file(&path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("single-instance: remove stale socket {path:?} failed: {e}");
    }
    match UnixListener::bind(&path) {
        Ok(l) => Some(l),
        Err(e) => {
            log::warn!("single-instance: bind {path:?} failed: {e}");
            None
        }
    }
}

/// Serve activation requests: every incoming "show" invokes `on_show`.
pub fn serve<F: Fn() + Send + 'static>(listener: UnixListener, on_show: F) {
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 8];
            if stream.read(&mut buf).map(|n| n > 0).unwrap_or(false) {
                on_show();
            }
        }
    });
}
