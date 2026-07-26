//! Session-level compositor tuning — currently just the "force iGPU as
//! primary" toggle. Lives here (not in `legionix-core`) so both the GUI
//! and any future headless CLI can drive it.
//!
//! Persistent state records only the desired integrated-GPU role and stable
//! PCI identity. A late systemd user-environment generator resolves that
//! intent to the current boot's `/dev/dri/cardN` for KWin, wlroots and
//! Aquamarine. Mutter and other auto-probing compositors ignore those vars.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::SystemTime;

use crate::gpu::{GpuKind, discover};
use crate::gpu_guard::{
    DRM_DEVICE_ENV_VARS, DrmTopology, GpuPrimaryIntent, LEGACY_USER_ENV_RELATIVE,
    SYSTEM_INTENT_PATH, USER_INTENT_RELATIVE,
};

/// Path Xorg reads at server start — writing here needs root so the
/// daemon does it. Filename uses `20-` prefix to sort before typical
/// nvidia autoconfig which lives at 30- or later.
pub const XORG_CONF_PATH: &str = crate::gpu_guard::XORG_CONF_PATH;

/// Compositor families and their supported primary-GPU selection ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompositorKind {
    /// KDE Plasma — reads `KWIN_DRM_DEVICES` on start.
    Kde,
    /// wlroots-based (Sway, river, Wayfire) — reads
    /// `WLR_DRM_DEVICES`.
    Wlroots,
    /// Aquamarine-based compositors such as Hyprland — reads
    /// `AQ_DRM_DEVICES`.
    Aquamarine,
    /// GNOME / Mutter — picks primary GPU via udev, no env override.
    /// Legionix uses an ephemeral udev preferred-primary tag.
    Gnome,
    /// Anything without a known, safe primary-GPU selection ABI.
    Other,
}

impl CompositorKind {
    /// False means the toggle would be misleading, so the UI should warn.
    fn supports_gpu_primary_policy(self) -> bool {
        matches!(
            self,
            Self::Kde | Self::Wlroots | Self::Aquamarine | Self::Gnome
        )
    }
}

/// True when the iGPU-primary toggle has a safe routing ABI for this session.
/// X11 is handled globally by Xorg. Mutter uses udev tags rather than the
/// explicit device variables used by KWin, wlroots and Aquamarine.
pub fn igpu_primary_supported() -> bool {
    let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    if session_type.eq_ignore_ascii_case("x11") {
        return true;
    }
    detect_compositor().supports_gpu_primary_policy()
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
    } else if up.contains("HYPRLAND") {
        CompositorKind::Aquamarine
    } else if up.contains("SWAY")
        || up.contains("RIVER")
        || up.contains("WAYFIRE")
        || up.contains("LABWC")
        || up.contains("CAGE")
        || up.contains("PHOSH")
    {
        CompositorKind::Wlroots
    } else if up.contains("GNOME") {
        CompositorKind::Gnome
    } else {
        CompositorKind::Other
    }
}

fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
}

fn env_file_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(LEGACY_USER_ENV_RELATIVE))
}

fn intent_file_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(USER_INTENT_RELATIVE))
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
    intent_file_path().is_some_and(|path| path.is_file())
        || env_file_path().is_some_and(|path| path.is_file())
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
    let Some(path) = intent_file_path()
        .filter(|path| path.is_file())
        .or_else(|| env_file_path().filter(|path| path.is_file()))
    else {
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
    std::path::Path::new(SYSTEM_INTENT_PATH).is_file()
        || std::path::Path::new(XORG_CONF_PATH).is_file()
}

/// Store or remove the system-wide Xorg iGPU-primary intent. The concrete
/// OutputClass file is materialized only while current topology proves that
/// an integrated GPU owns a connected display.
pub fn set_xorg_igpu_primary(enabled: bool) -> std::io::Result<()> {
    let path = std::path::Path::new(XORG_CONF_PATH);
    log::info!(
        "xorg iGPU-primary request={enabled}; path={}",
        path.display()
    );
    if !enabled {
        let intent_result = match fs::remove_file(SYSTEM_INTENT_PATH) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        };
        let config_result = match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        let mut result = intent_result.and(config_result);
        if result.is_ok()
            && let Ok(topology) = DrmTopology::scan()
        {
            let mut report = crate::gpu_guard::BootGuardReport::default();
            crate::gpu_guard::reconcile_mutter_policy(&topology, false, &mut report);
            for action in report.actions {
                log::info!("system GPU-primary reconciliation: {action}");
            }
            if !report.warnings.is_empty() {
                result = Err(std::io::Error::other(report.warnings.join("; ")));
            }
        }
        log::info!(
            "xorg iGPU-primary result={result:?}; enabled_after={}",
            xorg_igpu_primary_enabled()
        );
        return result;
    }
    let pci = integrated_gpu_pci();
    GpuPrimaryIntent { pci }.store(std::path::Path::new(SYSTEM_INTENT_PATH))?;
    let topology = DrmTopology::scan()?;
    let mut report = crate::gpu_guard::BootGuardReport::default();
    crate::gpu_guard::reconcile_system_xorg_intent(&topology, false, &mut report);
    crate::gpu_guard::reconcile_mutter_policy(&topology, false, &mut report);
    for action in report.actions {
        log::info!("xorg iGPU-primary reconciliation: {action}");
    }
    let result = if report.warnings.is_empty() {
        Ok(())
    } else {
        Err(std::io::Error::other(report.warnings.join("; ")))
    };
    log::info!(
        "xorg iGPU-primary result={result:?}; enabled_after={}",
        xorg_igpu_primary_enabled()
    );
    result
}

fn integrated_gpu_pci() -> Option<String> {
    discover()
        .into_iter()
        .find(|gpu| gpu.kind() == GpuKind::Integrated)
        .map(|gpu| gpu.id())
}

fn update_user_manager_environment(intent: Option<&GpuPrimaryIntent>) {
    let Ok(topology) = DrmTopology::scan() else {
        return;
    };
    let current_values: Vec<_> = DRM_DEVICE_ENV_VARS
        .iter()
        .map(|variable| (*variable, std::env::var(variable).ok()))
        .collect();
    let current_refs: Vec<_> = current_values
        .iter()
        .map(|(variable, value)| (*variable, value.as_deref()))
        .collect();
    let plan = crate::gpu_guard::environment_plan(&topology, intent, &current_refs);
    if !plan.assignments.is_empty() {
        let mut command = std::process::Command::new("systemctl");
        command.args(["--user", "set-environment"]);
        for (variable, value) in plan.assignments {
            command.arg(format!("{variable}={value}"));
        }
        let _ = command.status();
    }
    let _ = std::process::Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
}

/// Store or remove the desired integrated-GPU role. The current `cardN` is
/// resolved by the installed user environment generator at every login.
pub fn set_igpu_primary(enabled: bool) -> std::io::Result<()> {
    let Some(intent_path) = intent_file_path() else {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no HOME"));
    };
    log::info!(
        "session iGPU-primary request={enabled}; compositor={:?}; path={}",
        detect_compositor(),
        intent_path.display()
    );
    if !enabled {
        let intent_result = match fs::remove_file(&intent_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        let legacy_result = match env_file_path().map(fs::remove_file) {
            Some(Ok(())) | None => Ok(()),
            Some(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Some(Err(error)) => Err(error),
        };
        let mut command = std::process::Command::new("systemctl");
        command.args(["--user", "unset-environment"]);
        command.args(DRM_DEVICE_ENV_VARS);
        let _ = command.status();
        let file_res = intent_result.and(legacy_result);
        log::info!(
            "session iGPU-primary result={file_res:?}; enabled_after={}",
            igpu_primary_enabled()
        );
        file_res
    } else {
        let Some(pci) = integrated_gpu_pci() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no integrated GPU detected",
            ));
        };
        let intent = GpuPrimaryIntent { pci: Some(pci) };
        let write_res = intent.store(&intent_path);
        if write_res.is_ok() {
            if let Some(legacy) = env_file_path() {
                let _ = fs::remove_file(legacy);
            }
            update_user_manager_environment(Some(&intent));
        }
        log::info!(
            "session iGPU-primary result={write_res:?}; enabled_after={}; pci={}",
            igpu_primary_enabled(),
            intent.pci.as_deref().unwrap_or_default()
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
