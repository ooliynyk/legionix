//! Read-only telemetry: temperatures, fan speeds, AC/battery state.
//!
//! Fan speeds: the `yogafan` hwmon driver misreads this model — it treats the
//! EC fan *level* as raw RPM and floors anything below ~50, so low-to-mid fan
//! speeds show as 0. When we can reach the EC directly (root + acpi_call) we
//! read the real levels; otherwise we fall back to yogafan.

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use legionix_gpu_facade::GpuKind;
use serde::{Deserialize, Serialize};
use starship_battery::State as BatteryState;
use starship_battery::units::{
    electric_potential::volt, energy::watt_hour, power::watt,
    thermodynamic_temperature::degree_celsius,
};
use sysinfo::{Components, MemoryRefreshKind, System};

use crate::error::{Result, read_i64};

const HWMON_DIR: &str = "/sys/class/hwmon";
const FAN_LEVEL_TO_RPM: i64 = 100;
const ACPI_CALL: &str = "/proc/acpi/call";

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
    pub gpu_temp_c: Option<i64>,
    #[serde(default)]
    pub nvme_temp_c: Option<i64>,
    #[serde(default)]
    pub fan1_rpm: Option<i64>,
    #[serde(default)]
    pub fan2_rpm: Option<i64>,
    /// All detected fan RPMs in enumeration order. Empty when no source is
    /// reachable. The first two entries mirror fan1_rpm / fan2_rpm for legacy
    /// consumers; extras (fan3+) are surfaced only here so the UI stays
    /// flexible for chassis with more than two fans.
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
    #[serde(default)]
    pub gpu_freq_mhz: Option<i64>,
    #[serde(default)]
    pub gpu_power_w: Option<f32>,
    #[serde(default)]
    pub gpu_util_pct: Option<f32>,
    /// Every GPU present in the machine. On single-iGPU chassis this holds
    /// one entry that matches the legacy `gpu_*` fields above; on future
    /// dGPU-equipped configurations it exposes both cards so the UI can
    /// render per-GPU rows without falling back to the "first" pick.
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

fn hwmon_by_name(wanted: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(HWMON_DIR).ok()?.flatten() {
        let dir = entry.path();
        let name = std::fs::read_to_string(dir.join("name")).ok()?;
        if name.trim() == wanted {
            return Some(dir);
        }
    }
    None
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

/// Populate hwmon-derived temps by scanning /sys/class/hwmon for the specific
/// chip names we care about. `sysinfo::Components` groups sensors by "label"
/// which mixes chip + sensor name and doesn't tell us which module they come
/// from, so we still do a direct hwmon walk for these three.
fn sample_temps(snap: &mut Snapshot) {
    if let Some(dir) = hwmon_by_name("k10temp") {
        snap.cpu_temp_c = read_i64(&dir.join("temp1_input")).ok().map(|v| v / 1000);
    }
    if let Some(dir) = hwmon_by_name("amdgpu") {
        snap.gpu_temp_c = read_i64(&dir.join("temp1_input")).ok().map(|v| v / 1000);
    }
    if let Some(dir) = hwmon_by_name("nvme") {
        snap.nvme_temp_c = read_i64(&dir.join("temp1_input")).ok().map(|v| v / 1000);
    }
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

    sample_temps(&mut snap);
    // Components::new_with_refreshed_list surface — kept for completeness /
    // parity with sysinfo consumers, but ignored here since sample_temps
    // covers exactly the sensors we want. Left as a no-op to avoid stalling
    // the read pipeline should the caller subclass Snapshot later.
    let _ = Components::new_with_refreshed_list();

    // prefer the EC (accurate across the whole range); fall back to yogafan.
    if let Some((f1, f2)) = ec_fan_rpm() {
        snap.fan1_rpm = Some(f1);
        snap.fan2_rpm = Some(f2);
        snap.fans = vec![f1, f2];
    } else if let Some(dir) = hwmon_by_name("yogafan") {
        let mut i = 1;
        loop {
            let path = dir.join(format!("fan{i}_input"));
            if !path.exists() {
                break;
            }
            match read_i64(&path) {
                Ok(v) => snap.fans.push(v * FAN_LEVEL_TO_RPM),
                Err(_) => break,
            }
            i += 1;
        }
        snap.fan1_rpm = snap.fans.first().copied();
        snap.fan2_rpm = snap.fans.get(1).copied();
    }

    snap.ac_online = sample_ac_online();
    sample_battery(&mut snap);
    snap.battery_conservation = crate::battery::conservation().ok();

    snap.cpu_freq_mhz = read_cpu_freq_mhz();
    snap.cpu_util_pct = sample_cpu_util_pct();
    snap.cpu_power_w = sample_cpu_power_w();

    snap.gpus = sample_gpus();
    if let Some(primary) = snap.gpus.first() {
        snap.gpu_freq_mhz = primary.freq_mhz;
        snap.gpu_power_w = primary.power_w;
        snap.gpu_util_pct = primary.util_pct;
        // Keep the top-level gpu_temp_c backfilled from the primary GPU too —
        // sample_temps() reads hwmon "amdgpu" which already covers iGPU, but
        // if the facade produces a temp we prefer that (more portable, and
        // will start returning a value for NVIDIA once we implement it).
        if snap.gpu_temp_c.is_none() {
            snap.gpu_temp_c = primary.temp_c;
        }
    }

    let (mem_used, mem_total) = sample_mem();
    snap.mem_used_gib = mem_used;
    snap.mem_total_gib = mem_total;

    snap.rapid_charge = crate::firmware::ideapad::rapid_charge();
    snap.fn_lock = crate::firmware::ideapad::fn_lock();
    snap.camera_power = crate::firmware::ideapad::camera_power();

    Ok(snap)
}
