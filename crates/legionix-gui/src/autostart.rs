//! XDG autostart entry management (`~/.config/autostart/legionix-gui.desktop`).

use std::path::PathBuf;

const ENTRY: &str = "\
[Desktop Entry]
Type=Application
Name=legionix
Exec=/usr/local/bin/legionix-gui
TryExec=/usr/local/bin/legionix-gui
Icon=preferences-system-power
X-GNOME-Autostart-enabled=true
";

fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/nonexistent"));
    base.join("autostart").join("legionix-gui.desktop")
}

pub fn enabled() -> bool {
    path().exists()
}

/// Enable/disable the autostart entry. Returns `true` if the state on disk
/// matches the requested state after the call.
pub fn set(enabled: bool) -> bool {
    let p = path();
    if enabled {
        if let Some(dir) = p.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            log::warn!("autostart: create_dir_all({}) failed: {e}", dir.display());
            return false;
        }
        if let Err(e) = std::fs::write(&p, ENTRY) {
            log::warn!("autostart: write({}) failed: {e}", p.display());
            return false;
        }
        p.exists()
    } else {
        match std::fs::remove_file(&p) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(e) => {
                log::warn!("autostart: remove({}) failed: {e}", p.display());
                false
            }
        }
    }
}
