//! Read-only telemetry: temperatures, fan speeds, AC/battery state.
//!
//! Fan speeds: the `yogafan` hwmon driver misreads this model — it treats the
//! EC fan *level* as raw RPM and floors anything below ~50, so low-to-mid fan
//! speeds show as 0. When we can reach the EC directly (root + acpi_call) we
//! read the real levels; otherwise we fall back to yogafan.

use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use legionix_gpu_facade::GpuKind;
use libmedium::hwmon::sync_hwmon::Hwmon;
use libmedium::parse_hwmons;
use libmedium::sensors::sync_sensors::fan::FanSensor;
use libmedium::sensors::sync_sensors::temp::TempSensor;
use serde::{Deserialize, Serialize};
use starship_battery::State as BatteryState;
use starship_battery::units::{
    electric_potential::volt, energy::watt_hour, power::watt,
    thermodynamic_temperature::degree_celsius,
};
use sysinfo::{MemoryRefreshKind, System};

use crate::error::{Result, read_i64};

const FAN_LEVEL_TO_RPM: i64 = 100;

/// (last sample instant, last energy microjoules, last computed power W).
/// The power field is a small cache so back-to-back callers within 100ms —
/// e.g. the GUI Timer firing while a manual busctl query is in flight — see
/// the last computed value instead of a spurious None.
static CPU_ENERGY_LAST: LazyLock<Mutex<Option<(Instant, u64, f32)>>> =
    LazyLock::new(|| Mutex::new(None));

/// Persistent sysinfo::System so its delta-based CPU usage has a prior sample
/// to compare against between snapshots.
static SYS_INFO: LazyLock<Mutex<System>> = LazyLock::new(|| Mutex::new(System::new()));

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuSnapshot {
    pub id: String,
    pub vendor: String,
    /// "Integrated" | "Discrete" | "Unknown".
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freq_mhz: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_w: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub util_pct: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_c: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_used_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_total_mb: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub cpu_temp_c: Option<i64>,
    #[serde(default)]
    pub nvme_temp_c: Option<i64>,
    /// Every fan RPM the machine exposes, in enumeration order. Empty when
    /// no source is reachable.
    #[serde(default)]
    pub fans: Vec<i64>,
    #[serde(default)]
    pub ac_online: Option<bool>,
    #[serde(default)]
    pub battery_percent: Option<i64>,
    #[serde(default)]
    pub battery_conservation: Option<bool>,
    /// "Charging", "Discharging", "Full", "Not charging", "Unknown".
    #[serde(default)]
    pub battery_status: Option<String>,
    /// Positive = charging, negative = discharging. Watts.
    #[serde(default)]
    pub battery_power_w: Option<f32>,
    #[serde(default)]
    pub battery_voltage_v: Option<f32>,
    #[serde(default)]
    pub battery_energy_now_wh: Option<f32>,
    #[serde(default)]
    pub battery_energy_full_wh: Option<f32>,
    #[serde(default)]
    pub battery_energy_full_design_wh: Option<f32>,
    #[serde(default)]
    pub battery_cycle_count: Option<i64>,
    #[serde(default)]
    pub battery_temp_c: Option<i64>,
    #[serde(default)]
    pub battery_manufacturer: Option<String>,
    #[serde(default)]
    pub battery_model: Option<String>,
    #[serde(default)]
    pub battery_technology: Option<String>,
    #[serde(default)]
    pub cpu_freq_mhz: Option<i64>,
    #[serde(default)]
    pub cpu_util_pct: Option<f32>,
    #[serde(default)]
    pub cpu_power_w: Option<f32>,
    /// Every GPU present in the machine (one entry per iGPU/dGPU).
    #[serde(default)]
    pub gpus: Vec<GpuSnapshot>,
    #[serde(default)]
    pub mem_used_gib: Option<f32>,
    #[serde(default)]
    pub mem_total_gib: Option<f32>,
    #[serde(default)]
    pub rapid_charge: Option<bool>,
    #[serde(default)]
    pub fn_lock: Option<bool>,
    #[serde(default)]
    pub camera_power: Option<bool>,
}

/// Return the first hwmon chip whose kernel name matches. `libmedium` handles
/// enumeration + parsing; callers walk the sensors on the returned handle.
fn hwmon_by_name<'a>(hwmons: &'a [&'a Hwmon], wanted: &str) -> Option<&'a Hwmon> {
    hwmons.iter().copied().find(|h| h.name() == wanted)
}

/// First `temp1_input` value on the given hwmon, in whole degrees Celsius.
fn temp1_c(hwmon: &Hwmon) -> Option<i64> {
    let (_, sensor) = hwmon.temps().into_iter().next()?;
    let temp = sensor.read_input().ok()?;
    Some(temp.as_degrees_celsius().round() as i64)
}

fn read_cpu_freq_mhz() -> Option<i64> {
    let path = Path::new("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq");
    let raw = read_i64(path).ok()?;
    Some(raw / 1000)
}

fn sample_cpu_util_pct() -> Option<f32> {
    let mut sys = SYS_INFO.lock().ok()?;
    sys.refresh_cpu_usage();
    let usage = sys.global_cpu_usage();
    if usage.is_nan() { None } else { Some(usage) }
}

fn read_rapl_energy_uj() -> Option<u64> {
    for path in [
        "/sys/class/powercap/intel-rapl:0/energy_uj",
        "/sys/class/powercap/amd_energy:0/energy_uj",
    ] {
        if let Ok(raw) = std::fs::read_to_string(path)
            && let Ok(v) = raw.trim().parse::<u64>()
        {
            return Some(v);
        }
    }
    None
}

fn sample_cpu_power_w() -> Option<f32> {
    let now = Instant::now();
    let energy = read_rapl_energy_uj()?;
    let mut last = CPU_ENERGY_LAST.lock().ok()?;
    match *last {
        None => {
            *last = Some((now, energy, 0.0));
            None
        }
        Some((prev_at, prev_energy, cached)) => {
            let dt = now.duration_since(prev_at).as_secs_f32();
            if dt < 0.1 {
                return Some(cached);
            }
            let de = energy.saturating_sub(prev_energy) as f32 / 1_000_000.0;
            let w = de / dt;
            *last = Some((now, energy, w));
            Some(w)
        }
    }
}

/// Snapshot every GPU via the vendor-neutral facade. Legacy `gpu_*` fields
/// on the top-level Snapshot mirror the first (usually iGPU) entry so the
/// current UI keeps working; new consumers can iterate `snap.gpus`.
fn sample_gpus() -> Vec<GpuSnapshot> {
    legionix_gpu_facade::discover()
        .into_iter()
        .map(|g| GpuSnapshot {
            id: g.id(),
            vendor: g.vendor().to_string(),
            kind: match g.kind() {
                GpuKind::Integrated => "Integrated",
                GpuKind::Discrete => "Discrete",
                GpuKind::Unknown => "Unknown",
            }
            .to_string(),
            model: g.model(),
            freq_mhz: g.freq_mhz(),
            power_w: g.power_w(),
            util_pct: g.util_pct(),
            temp_c: g.temp_c(),
            vram_used_mb: g.vram_used_mb(),
            vram_total_mb: g.vram_total_mb(),
        })
        .collect()
}

/// Fill CPU/NVMe temp fields from the standard hwmon chip names. GPU temps
/// live per-GPU in `snap.gpus` and are populated by the GPU facade.
fn sample_temps(hwmons: &[&Hwmon], snap: &mut Snapshot) {
    if let Some(h) = hwmon_by_name(hwmons, "k10temp") {
        snap.cpu_temp_c = temp1_c(h);
    }
    if let Some(h) = hwmon_by_name(hwmons, "nvme") {
        snap.nvme_temp_c = temp1_c(h);
    }
}

/// Read every fan sensor exposed by any hwmon chip. Preferred order:
///   1. EC (`acpi_call`) — accurate low RPM on Legion generations where the
///      hwmon driver floors sub-1000 readings.
///   2. `yogafan` — kernel driver on our Legion Slim 5; reports "levels" that
///      we scale to RPM.
///   3. Any other hwmon chip that exposes `fan*_input` — future drivers,
///      third-party modules, etc.
fn sample_fans(hwmons: &[&Hwmon]) -> Vec<i64> {
    if let Some((f1, f2)) = legionix_ec_facade::fan_rpm() {
        return vec![f1, f2];
    }
    if let Some(h) = hwmon_by_name(hwmons, "yogafan") {
        return h
            .fans()
            .into_iter()
            .filter_map(|(_, s)| s.read_input().ok())
            .map(|rpm| rpm.as_rpm() as i64 * FAN_LEVEL_TO_RPM)
            .collect();
    }
    for h in hwmons {
        let rpms: Vec<i64> = h
            .fans()
            .into_iter()
            .filter_map(|(_, s)| s.read_input().ok())
            .map(|rpm| rpm.as_rpm() as i64)
            .collect();
        if !rpms.is_empty() {
            return rpms;
        }
    }
    Vec::new()
}

fn sample_mem() -> (Option<f32>, Option<f32>) {
    let Ok(mut sys) = SYS_INFO.lock() else {
        return (None, None);
    };
    sys.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
    let bytes_to_gib = |b: u64| b as f32 / 1024.0 / 1024.0 / 1024.0;
    let total = sys.total_memory();
    if total == 0 {
        return (None, None);
    }
    let used = total.saturating_sub(sys.available_memory());
    (Some(bytes_to_gib(used)), Some(bytes_to_gib(total)))
}

/// Populate every `battery_*` field on the snapshot using the starship-battery
/// crate. Discovers `BAT0`/`BAT1`/`ACAD`/`ADP0` automatically; picks the first
/// present battery (laptop = single battery in 99% of chassis).
fn sample_battery(snap: &mut Snapshot) {
    let manager = match starship_battery::Manager::new() {
        Ok(m) => m,
        Err(e) => {
            log::debug!("battery: Manager init failed: {e}");
            return;
        }
    };
    let mut iter = match manager.batteries() {
        Ok(i) => i,
        Err(e) => {
            log::debug!("battery: enumerate failed: {e}");
            return;
        }
    };
    let bat = match iter.next() {
        Some(Ok(b)) => b,
        Some(Err(e)) => {
            log::debug!("battery: read first entry failed: {e}");
            return;
        }
        None => return,
    };
    snap.battery_percent = Some((bat.state_of_charge().value * 100.0).round() as i64);
    let (status, sign) = match bat.state() {
        BatteryState::Charging => ("Charging", 1.0f32),
        BatteryState::Discharging => ("Discharging", -1.0),
        BatteryState::Full => ("Full", 1.0),
        BatteryState::Empty => ("Empty", -1.0),
        _ => ("Unknown", 1.0),
    };
    snap.battery_status = Some(status.into());
    snap.battery_energy_now_wh = Some(bat.energy().get::<watt_hour>());
    snap.battery_energy_full_wh = Some(bat.energy_full().get::<watt_hour>());
    snap.battery_energy_full_design_wh = Some(bat.energy_full_design().get::<watt_hour>());
    snap.battery_power_w = Some(sign * bat.energy_rate().get::<watt>());
    snap.battery_voltage_v = Some(bat.voltage().get::<volt>());
    if let Some(t) = bat.temperature() {
        snap.battery_temp_c = Some(t.get::<degree_celsius>().round() as i64);
    }
    snap.battery_cycle_count = bat.cycle_count().map(|c| c as i64);
    snap.battery_manufacturer = bat.vendor().map(|s| s.to_string());
    snap.battery_model = bat.model().map(|s| s.to_string());
    snap.battery_technology = Some(bat.technology().to_string());
}

/// True when the AC adapter is plugged in. `starship-battery` doesn't expose
/// the mains directly, but `battery.state()` on the first battery reflects it
/// (Charging or Full → plugged, Discharging → unplugged, Empty/Unknown → n/a).
fn sample_ac_online() -> Option<bool> {
    let manager = starship_battery::Manager::new().ok()?;
    let bat = manager.batteries().ok()?.next()?.ok()?;
    match bat.state() {
        BatteryState::Charging | BatteryState::Full => Some(true),
        BatteryState::Discharging => Some(false),
        _ => None,
    }
}

pub fn snapshot() -> Result<Snapshot> {
    let mut snap = Snapshot::default();

    // Single hwmon enumeration reused across temps + fans — avoids stat'ing
    // /sys/class/hwmon twice per snapshot.
    let hwmons_container = parse_hwmons()
        .inspect_err(|e| log::warn!("libmedium: parse hwmons failed: {e}"))
        .ok();
    let hwmons: Vec<&Hwmon> = hwmons_container
        .as_ref()
        .map(|c| c.into_iter().collect())
        .unwrap_or_default();

    sample_temps(&hwmons, &mut snap);

    snap.fans = sample_fans(&hwmons);

    snap.ac_online = sample_ac_online();
    sample_battery(&mut snap);
    snap.battery_conservation = crate::battery::conservation().ok();

    snap.cpu_freq_mhz = read_cpu_freq_mhz();
    snap.cpu_util_pct = sample_cpu_util_pct();
    snap.cpu_power_w = sample_cpu_power_w();

    snap.gpus = sample_gpus();

    let (mem_used, mem_total) = sample_mem();
    snap.mem_used_gib = mem_used;
    snap.mem_total_gib = mem_total;

    snap.rapid_charge = crate::firmware::ideapad::rapid_charge();
    snap.fn_lock = crate::firmware::ideapad::fn_lock();
    snap.camera_power = crate::firmware::ideapad::camera_power();

    Ok(snap)
}
