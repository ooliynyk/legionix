//! XDG autostart entry management (`~/.config/autostart/legionix-gui.desktop`).

use std::path::PathBuf;

const ENTRY: &str = "\
[Desktop Entry]
Type=Application
Name=legionix
Exec=legionix-gui
Icon=preferences-system-power
X-GNOME-Autostart-enabled=true
";

fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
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
        if let Some(dir) = p.parent() {
            if let Err(e) = std::fs::create_dir_all(dir) {
                eprintln!("autostart: create_dir_all({}) failed: {e}", dir.display());
                return false;
            }
        }
        if let Err(e) = std::fs::write(&p, ENTRY) {
            eprintln!("autostart: write({}) failed: {e}", p.display());
            return false;
        }
        p.exists()
    } else {
        match std::fs::remove_file(&p) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
            Err(e) => {
                eprintln!("autostart: remove({}) failed: {e}", p.display());
                false
            }
        }
    }
}
