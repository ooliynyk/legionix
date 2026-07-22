//! IPC with the GUI — mirror of `legionix-gui/src/single_instance.rs` so
//! the tray can activate an already-running window instead of spawning a
//! duplicate. `SOCKET` matches the path the GUI binds to.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;

const GUI_BIN: &str = "/usr/local/bin/legionix-gui";
const SOCKET_NAME: &str = "legionix.sock";

fn socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(SOCKET_NAME)
}

/// Bring an already-running GUI to the foreground, or spawn a fresh one.
/// The GUI's single_instance listener responds to any bytes on the socket.
pub fn open_window() {
    let path = socket_path();
    if let Ok(mut s) = UnixStream::connect(&path) {
        if let Err(e) = s.write_all(b"show") {
            log::warn!("gui socket write failed: {e}");
        }
        return;
    }
    // No existing instance — spawn one. `Command::spawn` inherits our env
    // (DISPLAY/WAYLAND_DISPLAY set by the login session) so the child has
    // everything it needs to render.
    match Command::new(GUI_BIN).spawn() {
        Ok(_) => log::info!("spawned {GUI_BIN}"),
        Err(e) => log::warn!("spawn {GUI_BIN}: {e}"),
    }
}

/// Kill the running GUI if any — used by the tray Quit action so both
/// processes exit together.
pub fn kill_gui() {
    let _ = Command::new("pkill").args(["-x", "legionix-gui"]).status();
}
