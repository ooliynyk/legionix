//! Toggles exposed by the `ideapad_laptop` platform driver: rapid-charge,
//! Fn-lock, camera-power, and battery conservation mode. All probe at runtime
//! and return `None` (or `Error::NotFound`) when the corresponding sysfs node
//! is absent — Legion generations vary in which knobs land.

use std::{
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

use crate::error::{Error, Result, read_i64, write_str};

const VPC: &str = "/sys/bus/platform/devices/VPC2004:00";

fn node(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(VPC).join(name);
    if p.exists() {
        Some(p)
    } else {
        log::debug!("ideapad_laptop endpoint unavailable: {}", p.display());
        None
    }
}

/// Newer Legion firmware exposes the physical camera switch through the
/// Lenovo WMI camera input driver. Some distributions ship that driver but
/// do not autoload it because the WMI device has no modalias match. Loading
/// it from the privileged daemon makes the hardware event path available
/// without asking users to run modprobe manually. A missing/blocked module is
/// logged and the legacy VPC endpoint remains usable as a fallback.
fn ensure_camera_wmi_driver() {
    if Path::new("/sys/module/lenovo_wmi_camera").exists() {
        return;
    }
    match Command::new("modprobe").arg("lenovo_wmi_camera").output() {
        Ok(output) if output.status.success() => {
            log::info!("lenovo_wmi_camera loaded for physical camera privacy events");
        }
        Ok(output) => log::warn!(
            "lenovo_wmi_camera unavailable; modprobe failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => log::warn!("lenovo_wmi_camera probe failed: {error}"),
    }
}

/// Write a boolean VPC setting and require the EC to expose the requested
/// value back. Lenovo firmware often accepts a sysfs write before applying it
/// (or silently ignores it), so a successful `write(2)` is not a success
/// verdict for user-facing controls.
fn set_bool_verified(name: &'static str, path: &Path, enabled: bool) -> Result<()> {
    let want = i64::from(enabled);
    log::info!(
        "ideapad_laptop: set {name}={enabled}; path={}",
        path.display()
    );
    write_str(path, if enabled { "1" } else { "0" })?;

    const READBACK_ATTEMPTS: u8 = 8;
    const READBACK_DELAY: Duration = Duration::from_millis(125);
    let mut observed = read_i64(path);
    for attempt in 1..=READBACK_ATTEMPTS {
        if observed.as_ref().is_ok_and(|got| *got == want) {
            log::info!(
                "ideapad_laptop: {name} verified={enabled}; attempt={attempt}/{READBACK_ATTEMPTS}"
            );
            return Ok(());
        }
        if attempt < READBACK_ATTEMPTS {
            log::debug!(
                "ideapad_laptop: {name} read-back pending; requested={want}; attempt={attempt}/{READBACK_ATTEMPTS}; observed={observed:?}"
            );
            thread::sleep(READBACK_DELAY);
            observed = read_i64(path);
        }
    }
    let detail =
        format!("{name} requested={want}; read_back={observed:?}; attempts={READBACK_ATTEMPTS}");
    log::warn!("ideapad_laptop: firmware did not apply write; {detail}");
    Err(Error::NotApplied(detail))
}

// ── rapid_charge ──────────────────────────────────────────────────────────

pub fn rapid_charge() -> Result<Option<bool>> {
    let Some(p) = node("rapid_charge") else {
        return Ok(None);
    };
    Ok(Some(read_i64(&p)? == 1))
}

pub fn set_rapid_charge(enabled: bool) -> Result<()> {
    let p = node("rapid_charge").ok_or(Error::NotFound("rapid_charge"))?;
    set_bool_verified("rapid_charge", &p, enabled)
}

// ── fn_lock ───────────────────────────────────────────────────────────────

pub fn fn_lock() -> Result<Option<bool>> {
    let Some(p) = node("fn_lock") else {
        return Ok(None);
    };
    Ok(Some(read_i64(&p)? == 1))
}

pub fn set_fn_lock(enabled: bool) -> Result<()> {
    let p = node("fn_lock").ok_or(Error::NotFound("fn_lock"))?;
    set_bool_verified("fn_lock", &p, enabled)
}

// ── camera_power ──────────────────────────────────────────────────────────

pub fn camera_power() -> Result<Option<bool>> {
    ensure_camera_wmi_driver();
    let Some(p) = node("camera_power") else {
        return Ok(None);
    };
    Ok(Some(read_i64(&p)? == 1))
}

pub fn set_camera_power(enabled: bool) -> Result<()> {
    ensure_camera_wmi_driver();
    let p = node("camera_power").ok_or(Error::NotFound("camera_power"))?;
    set_bool_verified("camera_power", &p, enabled)
}

// ── conservation_mode ─────────────────────────────────────────────────────

fn conservation_node() -> Result<PathBuf> {
    let path = PathBuf::from(VPC).join("conservation_mode");
    if path.exists() {
        Ok(path)
    } else {
        Err(Error::NotFound("conservation_mode (ideapad_laptop)"))
    }
}

pub fn conservation() -> Result<bool> {
    Ok(read_i64(&conservation_node()?)? == 1)
}

/// Requires root.
pub fn set_conservation(enabled: bool) -> Result<()> {
    let path = conservation_node()?;
    set_bool_verified("conservation_mode", &path, enabled)
}
