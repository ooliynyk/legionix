//! Read-only telemetry: temperatures, fan speeds, AC/battery state.
//!
//! Note on fans: the `yogafan` hwmon driver reports the EC fan *level* in
//! units of 100 RPM (and only refreshes it in the performance/custom modes on
//! some firmware). We expose real RPM = value * 100.

use std::path::PathBuf;

use serde::Serialize;

use crate::error::{read_i64, read_trimmed, Result};

const HWMON_DIR: &str = "/sys/class/hwmon";
const FAN_LEVEL_TO_RPM: i64 = 100;

#[derive(Debug, Clone, Default, Serialize)]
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

fn temp_c(dir: &PathBuf, input: &str) -> Option<i64> {
    read_i64(&dir.join(input)).ok().map(|v| v / 1000)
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
    if let Some(dir) = hwmon_by_name("yogafan") {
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
    snap.battery_percent =
        read_i64(&PathBuf::from("/sys/class/power_supply/BAT0/capacity")).ok();
    snap.battery_conservation = crate::battery::conservation().ok();

    Ok(snap)
}
