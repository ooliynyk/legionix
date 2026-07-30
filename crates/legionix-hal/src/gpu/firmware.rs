//! Firmware working-mode endpoints of the platform bridge.
//!
//! A thin pass-through: the bridge already owns the transaction, the exact
//! read-back and the rollback contract. This module adds no policy, and in
//! particular no refusal of its own — firmware decides what it accepts.

use crate::wmi_bridge::{self, GpuMode as BridgeMode};

/// Raw mode values as the bridge sysfs endpoint expresses them.
pub fn available() -> bool {
    wmi_bridge::available()
}

pub fn supported_modes() -> std::io::Result<Vec<u32>> {
    wmi_bridge::supported_gpu_modes()
        .map(|modes| modes.into_iter().map(|mode| mode as u32).collect())
        .map_err(std::io::Error::other)
}

pub fn active_mode() -> std::io::Result<u32> {
    wmi_bridge::get_gpu_mode()
        .map(|mode| mode as u32)
        .map_err(std::io::Error::other)
}

/// Write and let the bridge verify. Errors are the firmware's verdict and are
/// passed through unchanged so the user sees what the hardware said.
pub fn write_mode(raw: u32) -> std::io::Result<()> {
    let mode = BridgeMode::from_raw(raw)
        .ok_or_else(|| std::io::Error::other(format!("unknown GPU mode {raw}")))?;
    wmi_bridge::set_gpu_mode(mode).map_err(std::io::Error::other)
}

/// Firmware hint asking BIOS to power the discrete GPU down when idle.
pub fn deactivate_discrete() -> std::io::Result<()> {
    wmi_bridge::deactivate_dgpu().map_err(std::io::Error::other)
}

pub fn deactivation_supported() -> bool {
    wmi_bridge::dgpu_deactivation_available()
}
