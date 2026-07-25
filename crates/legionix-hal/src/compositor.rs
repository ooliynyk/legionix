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
use std::process::Command;
use std::time::SystemTime;

use crate::gpu::{GpuKind, discover};

const ENV_FILE_NAME: &str = "50-legionix-igpu-primary.conf";
/// Path Xorg reads at server start — writing here needs root so the
/// daemon does it. Filename uses `20-` prefix to sort before typical
/// nvidia autoconfig which lives at 30- or later.
pub const XORG_CONF_PATH: &str = "/etc/X11/xorg.conf.d/20-legionix-igpu-primary.conf";

/// Compositor families and whether our env-file approach lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositorKind {
    /// KDE Plasma — reads `KWIN_DRM_DEVICES` on start.
    Kde,
    /// wlroots-based (Sway, Hyprland, river, Wayfire) — reads
    /// `WLR_DRM_DEVICES`.
    Wlroots,
    /// GNOME / Mutter — picks primary GPU via udev, no env override.
    /// Our env file is a no-op on this stack.
    Gnome,
    /// Anything we don't recognise. Ships the file anyway — worst case
    /// the comp ignores it.
    Other,
}

impl CompositorKind {
    /// True when the compositor actually reads the env vars our file
    /// writes. False → the toggle is misleading, UI should warn.
    fn supports_wayland_env_pinning(self) -> bool {
        matches!(self, Self::Kde | Self::Wlroots)
    }
}

/// True when the iGPU-primary toggle actually does something on this
/// session. Wayland-only compositors like Mutter ignore the env vars,
/// but on X11 the xorg.conf.d OutputClass path works for any DE — so
/// the toggle stays useful for X11+GNOME users too.
pub fn igpu_primary_supported() -> bool {
    let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    if session_type.eq_ignore_ascii_case("x11") {
        return true;
    }
    detect_compositor().supports_wayland_env_pinning()
}

/// Best-effort detection from `XDG_CURRENT_DESKTOP` (the freedesktop
/// spec's canonical answer). Fine on real user sessions — `systemd-logind`
/// / display-manager set it consistently across distros.
pub fn detect_compositor() -> CompositorKind {
    let raw = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let up = raw.to_uppercase();
    // Compositor names as they appear in XDG_CURRENT_DESKTOP.
    if up.contains("KDE") || up.contains("PLASMA") {
        CompositorKind::Kde
    } else if up.contains("SWAY")
        || up.contains("HYPRLAND")
        || up.contains("RIVER")
        || up.contains("WAYFIRE")
    {
        CompositorKind::Wlroots
    } else if up.contains("GNOME") {
        CompositorKind::Gnome
    } else {
        CompositorKind::Other
    }
}

fn env_file_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("environment.d"))
}

fn env_file_path() -> Option<PathBuf> {
    env_file_dir().map(|d| d.join(ENV_FILE_NAME))
}

/// Absolute `/dev/dri/cardN` path for the first integrated GPU we can
/// find. Written into KWIN_DRM_DEVICES / WLR_DRM_DEVICES so the
/// compositor binds to the iGPU on session start.
///
/// We deliberately resolve the by-path symlink to the concrete
/// `/dev/dri/cardN` — both KWin and wlroots parse these env vars with
/// `:` as the multi-device separator, so a by-path value like
/// `/dev/dri/by-path/pci-0000:06:00.0-card` gets split into three
/// junk fragments and the Wayland session refuses to start.
pub fn igpu_drm_path() -> Option<PathBuf> {
    let igpu = discover()
        .into_iter()
        .find(|g| g.kind() == GpuKind::Integrated)?;
    let by_path = PathBuf::from(format!("/dev/dri/by-path/pci-{}-card", igpu.id()));
    // Canonicalize follows the symlink to /dev/dri/cardN. Fall back to
    // the raw symlink only if canonicalization fails — unlikely, but
    // better than returning nothing.
    Some(std::fs::canonicalize(&by_path).unwrap_or(by_path))
}

/// True when the env file currently exists — the toggle's ON state.
/// Cheap enough to call every sensor refresh.
pub fn igpu_primary_enabled() -> bool {
    env_file_path().is_some_and(|p| p.exists())
}

fn session_leader_started_at() -> Option<SystemTime> {
    let session = std::env::var("XDG_SESSION_ID").ok()?;
    let output = Command::new("loginctl")
        .args(["show-session", &session, "--property=Leader", "--value"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let pid = String::from_utf8(output.stdout)
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()?;
    std::fs::metadata(format!("/proc/{pid}"))
        .ok()?
        .modified()
        .ok()
}

fn pin_was_loaded_for_session(file_modified: SystemTime, session_started: SystemTime) -> bool {
    file_modified <= session_started
}

/// True when the current login session started after the iGPU pin file was
/// written. The file's existence is desired state; this read-back separates
/// that from whether the already-running compositor could have loaded it.
pub fn igpu_primary_applied() -> bool {
    let Some(path) = env_file_path() else {
        return false;
    };
    let Some(file_modified) = std::fs::metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
    else {
        return false;
    };
    session_leader_started_at()
        .is_some_and(|session_started| pin_was_loaded_for_session(file_modified, session_started))
}

/// Body of the Xorg `OutputClass` config that tells Xorg to ignore the
/// discrete GPU entirely (no probe, no fd held), and to prefer any
/// AMD/Intel iGPU as primary. Matches by kernel driver name so we
/// stay model-agnostic.
pub fn xorg_conf_body() -> String {
    "# legionix — X11 side of the iGPU-primary toggle.\n\
     # Tells Xorg to skip Nvidia entirely so it never opens /dev/nvidia*,\n\
     # letting the kernel PM sink the card into D3cold. iGPU (amdgpu /\n\
     # i915 / xe / radeon / nouveau) is picked as primary automatically.\n\
     # Delete this file (or flip the toggle off in Settings) to revert.\n\
     Section \"OutputClass\"\n\
     \tIdentifier \"legionix-dgpu-ignore\"\n\
     \tMatchDriver \"nvidia-drm\"\n\
     \tOption \"IgnoreDevice\" \"true\"\n\
     EndSection\n\
     \n\
     Section \"OutputClass\"\n\
     \tIdentifier \"legionix-igpu-primary\"\n\
     \tMatchDriver \"amdgpu|i915|xe|radeon\"\n\
     \tOption \"PrimaryGPU\" \"true\"\n\
     EndSection\n"
        .to_string()
}

/// True when the Xorg config file currently exists.
pub fn xorg_igpu_primary_enabled() -> bool {
    std::path::Path::new(XORG_CONF_PATH).exists()
}

/// Write / remove the Xorg config. Requires root — daemon calls it via
/// a polkit-gated D-Bus method. GUI paths keep going through the user
/// environment.d file for the Wayland side.
pub fn set_xorg_igpu_primary(enabled: bool) -> std::io::Result<()> {
    let path = std::path::Path::new(XORG_CONF_PATH);
    log::info!(
        "xorg iGPU-primary request={enabled}; path={}",
        path.display()
    );
    if !enabled {
        let result = match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        log::info!(
            "xorg iGPU-primary result={result:?}; enabled_after={}",
            xorg_igpu_primary_enabled()
        );
        return result;
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let result = fs::write(path, xorg_conf_body());
    log::info!(
        "xorg iGPU-primary result={result:?}; enabled_after={}",
        xorg_igpu_primary_enabled()
    );
    result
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
    log::info!(
        "session iGPU-primary request={enabled}; compositor={:?}; path={}",
        detect_compositor(),
        path.display()
    );
    if !enabled {
        let file_res = match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        // Also unset from the live `systemd --user` env so next login
        // starts clean without needing a reboot. Best-effort: failure
        // is non-fatal (worst case user reboots to clear it).
        let _ = std::process::Command::new("systemctl")
            .args([
                "--user",
                "unset-environment",
                "KWIN_DRM_DEVICES",
                "WLR_DRM_DEVICES",
            ])
            .status();
        log::info!(
            "session iGPU-primary result={file_res:?}; enabled_after={}",
            igpu_primary_enabled()
        );
        file_res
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
        let write_res = fs::write(&path, body);
        // Push into the live systemd-user env too so the next login
        // (without a reboot) picks up the fresh path.
        let drm_str = drm.to_string_lossy().into_owned();
        let _ = std::process::Command::new("systemctl")
            .args([
                "--user",
                "set-environment",
                &format!("KWIN_DRM_DEVICES={drm_str}"),
                &format!("WLR_DRM_DEVICES={drm_str}"),
            ])
            .status();
        log::info!(
            "session iGPU-primary result={write_res:?}; enabled_after={}; drm={}",
            igpu_primary_enabled(),
            drm.display()
        );
        write_res
    }
}

#[cfg(test)]
mod tests {
    use super::pin_was_loaded_for_session;
    use std::time::{Duration, SystemTime};

    #[test]
    fn igpu_pin_is_pending_only_when_written_after_session_start() {
        let session = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        assert!(pin_was_loaded_for_session(
            SystemTime::UNIX_EPOCH + Duration::from_secs(99),
            session
        ));
        assert!(!pin_was_loaded_for_session(
            SystemTime::UNIX_EPOCH + Duration::from_secs(101),
            session
        ));
    }
}
