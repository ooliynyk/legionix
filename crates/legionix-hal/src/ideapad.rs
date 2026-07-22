//! Toggles exposed by the `ideapad_laptop` platform driver: rapid-charge,
//! Fn-lock, camera-power, and battery conservation mode. All probe at runtime
//! and return `None` (or `Error::NotFound`) when the corresponding sysfs node
//! is absent — Legion generations vary in which knobs land.

use std::{path::PathBuf, thread, time::Duration};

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

// ── rapid_charge ──────────────────────────────────────────────────────────

pub fn rapid_charge() -> Option<bool> {
    let p = node("rapid_charge")?;
    read_i64(&p).ok().map(|v| v == 1)
}

pub fn set_rapid_charge(enabled: bool) -> Result<()> {
    let p = node("rapid_charge").ok_or(Error::NotFound("rapid_charge"))?;
    log::info!("ideapad_laptop: set rapid_charge={enabled}");
    write_str(&p, if enabled { "1" } else { "0" })
}

// ── fn_lock ───────────────────────────────────────────────────────────────

pub fn fn_lock() -> Option<bool> {
    let p = node("fn_lock")?;
    read_i64(&p).ok().map(|v| v == 1)
}

pub fn set_fn_lock(enabled: bool) -> Result<()> {
    let p = node("fn_lock").ok_or(Error::NotFound("fn_lock"))?;
    log::info!("ideapad_laptop: set fn_lock={enabled}");
    write_str(&p, if enabled { "1" } else { "0" })
}

// ── camera_power ──────────────────────────────────────────────────────────

pub fn camera_power() -> Option<bool> {
    let p = node("camera_power")?;
    read_i64(&p).ok().map(|v| v == 1)
}

pub fn set_camera_power(enabled: bool) -> Result<()> {
    let p = node("camera_power").ok_or(Error::NotFound("camera_power"))?;
    let want = i64::from(enabled);
    log::info!("ideapad_laptop: set camera_power={enabled}");
    write_str(&p, if enabled { "1" } else { "0" })?;
    // Firmware may acknowledge the VPC command before the EC updates the
    // value. Poll briefly, then distinguish a real no-op from a missing
    // endpoint or an I/O failure. The GUI can safely keep the control visible
    // while surfacing an actionable firmware-not-applied result.
    const READBACK_ATTEMPTS: u8 = 8;
    const READBACK_DELAY: Duration = Duration::from_millis(125);
    let mut observed = read_i64(&p);
    for attempt in 1..=READBACK_ATTEMPTS {
        if observed.as_ref().is_ok_and(|got| *got == want) {
            log::info!(
                "ideapad_laptop: camera_power verified={enabled}; attempt={attempt}/{READBACK_ATTEMPTS}"
            );
            return Ok(());
        }
        if attempt < READBACK_ATTEMPTS {
            log::debug!(
                "ideapad_laptop: camera_power read-back pending; requested={want}; attempt={attempt}/{READBACK_ATTEMPTS}; observed={observed:?}"
            );
            thread::sleep(READBACK_DELAY);
            observed = read_i64(&p);
        }
    }
    let detail = format!(
        "camera_power requested={want}; read_back={observed:?}; attempts={READBACK_ATTEMPTS}"
    );
    log::warn!("ideapad_laptop: camera_power firmware did not apply write; {detail}");
    Err(Error::NotApplied(detail))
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
    log::info!("ideapad_laptop: set conservation_mode={enabled}");
    write_str(&conservation_node()?, if enabled { "1" } else { "0" })
}
