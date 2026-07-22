//! Read-only telemetry: temperatures, fan speeds, AC/battery state.

use std::path::Path;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Instant;

use legionix_hal::gpu::GpuKind;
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

/// (last sample instant, last energy microjoules, last computed power W).
/// The power field is a small cache so back-to-back callers within 100ms —
/// e.g. the GUI Timer firing while a manual busctl query is in flight — see
/// the last computed value instead of a spurious None.
static CPU_ENERGY_LAST: LazyLock<Mutex<Option<(Instant, u64, f32)>>> =
    LazyLock::new(|| Mutex::new(None));

/// Persistent sysinfo::System so its delta-based CPU usage has a prior sample
/// to compare against between snapshots.
static SYS_INFO: LazyLock<Mutex<System>> = LazyLock::new(|| Mutex::new(System::new()));

/// A missing driver is useful diagnostic information once, but snapshot runs
/// every second while the dashboard is open. Latch these reports to avoid
/// turning a genuinely missing device into a multi-megabyte log file.
static NO_FAN_SOURCE_LOGGED: OnceLock<()> = OnceLock::new();
static NO_BATTERY_LOGGED: OnceLock<()> = OnceLock::new();

fn log_no_fan_source_once() {
    if NO_FAN_SOURCE_LOGGED.set(()).is_ok() {
        log::warn!(
            "telemetry: no readable fan_input in any hwmon device; install/load the bridge or use a kernel exposing lenovo-wmi-other fan hwmon"
        );
    }
}

fn log_no_battery_once(reason: impl std::fmt::Display) {
    if NO_BATTERY_LOGGED.set(()).is_ok() {
        log::warn!("telemetry: battery metrics unavailable: {reason}");
    }
}

/// A single "extra" temperature reading that doesn't fit the CPU/GPU/NVMe
/// summary fields — chassis (acpitz), Wi-Fi module, SATA drives, extra
/// NVMe sub-sensors, etc. Populated by walking every hwmon and picking
/// interesting labels.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempEntry {
    /// Human label the UI shows verbatim ("Chassis", "Wi-Fi", "NVMe 1").
    pub label: String,
    /// Temperature in whole degrees Celsius.
    pub c: i64,
}

/// Firmware fan-table record used to render the actual temperature-to-RPM
/// curve. IDs are raw firmware identifiers and intentionally not mapped to
/// a laptop model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FanTableSnapshot {
    pub mode: u8,
    pub fan_id: u8,
    pub sensor_id: u8,
    pub speeds_rpm: Vec<u32>,
    pub temps_c: Vec<u32>,
}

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
    /// PCIe D-state exposed by the kernel — "D0" = active, "D3cold" =
    /// PRIME-suspended, etc. UI turns this into a human "Active/Suspended"
    /// label so the empty widget on a suspended dGPU doesn't look broken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_state: Option<String>,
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
    /// Current firmware GPU working mode (0=Hybrid, 1=iGPU-only, 2=Auto,
    /// 3=dGPU-only). `None` when the bridge is absent or firmware does not
    /// implement this protocol.
    #[serde(default)]
    pub gpu_mode: Option<u32>,
    /// Firmware-advertised GPU working modes for this exact machine and boot.
    /// Empty means "do not render a selector", never "assume three modes".
    #[serde(default)]
    pub gpu_modes: Vec<u32>,
    /// Legacy firmware status bit, retained solely for diagnostics. It is
    /// not a reliable cross-model indication that a mode write succeeded;
    /// consumers must use `gpu_mode` read-back as the source of truth.
    #[serde(default)]
    pub gpu_mode_applied: Option<bool>,
    /// 10 fan levels (1..10) forming the active fan curve. Read from the
    /// same firmware WMI method Vantage uses; None when the bridge isn't
    /// loaded.
    #[serde(default)]
    pub fan_curve: Option<Vec<u8>>,
    /// Firmware temperature thresholds and RPM levels backing the curve.
    /// Empty means no validated fan-table data block was exposed.
    #[serde(default)]
    pub fan_tables: Vec<FanTableSnapshot>,
    /// Per-fan firmware-declared max RPM (index maps to `fans[i]`). Empty
    /// when the bridge isn't loaded or firmware refuses the query.
    /// Consumers normalise each `fans[i]` against `fan_max_rpm[i]` (using
    /// a single scalar max under-fills gauges when the lower-rated fan
    /// peaks).
    #[serde(default)]
    pub fan_max_rpm: Vec<i64>,
    /// Userspace processes currently holding the dGPU open — the reason
    /// BIOS may refuse a deactivate-dGPU / iGPU-only switch.
    #[serde(default)]
    pub dgpu_consumers: Vec<legionix_hal::gpu::DGpuConsumer>,
    /// Extra temperatures (chassis, Wi-Fi module, SSDs) that don't have
    /// their own big card. Rendered as compact rows in the Cooling widget.
    #[serde(default)]
    pub extra_temps: Vec<TempEntry>,
    /// True when the NVIDIA kernel modules are currently loaded — the
    /// "dGPU physically available" state. False = user has unloaded via
    /// the daemon so /dev/nvidia* is gone and no app can open it.
    #[serde(default)]
    pub nvidia_loaded: bool,
    /// True when a modprobe-blacklist file forbids nvidia from loading
    /// at boot — the persistent, DE-agnostic "off" switch.
    #[serde(default)]
    pub nvidia_boot_blacklisted: bool,
    /// True when at least one integrated GPU is present. When false, the
    /// discrete GPU is the only display device and disabling it would
    /// leave the user with a black screen — every dGPU-off control has
    /// to be grayed out.
    #[serde(default)]
    pub has_igpu: bool,
}

/// Return the first hwmon chip whose kernel name matches. `libmedium` handles
/// enumeration + parsing; callers walk the sensors on the returned handle.
fn hwmon_by_name<'a>(hwmons: &'a [&'a Hwmon], wanted: &str) -> Option<&'a Hwmon> {
    hwmons.iter().copied().find(|h| h.name() == wanted)
}

/// First `temp1_input` value on the given hwmon, in whole degrees Celsius.
fn temp1_c(hwmon: &Hwmon) -> Option<i64> {
    let (_, sensor) = hwmon.temps().iter().next()?;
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

fn sample_gpus() -> Vec<GpuSnapshot> {
    legionix_hal::gpu::discover()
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
            power_state: g.power_state(),
        })
        .collect()
}

/// Pick out "interesting" temperatures the top-of-dashboard cards don't
/// already surface: chassis skin, Wi-Fi module, SSDs (both NVMe extras
/// beyond the top-level nvme_temp_c, and any SATA drives via drivetemp).
/// We deliberately skip k10temp / coretemp / amdgpu / nvidia / yogafan /
/// legionix — they belong to the CPU / GPU / fan panels.
fn sample_extra_temps(hwmons: &[&Hwmon]) -> Vec<TempEntry> {
    let mut out = Vec::new();
    // Chassis skin — this is what the user feels under their palms.
    // Labels are i18n keys resolved on the GUI side, so the daemon
    // stays locale-agnostic (systemd runs it under C locale by default).
    if let Some(h) = hwmon_by_name(hwmons, "acpitz")
        && let Some(c) = temp1_c(h)
    {
        out.push(TempEntry {
            label: "chassis".into(),
            c,
        });
    }
    // Wi-Fi module. Matches every mt7921/iwlwifi/etc — the name isn't
    // fixed, but the chip driver conventionally prefixes with the vendor.
    for h in hwmons {
        let n = h.name();
        let is_wifi = n.starts_with("mt7921")
            || n.starts_with("iwlwifi")
            || n.starts_with("rtw88")
            || n.starts_with("rtw89");
        if is_wifi && let Some(c) = temp1_c(h) {
            out.push(TempEntry {
                label: "wifi".into(),
                c,
            });
            break;
        }
    }
    // Every NVMe drive — take the composite (first sensor) which the
    // spec defines as the hottest of the die/controller/media triple,
    // so a single label per drive is enough for a dashboard glance.
    let mut nvme_idx = 1;
    for h in hwmons {
        if h.name() == "nvme"
            && let Some(c) = temp1_c(h)
        {
            out.push(TempEntry {
                label: format!("nvme:{nvme_idx}"),
                c,
            });
            nvme_idx += 1;
        }
    }
    // SATA drives via the standard `drivetemp` in-tree module.
    let mut sata_idx = 1;
    for h in hwmons {
        if h.name() == "drivetemp"
            && let Some(c) = temp1_c(h)
        {
            out.push(TempEntry {
                label: format!("drive:{sata_idx}"),
                c,
            });
            sata_idx += 1;
        }
    }
    out
}

/// Fill CPU/NVMe temp fields from the standard hwmon chip names. GPU temps
/// live per-GPU in `snap.gpus` and are populated by the GPU facade.
///
/// CPU-temp source depends on vendor: `k10temp` for AMD Ryzen, `coretemp`
/// for Intel. Both are in-tree drivers; we try in order and stop at the
/// first one present.
fn sample_temps(hwmons: &[&Hwmon], snap: &mut Snapshot) {
    for name in ["k10temp", "coretemp", "zenpower"] {
        if let Some(h) = hwmon_by_name(hwmons, name) {
            snap.cpu_temp_c = temp1_c(h);
            break;
        }
    }
    if let Some(h) = hwmon_by_name(hwmons, "nvme") {
        snap.nvme_temp_c = temp1_c(h);
    }
}

fn sample_fans(hwmons: &[&Hwmon]) -> Vec<i64> {
    // Preference order for the fan RPM source:
    //   1. `legionix` — our WMI bridge, real RPM via LENOVO_OTHER_METHOD.
    //   2. Any other hwmon publishing `fan_input`, minus yogafan — picks
    //      up mainline `lenovo-wmi-other` on kernel ≥ 7.2 automatically,
    //      plus any future in-tree driver, without hard-coding names.
    //   3. `yogafan` — last resort. Its output is unpredictable across
    //      Legion generations (sometimes real RPM, sometimes fan-level
    //      0-10 that presents as tiny "RPM", sometimes 0). Ship it only
    //      when nothing better is available — better a rough number than
    //      an empty panel.
    if let Some(h) = hwmons.iter().find(|h| h.name() == "legionix") {
        return h
            .fans()
            .values()
            .filter_map(|s| s.read_input().ok())
            .map(|rpm| rpm.as_rpm() as i64)
            .collect();
    }
    let others: Vec<i64> = hwmons
        .iter()
        .filter(|h| h.name() != "yogafan")
        .flat_map(|h| {
            h.fans()
                .values()
                .filter_map(|s| s.read_input().ok())
                .map(|rpm| rpm.as_rpm() as i64)
        })
        .collect();
    if !others.is_empty() {
        return others;
    }
    let fallback: Vec<i64> = hwmons
        .iter()
        .filter(|h| h.name() == "yogafan")
        .flat_map(|h| {
            h.fans()
                .values()
                .filter_map(|s| s.read_input().ok())
                .map(|rpm| rpm.as_rpm() as i64)
        })
        .collect();
    if fallback.is_empty() {
        log_no_fan_source_once();
    }
    fallback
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
            log_no_battery_once(format!("starship-battery manager init failed: {e}"));
            return;
        }
    };
    let mut iter = match manager.batteries() {
        Ok(i) => i,
        Err(e) => {
            log::debug!("battery: enumerate failed: {e}");
            log_no_battery_once(format!("battery enumeration failed: {e}"));
            return;
        }
    };
    let bat = match iter.next() {
        Some(Ok(b)) => b,
        Some(Err(e)) => {
            log::debug!("battery: read first entry failed: {e}");
            log_no_battery_once(format!("battery read failed: {e}"));
            return;
        }
        None => {
            log_no_battery_once("no Battery entry in /sys/class/power_supply");
            return;
        }
    };
    snap.battery_percent = Some((bat.state_of_charge().value * 100.0).round() as i64);
    // Prefer the authoritative Linux sysfs status string (Charging /
    // Discharging / Full / Not charging / Unknown) over
    // starship-battery's coarser enum — the crate collapses "Not charging"
    // (conservation-mode capped, plugged, idle) to `Unknown`, which the
    // UI then paints as "unknown" instead of the actual "idle" state.
    let sysfs_status = std::fs::read_dir("/sys/class/power_supply/")
        .ok()
        .and_then(|mut entries| {
            entries.find_map(|entry| {
                let entry = entry.ok()?;
                let path = entry.path();
                let ty = std::fs::read_to_string(path.join("type")).ok()?;
                if ty.trim() != "Battery" {
                    return None;
                }
                std::fs::read_to_string(path.join("status")).ok()
            })
        })
        .map(|s| s.trim().to_string());
    let (status, sign) = match bat.state() {
        BatteryState::Charging => ("Charging", 1.0f32),
        BatteryState::Discharging => ("Discharging", -1.0),
        BatteryState::Full => ("Full", 1.0),
        BatteryState::Empty => ("Empty", -1.0),
        _ => ("Unknown", 1.0),
    };
    snap.battery_status = Some(sysfs_status.unwrap_or_else(|| status.into()));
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

/// True when the AC adapter is plugged in. Reads
/// `/sys/class/power_supply/*/online` for any `type=Mains` entry — this is
/// reliable even when battery state is Idle / Not charging (which happens
/// when conservation-mode caps the charge and starship-battery infers
/// `Unknown`, making the earlier state-based heuristic return None).
fn sample_ac_online() -> Option<bool> {
    let entries = std::fs::read_dir("/sys/class/power_supply/").ok()?;
    let mut saw_mains = false;
    for entry in entries.flatten() {
        let path = entry.path();
        let ty = std::fs::read_to_string(path.join("type"))
            .ok()
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if ty != "Mains" {
            continue;
        }
        saw_mains = true;
        let online = std::fs::read_to_string(path.join("online"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        if online == 1 {
            return Some(true);
        }
    }
    if saw_mains { Some(false) } else { None }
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
    snap.has_igpu = snap.gpus.iter().any(|g| g.kind == "Integrated");

    let (mem_used, mem_total) = sample_mem();
    snap.mem_used_gib = mem_used;
    snap.mem_total_gib = mem_total;

    snap.rapid_charge = crate::firmware::ideapad::rapid_charge();
    snap.fn_lock = crate::firmware::ideapad::fn_lock();
    snap.camera_power = crate::firmware::ideapad::camera_power();

    snap.dgpu_consumers = legionix_hal::gpu::dgpu_consumers();
    snap.extra_temps = sample_extra_temps(&hwmons);
    snap.nvidia_loaded = legionix_hal::gpu::nvidia_modules_loaded();
    snap.nvidia_boot_blacklisted = legionix_hal::gpu::nvidia_boot_blacklisted();

    if crate::firmware::wmi_bridge::available() {
        snap.gpu_modes = crate::firmware::wmi_bridge::supported_gpu_modes()
            .map(|modes| modes.into_iter().map(|mode| mode as u32).collect())
            .unwrap_or_else(|error| {
                log::info!(
                    "telemetry: GPU working-mode capability endpoint unavailable; selector hidden: {error}"
                );
                Vec::new()
            });
        snap.gpu_mode = crate::firmware::wmi_bridge::get_gpu_mode()
            .ok()
            .map(|m| m as u32);
        snap.gpu_mode_applied = crate::firmware::wmi_bridge::get_gpu_mode_status().ok();
        snap.fan_curve = crate::firmware::wmi_bridge::get_fan_curve()
            .ok()
            .map(|arr| arr.to_vec());
        snap.fan_tables = crate::firmware::wmi_bridge::get_fan_tables()
            .map(|tables| {
                tables
                    .into_iter()
                    .map(|table| FanTableSnapshot {
                        mode: table.mode,
                        fan_id: table.fan_id,
                        sensor_id: table.sensor_id,
                        speeds_rpm: table.speeds_rpm,
                        temps_c: table.temps_c,
                    })
                    .collect()
            })
            .unwrap_or_default();
        snap.fan_max_rpm = crate::firmware::wmi_bridge::get_fan_max_rpm()
            .map(|v| v.into_iter().map(|x| x as i64).collect())
            .unwrap_or_default();
    }

    Ok(snap)
}
