//! One-shot hardware and firmware inventory for support logs.
//!
//! Both `legionixd` and the desktop app call this at startup. Keeping it in
//! core means support logs describe the kernel interfaces, not just UI state.

use std::fmt::Write;
use std::path::Path;
use std::process::Command;

use crate::{attributes, firmware::profile::ProfileInterface, ideapad, wmi_bridge};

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

fn command_line(program: &str, args: &[&str]) -> String {
    match Command::new(program).args(args).output() {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().into()
        }
        Ok(output) => format!(
            "<failed: {}; {}>",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(e) => format!("<unavailable: {e}>"),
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
                if key.starts_with("fan")
                    && ["_input", "_target", "_min", "_max", "_div"]
                        .iter()
                        .any(|suffix| key.ends_with(suffix))
                {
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
            "power_supply {}: type={}; status={}; capacity={}; online={}; voltage_now={}; current_now={}; power_now={}; model={}; manufacturer={}",
            entry.file_name().to_string_lossy(),
            read(path.join("type")),
            read(path.join("status")),
            read(path.join("capacity")),
            read(path.join("online")),
            read(path.join("voltage_now")),
            read(path.join("current_now")),
            read(path.join("power_now")),
            read(path.join("model_name")),
            read(path.join("manufacturer")),
        );
    }
}

fn driver_name(path: impl AsRef<Path>) -> String {
    std::fs::read_link(path.as_ref())
        .ok()
        .and_then(|target| {
            target
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "<unbound>".into())
}

/// Report actual DRM bindings and runtime PM state. Product names and card
/// numbering are not stable across Legion models or firmware GPU modes.
fn drm_inventory(out: &mut String) {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        let _ = writeln!(out, "drm: <cannot enumerate>");
        return;
    };
    let mut cards: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix("card")
                .is_some_and(|suffix| !suffix.is_empty() && suffix.chars().all(char::is_numeric))
        })
        .collect();
    cards.sort_by_key(|entry| entry.file_name());
    for card in cards {
        let path = card.path();
        let device = path.join("device");
        let _ = writeln!(
            out,
            "drm {}: vendor={}; device={}; driver={}; runtime_status={}; power_control={}",
            card.file_name().to_string_lossy(),
            read(device.join("vendor")),
            read(device.join("device")),
            driver_name(device.join("driver")),
            read(device.join("power/runtime_status")),
            read(device.join("power/control")),
        );
    }
}

fn wmi_inventory(out: &mut String) {
    let root = Path::new("/sys/bus/wmi/drivers");
    let Ok(entries) = std::fs::read_dir(root) else {
        let _ = writeln!(out, "wmi.drivers: <cannot enumerate>");
        return;
    };
    let mut drivers: Vec<_> = entries.flatten().collect();
    drivers.sort_by_key(|entry| entry.file_name());
    for driver in drivers {
        let path = driver.path();
        let mut devices = Vec::new();
        if let Ok(children) = std::fs::read_dir(&path) {
            for child in children.flatten() {
                let name = child.file_name().to_string_lossy().to_string();
                if name != "module" && child.path().is_symlink() {
                    devices.push(name);
                }
            }
        }
        devices.sort();
        let listed = if devices.is_empty() {
            "<none>".into()
        } else {
            devices.join(",")
        };
        let _ = writeln!(
            out,
            "wmi.driver.{}: module={}; devices={listed}",
            driver.file_name().to_string_lossy(),
            driver_name(path.join("module")),
        );
    }
}

fn dkms_inventory(out: &mut String) {
    match Command::new("dkms").arg("status").output() {
        Ok(output) if output.status.success() => {
            let status = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let _ = writeln!(
                out,
                "dkms.status={}",
                if status.is_empty() {
                    "<no modules>"
                } else {
                    &status
                }
            );
        }
        Ok(output) => {
            let _ = writeln!(
                out,
                "dkms.status=<failed: {}; {}>",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Err(e) => {
            let _ = writeln!(out, "dkms.status=<unavailable: {e}>");
        }
    }
}

/// Newer kernels expose the raw capability-data tables through a read-only
/// `capdata` debugfs file. Do not depend on a particular kernel directory
/// name: discover the file shallowly and include it when present. Older
/// kernels simply have no such file.
fn capdata_debugfs_inventory(out: &mut String) {
    let root = Path::new("/sys/kernel/debug");
    let Ok(entries) = std::fs::read_dir(root) else {
        let _ = writeln!(out, "wmi.capdata_debugfs=<unavailable>");
        return;
    };
    let mut dumps = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(children) = std::fs::read_dir(&dir) else {
            continue;
        };
        for child in children.flatten() {
            if child.file_name() == "capdata" {
                dumps.push((child.path(), read(child.path())));
            }
        }
    }
    if dumps.is_empty() {
        let _ = writeln!(out, "wmi.capdata_debugfs=<not exposed by this kernel>");
        return;
    }
    dumps.sort_by(|left, right| left.0.cmp(&right.0));
    for (path, data) in dumps {
        let _ = writeln!(out, "wmi.capdata_debugfs.{}:\n{}", path.display(), data);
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
    let _ = writeln!(out, "boot_id={}", read("/proc/sys/kernel/random/boot_id"));
    let _ = writeln!(out, "kernel_cmdline={}", read("/proc/cmdline"));
    let _ = writeln!(out, "os_release={}", read("/etc/os-release"));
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
        "lenovo_wmi_capdata",
        "lenovo_wmi_other",
        "ideapad_laptop",
        "legionix_wmi_bridge",
        "nvidia",
        "nvidia_drm",
        "amdgpu",
    ] {
        let _ = writeln!(
            out,
            "module.{name}: {}; version={}; source={}",
            exists(format!("/sys/module/{name}")),
            command_line("modinfo", &["-F", "version", name]),
            command_line("modinfo", &["-F", "filename", name]),
        );
    }
    match ideapad::vpc_dir() {
        Ok(Some(dir)) => {
            let _ = writeln!(out, "ideapad_laptop.instance={}", dir.display());
            for endpoint in [
                "rapid_charge",
                "fn_lock",
                "camera_power",
                "conservation_mode",
            ] {
                let path = dir.join(endpoint);
                let _ = writeln!(
                    out,
                    "ideapad_laptop.{endpoint}: {}; value={}",
                    exists(&path),
                    read(&path)
                );
            }
        }
        Ok(None) => {
            let _ = writeln!(out, "ideapad_laptop.instance=<not found>");
        }
        Err(error) => {
            let _ = writeln!(out, "ideapad_laptop.instance=<error: {error}>");
        }
    }
    let mut charge_type_entries = std::fs::read_dir("/sys/class/power_supply")
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join("charge_types").exists())
        .collect::<Vec<_>>();
    charge_type_entries.sort();
    if charge_type_entries.is_empty() {
        let _ = writeln!(out, "battery.charge_types=<not exposed>");
    } else {
        for path in charge_type_entries {
            let _ = writeln!(
                out,
                "battery.charge_types: device={}; type={}; values={}",
                path.display(),
                read(path.join("type")),
                read(path.join("charge_types"))
            );
        }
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
    match attributes::list_all() {
        Ok(attrs) => {
            let _ = writeln!(
                out,
                "firmware_attributes.instance={}",
                attributes::attr_dir()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|error| format!("<unavailable: {error}>"))
            );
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
            "wmi_bridge.capabilities={:?}",
            wmi_bridge::capabilities()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.capdata01={:?}",
            wmi_bridge::get_capdata01()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.composed_gpu_working_modes={:?}",
            wmi_bridge::supported_gpu_modes()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.composed_configured_gpu_mode={:?}",
            wmi_bridge::get_gpu_mode()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.bios_graphics_modes={:?}",
            wmi_bridge::supported_bios_graphics_modes()
        );
        let _ = writeln!(
            out,
            "wmi_bridge.bios_graphics_mode={:?}",
            wmi_bridge::get_bios_graphics_mode()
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
    dkms_inventory(&mut out);
    wmi_inventory(&mut out);
    capdata_debugfs_inventory(&mut out);
    drm_inventory(&mut out);
    hwmon_inventory(&mut out);
    power_supply_inventory(&mut out);
    log::info!("{out}");
}
