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

pub fn set(enabled: bool) {
    let p = path();
    if enabled {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, ENTRY);
    } else {
        let _ = std::fs::remove_file(p);
    }
}
