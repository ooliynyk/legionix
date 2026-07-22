//! IPC with the GUI — mirror of `legionix-gui/src/single_instance.rs` so
//! the tray can activate an already-running window instead of spawning a
//! duplicate. `SOCKET` matches the path the GUI binds to.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Command;

const SOCKET_NAME: &str = "legionix.sock";

fn socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(SOCKET_NAME)
}

/// Locate the GUI binary — sibling of the current executable first
/// (dev builds, out-of-tree installs), then plain PATH lookup so
/// /usr/local/bin/, /usr/bin/ etc. all just work.
fn gui_bin() -> std::ffi::OsString {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("legionix-gui")))
        .filter(|p| p.exists())
        .map(|p| p.into_os_string())
        .unwrap_or_else(|| "legionix-gui".into())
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
    let bin = gui_bin();
    // `setsid` detaches the GUI so it survives us — a tray-Quit or crash
    // wouldn't take the user's open window down through SIGHUP.
    match Command::new("setsid").arg(&bin).spawn() {
        Ok(_) => log::info!("spawned {} via setsid", bin.to_string_lossy()),
        Err(e) => log::warn!("spawn {}: {e}", bin.to_string_lossy()),
    }
}

/// Kill the running GUI if any — used by the tray Quit action so both
/// processes exit together.
pub fn kill_gui() {
    let _ = Command::new("pkill").args(["-x", "legionix-gui"]).status();
}
