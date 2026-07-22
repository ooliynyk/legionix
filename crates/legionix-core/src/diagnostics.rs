//! One-shot hardware and firmware inventory for support logs.
//!
//! Both `legionixd` and the desktop app call this at startup. Keeping it in
//! core means support logs describe the kernel interfaces, not just UI state.

use std::fmt::Write;
use std::path::Path;

use crate::{attributes, firmware::profile::ProfileInterface, wmi_bridge};

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path.as_ref())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|e| format!("<unavailable: {e}>"))
}

fn exists(path: impl AsRef<Path>) -> &'static str {
    if path.as_ref().exists() {
        "present"
    } else {
        "absent"
    }
}

fn hwmon_inventory(out: &mut String) {
    let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") else {
        let _ = writeln!(out, "hwmon: <cannot enumerate>");
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let mut fans = Vec::new();
        if let Ok(files) = std::fs::read_dir(&path) {
            for file in files.flatten() {
                let key = file.file_name().to_string_lossy().to_string();
                if key.starts_with("fan") && key.ends_with("_input") {
                    fans.push(format!("{key}={}", read(file.path())));
                }
            }
        }
        fans.sort();
        let fans = if fans.is_empty() {
            "no fan_input".into()
        } else {
            fans.join(", ")
        };
        let _ = writeln!(
            out,
            "hwmon {}: name={}; {fans}",
            entry.file_name().to_string_lossy(),
            read(path.join("name"))
        );
    }
}

fn power_supply_inventory(out: &mut String) {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else {
        let _ = writeln!(out, "power_supply: <cannot enumerate>");
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let _ = writeln!(
            out,
            "power_supply {}: type={}; status={}; capacity={}",
            entry.file_name().to_string_lossy(),
            read(path.join("type")),
            read(path.join("status")),
            read(path.join("capacity"))
        );
    }
}

/// Emit one detailed inventory without flooding logs on periodic sampling.
pub fn log_startup_inventory(process: &str) {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "=== legionix core/HAL diagnostic inventory ({process}) ==="
    );
    let _ = writeln!(out, "kernel={}", read("/proc/sys/kernel/osrelease"));
    for field in [
        "sys_vendor",
        "product_name",
        "product_version",
        "bios_version",
        "ec_firmware_release",
    ] {
        let _ = writeln!(
            out,
            "dmi.{field}={}",
            read(format!("/sys/class/dmi/id/{field}"))
        );
    }
    for name in [
        "lenovo_wmi_gamezone",
        "lenovo_wmi_other",
        "ideapad_laptop",
        "legionix_wmi_bridge",
    ] {
        let _ = writeln!(
            out,
            "module.{name}={}",
            exists(format!("/sys/module/{name}"))
        );
    }
    for endpoint in [
        "rapid_charge",
        "fn_lock",
        "camera_power",
        "conservation_mode",
    ] {
        let path = format!("/sys/bus/platform/devices/VPC2004:00/{endpoint}");
        let _ = writeln!(
            out,
            "ideapad_laptop.{endpoint}: {}; value={}",
            exists(&path),
            read(&path)
        );
    }
    match ProfileInterface::discover() {
        Ok(profile) => match profile.current() {
            Ok(current) => {
                let _ = writeln!(
                    out,
                    "platform_profile: current={current}; choices={}",
                    profile.choices.join(",")
                );
            }
            Err(e) => {
                let _ = writeln!(out, "platform_profile: current read failed: {e}");
            }
        },
        Err(e) => {
            let _ = writeln!(out, "platform_profile: unavailable: {e}");
        }
    }
    match attributes::list() {
        Ok(attrs) => {
            let _ = writeln!(out, "firmware_attributes: {} exposed", attrs.len());
            for a in attrs {
                let _ = writeln!(
                    out,
                    "  attr {}: current={}; range={}..{}; default={}; increment={:?}",
                    a.name, a.current, a.min, a.max, a.default, a.increment
                );
            }
        }
        Err(e) => {
            let _ = writeln!(out, "firmware_attributes: unavailable: {e}");
        }
    }
    let _ = writeln!(
        out,
        "wmi_bridge.sysfs={}",
        if wmi_bridge::available() {
            "present"
        } else {
            "absent"
        }
    );
    if wmi_bridge::available() {
        let _ = writeln!(
            out,
            "wmi_bridge.gpu_working_modes={:?}",
            wmi_bridge::supported_gpu_modes()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.gpu_working_mode={:?}",
            wmi_bridge::get_gpu_mode()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.gpu_mode_status={:?}",
            wmi_bridge::get_gpu_mode_status()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.fan_curve={:?}",
            wmi_bridge::get_fan_curve()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.fan_max_rpm={:?}",
            wmi_bridge::get_fan_max_rpm()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.fan_tables={:?}",
            wmi_bridge::get_fan_tables()
        );
    }
    hwmon_inventory(&mut out);
    power_supply_inventory(&mut out);
    log::info!("{out}");
}
