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

    if UnixStream::connect(&path)
        .map(|mut s| {
            let _ = s.write_all(b"show");
        })
        .is_ok()
    {
        return None; // primary is alive and was notified
    }

    // Either no primary, or a stale socket left by a crash — reclaim it.
    let _ = std::fs::remove_file(&path);
    UnixListener::bind(&path).ok()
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
