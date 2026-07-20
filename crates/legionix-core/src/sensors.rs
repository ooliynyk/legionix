//! Read-only telemetry: temperatures, fan speeds, AC/battery state.
//!
//! Fan speeds: the `yogafan` hwmon driver misreads this model — it treats the
//! EC fan *level* as raw RPM and floors anything below ~50, so low-to-mid fan
//! speeds show as 0. When we can reach the EC directly (root + acpi_call) we
//! read the real levels; otherwise we fall back to yogafan.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{read_i64, read_trimmed, Result};

const HWMON_DIR: &str = "/sys/class/hwmon";
const FAN_LEVEL_TO_RPM: i64 = 100;
const ACPI_CALL: &str = "/proc/acpi/call";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub cpu_temp_c: Option<i64>,
    pub gpu_temp_c: Option<i64>,
    pub nvme_temp_c: Option<i64>,
    pub fan1_rpm: Option<i64>,
    pub fan2_rpm: Option<i64>,
    pub ac_online: Option<bool>,
    pub battery_percent: Option<i64>,
    pub battery_conservation: Option<bool>,
}

fn hwmon_by_name(wanted: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(HWMON_DIR).ok()?.flatten() {
        let dir = entry.path();
        if read_trimmed(&dir.join("name")).ok().as_deref() == Some(wanted) {
            return Some(dir);
        }
    }
    None
}

fn temp_c(dir: &Path, input: &str) -> Option<i64> {
    read_i64(&dir.join(input)).ok().map(|v| v / 1000)
}

/// Read one EC ACPI value via acpi_call, e.g. `\_SB.PCI0.LPC0.EC0.FANS`.
/// Requires root and the `acpi_call` module; returns None otherwise.
fn ec_read(method: &str) -> Option<i64> {
    std::fs::write(ACPI_CALL, method).ok()?;
    let out = std::fs::read_to_string(ACPI_CALL).ok()?;
    let s = out.trim_end_matches('\0').trim();
    let hex = s.strip_prefix("0x")?;
    i64::from_str_radix(hex, 16).ok()
}

/// True fan RPM read straight from the EC (level × 100). None when the EC is
/// unreachable (not root / acpi_call missing / error result).
fn ec_fan_rpm() -> Option<(i64, i64)> {
    let f1 = ec_read("\\_SB.PCI0.LPC0.EC0.FANS")?;
    let f2 = ec_read("\\_SB.PCI0.LPC0.EC0.FA2S").unwrap_or(0);
    Some((f1 * FAN_LEVEL_TO_RPM, f2 * FAN_LEVEL_TO_RPM))
}

pub fn snapshot() -> Result<Snapshot> {
    let mut snap = Snapshot::default();

    if let Some(dir) = hwmon_by_name("k10temp") {
        snap.cpu_temp_c = temp_c(&dir, "temp1_input");
    }
    if let Some(dir) = hwmon_by_name("amdgpu") {
        snap.gpu_temp_c = temp_c(&dir, "temp1_input");
    }
    if let Some(dir) = hwmon_by_name("nvme") {
        snap.nvme_temp_c = temp_c(&dir, "temp1_input");
    }
    // prefer the EC (accurate across the whole range); fall back to yogafan
    if let Some((f1, f2)) = ec_fan_rpm() {
        snap.fan1_rpm = Some(f1);
        snap.fan2_rpm = Some(f2);
    } else if let Some(dir) = hwmon_by_name("yogafan") {
        snap.fan1_rpm = read_i64(&dir.join("fan1_input"))
            .ok()
            .map(|v| v * FAN_LEVEL_TO_RPM);
        snap.fan2_rpm = read_i64(&dir.join("fan2_input"))
            .ok()
            .map(|v| v * FAN_LEVEL_TO_RPM);
    }

    snap.ac_online = read_i64(&PathBuf::from("/sys/class/power_supply/ADP0/online"))
        .ok()
        .map(|v| v == 1);
    snap.battery_percent = read_i64(&PathBuf::from("/sys/class/power_supply/BAT0/capacity")).ok();
    snap.battery_conservation = crate::battery::conservation().ok();

    Ok(snap)
}
