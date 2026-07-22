//! Session-level compositor tuning — currently just the "force iGPU as
//! primary" toggle. Lives here (not in `legionix-core`) so both the GUI
//! and any future headless CLI can drive it.
//!
//! The mechanism: write a `systemd --user` environment.d file that pins
//! both KWin's and wlroots' primary DRM device to the integrated GPU.
//! Mutter picks primary GPU via udev at compositor start and doesn't
//! expose an env-override, so on pure GNOME this is a no-op — we still
//! ship the file, harmless if the compositor ignores it.

use std::fs;
use std::path::PathBuf;

use crate::gpu::{GpuKind, discover};

const ENV_FILE_NAME: &str = "50-legionix-igpu-primary.conf";

fn env_file_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("environment.d"))
}

fn env_file_path() -> Option<PathBuf> {
    env_file_dir().map(|d| d.join(ENV_FILE_NAME))
}

/// The `/dev/dri/by-path/pci-<PCI>-card` symlink for the first
/// integrated GPU we can find. Used as the KWIN_DRM_DEVICES /
/// WLR_DRM_DEVICES value so the compositor binds to the iGPU instead
/// of probing the dGPU at session start.
pub fn igpu_drm_path() -> Option<PathBuf> {
    let igpu = discover()
        .into_iter()
        .find(|g| g.kind() == GpuKind::Integrated)?;
    Some(PathBuf::from(format!(
        "/dev/dri/by-path/pci-{}-card",
        igpu.id()
    )))
}

/// True when the env file currently exists — the toggle's ON state.
/// Cheap enough to call every sensor refresh.
pub fn igpu_primary_enabled() -> bool {
    env_file_path().is_some_and(|p| p.exists())
}

/// Write / remove the env-file that pins the compositor to the iGPU on
/// the next login. No side-effects on the currently-running session —
/// systemd --user reads this dir only at startup.
pub fn set_igpu_primary(enabled: bool) -> std::io::Result<()> {
    let Some(path) = env_file_path() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no XDG_CONFIG_HOME / HOME",
        ));
    };
    if !enabled {
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    } else {
        let Some(drm) = igpu_drm_path() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no integrated GPU detected",
            ));
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Both env vars written — the compositor that isn't running
        // just ignores its neighbour. Comment header identifies the
        // owner so a user reading the file knows why it's there.
        let body = format!(
            "# legionix — pin compositor to the integrated GPU so the\n\
             # discrete GPU can go to D3cold when unused. Delete this\n\
             # file (or toggle off in Settings) to revert. Requires\n\
             # logout / login for the change to take effect.\n\
             KWIN_DRM_DEVICES={drm}\n\
             WLR_DRM_DEVICES={drm}\n",
            drm = drm.display()
        );
        fs::write(&path, body)
    }
}
