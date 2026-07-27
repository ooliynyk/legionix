//! Read-only telemetry: temperatures, fan speeds, AC/battery state.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use legionix_hal::gpu::GpuKind;
use libmedium::hwmon::sync_hwmon::Hwmon;
use libmedium::parse_hwmons;
use libmedium::sensors::sync_sensors::SyncSensor;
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

/// Raw cumulative CPU-energy readings.  Package energy is available on both
/// Intel RAPL and recent AMD CPUs.  Core energy is optional: Intel exposes its
/// PP0 domain on supported parts, while AMD exposes one counter per physical
/// core.  Keeping raw counters lets us handle their documented wrap-around.
#[derive(Clone)]
enum CpuEnergyReading {
    Rapl {
        package_uj: u64,
    },
    IntelMsr {
        unit_j: f64,
        package: u32,
        cores: u32,
    },
    AmdMsr {
        unit_j: f64,
        package: u64,
        cores: Vec<(u32, u32)>,
    },
}

#[derive(Clone)]
struct CpuEnergySample {
    at: Instant,
    reading: CpuEnergyReading,
    package_w: Option<f32>,
    cores_w: Option<f32>,
}

/// The cached result avoids a spurious blank reading when two consumers take
/// a snapshot less than 100ms apart.
static CPU_ENERGY_LAST: LazyLock<Mutex<Option<CpuEnergySample>>> =
    LazyLock::new(|| Mutex::new(None));

/// Persistent sysinfo::System so its delta-based CPU usage has a prior sample
/// to compare against between snapshots.
static SYS_INFO: LazyLock<Mutex<System>> = LazyLock::new(|| Mutex::new(System::new()));

/// A missing driver is useful diagnostic information once, but snapshot runs
/// every second while the dashboard is open. Latch these reports to avoid
/// turning a genuinely missing device into a multi-megabyte log file.
static NO_FAN_SOURCE_LOGGED: OnceLock<()> = OnceLock::new();
static NO_BATTERY_LOGGED: OnceLock<()> = OnceLock::new();
static NO_CPU_POWER_SOURCE_LOGGED: OnceLock<()> = OnceLock::new();

/// Firmware capability reads run with every telemetry snapshot. Keep their
/// exact failure visible for support, but only when it changes/recoveres so a
/// missing optional endpoint cannot flood the persistent daemon log.
static FIRMWARE_PROBE_STATES: LazyLock<Mutex<BTreeMap<&'static str, (String, u32)>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// After this many state transitions a capability is considered flapping
/// (e.g. a DKMS module reloading underneath a running daemon) and further
/// transitions log at debug instead of churning WARN/INFO.
const PROBE_LOG_TRANSITION_LIMIT: u32 = 4;
static FAN_SOURCE_STATE: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));
static TRAY_FAN_MAX_CACHE: LazyLock<Mutex<FanMaxCache>> =
    LazyLock::new(|| Mutex::new(FanMaxCache::default()));

fn note_fan_source(source: &str, count: usize) {
    let state = format!("{source}; channels={count}");
    let changed = FAN_SOURCE_STATE
        .lock()
        .map(|mut previous| {
            let changed = previous.as_deref() != Some(state.as_str());
            if changed {
                *previous = Some(state.clone());
            }
            changed
        })
        .unwrap_or(false);
    if changed {
        if source == "none" {
            log::warn!("telemetry: fan RPM source changed: {state}");
        } else {
            log::info!("telemetry: fan RPM source changed: {state}");
        }
    }
}

/// Record a probe state; `Some(n)` means the state changed for the n-th time.
fn probe_transition(name: &'static str, state: &str) -> Option<u32> {
    let mut states = FIRMWARE_PROBE_STATES.lock().ok()?;
    match states.get_mut(name) {
        Some((previous, _)) if previous == state => None,
        Some((previous, transitions)) => {
            *previous = state.to_owned();
            *transitions += 1;
            Some(*transitions)
        }
        None => {
            states.insert(name, (state.to_owned(), 1));
            Some(1)
        }
    }
}

fn log_probe_transition(name: &'static str, transitions: u32, warn: bool, message: &str) {
    if transitions > PROBE_LOG_TRANSITION_LIMIT {
        log::debug!("{message}");
        return;
    }
    let tail = if transitions == PROBE_LOG_TRANSITION_LIMIT {
        format!("; {name} keeps flapping, further transitions log at debug")
    } else {
        String::new()
    };
    if warn {
        log::warn!("{message}{tail}");
    } else {
        log::info!("{message}{tail}");
    }
}

fn observe_firmware_probe<T>(name: &'static str, result: Result<T>) -> Option<T> {
    let state = match &result {
        Ok(_) => "available".to_owned(),
        Err(error) => format!("unavailable: {error}"),
    };
    if let Some(transitions) = probe_transition(name, &state) {
        match &result {
            Ok(_) => log_probe_transition(
                name,
                transitions,
                false,
                &format!("telemetry: firmware capability recovered: {name}"),
            ),
            Err(error) => log_probe_transition(
                name,
                transitions,
                true,
                &format!("telemetry: firmware capability unavailable: {name}; error={error}"),
            ),
        }
    }
    result.ok()
}

fn observe_optional_firmware_probe<T>(name: &'static str, result: Result<Option<T>>) -> Option<T> {
    let state = match &result {
        Ok(Some(_)) => "available".to_owned(),
        Ok(None) => "not exposed".to_owned(),
        Err(error) => format!("unavailable: {error}"),
    };
    if let Some(transitions) = probe_transition(name, &state) {
        match &result {
            Ok(Some(_)) => log_probe_transition(
                name,
                transitions,
                false,
                &format!("telemetry: firmware capability available: {name}"),
            ),
            Ok(None) => log_probe_transition(
                name,
                transitions,
                false,
                &format!("telemetry: firmware capability not exposed: {name}"),
            ),
            Err(error) => log_probe_transition(
                name,
                transitions,
                true,
                &format!("telemetry: firmware capability unavailable: {name}; error={error}"),
            ),
        }
    }
    result.ok().flatten()
}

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
    pub instance: u8,
    pub mode: u8,
    pub fan_id: u8,
    pub sensor_id: u8,
    pub speeds_rpm: Vec<u32>,
    pub temps_c: Vec<u32>,
}

/// Semantic role established by a driver label or an exact capability-backed
/// firmware ID. Absence means Legionix has no authoritative role evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanRole {
    Cpu,
    Gpu,
    Auxiliary,
}

/// One fan reading with the identity that accompanied it through hwmon.
///
/// `firmware_id` is present only for Legionix's capability-addressed bridge;
/// other hwmon sources retain their driver label and stable channel instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanReading {
    pub rpm: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<FanRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_label: Option<String>,
    pub source: String,
    pub channel: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub firmware_id: Option<u32>,
}

fn default_true() -> bool {
    true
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
    /// Runtime-PM state (`active`, `suspended`, …) read without waking the
    /// device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_status: Option<String>,
    /// The GPU's normal vendor driver is bound to this PCI function.
    /// `vfio-pci` capture is intentionally false.
    #[serde(default = "default_true", alias = "driver_bound")]
    pub vendor_driver_bound: bool,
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
    /// Identity-preserving fan telemetry. Kept alongside `fans` so older
    /// daemon/CLI consumers remain wire-compatible.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fan_readings: Vec<FanReading>,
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
    /// Total system DC power while the laptop is running from its battery.
    /// Absent on external power unless the platform exposes an authoritative
    /// input-power meter; battery charge rate alone is not system power.
    #[serde(default)]
    pub system_power_w: Option<f32>,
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
    /// Total CPU power in watts. This is measured energy consumption, not a
    /// configured PL1/PPT limit.
    pub cpu_power_w: Option<f32>,
    /// CPU-core-domain power in watts when the processor exposes a separate
    /// hardware energy counter. Package power includes additional SoC/I/O.
    #[serde(default)]
    pub cpu_core_power_w: Option<f32>,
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
    /// Always-on USB charging (ideapad `usb_charging`); `None` when absent.
    #[serde(default)]
    pub usb_charging: Option<bool>,
    /// Configured firmware GPU working mode (0=Hybrid, 1=iGPU-only, 2=Auto,
    /// 3=dGPU-only). A BIOS display-route change may require reboot before
    /// live DRM topology matches this value. `None` means the bridge or
    /// protocol is unavailable.
    #[serde(default)]
    pub gpu_mode: Option<u32>,
    /// Firmware-advertised GPU working modes for this exact machine and boot.
    /// Empty means "do not render a selector", never "assume three modes".
    #[serde(default)]
    pub gpu_modes: Vec<u32>,
    /// Legacy firmware status bit, retained solely for diagnostics. It is
    /// not a reliable cross-model indication that a mode write succeeded;
    /// consumers must use `gpu_mode` read-back as the configured-state source
    /// of truth, and live DRM topology for the currently booted route.
    #[serde(default)]
    pub gpu_mode_applied: Option<bool>,
    /// The bridge exposed its independently capability-gated, write-only
    /// firmware dGPU deactivation endpoint.
    #[serde(default)]
    pub dgpu_deactivation_supported: bool,
    /// 10 fan levels (1..10) forming the active fan curve. Read from the
    /// same firmware WMI method Vantage uses; None when the bridge isn't
    /// loaded.
    #[serde(default)]
    pub fan_curve: Option<Vec<u8>>,
    /// Firmware temperature thresholds and RPM levels backing the curve.
    /// Empty means no validated fan-table data block was exposed.
    #[serde(default)]
    pub fan_tables: Vec<FanTableSnapshot>,
    /// Firmware-declared cross-record RPM ceiling. The first value is a
    /// global ceiling because raw firmware Fan_Id values cannot safely be
    /// assumed to match hwmon channel indices.
    #[serde(default)]
    pub fan_max_rpm: Vec<i64>,
    /// Userspace processes currently holding the dGPU open — the reason
    /// BIOS may refuse a deactivate-dGPU / iGPU-only switch.
    #[serde(default)]
    pub dgpu_consumers: Vec<legionix_hal::gpu::DGpuConsumer>,
    /// True only when this snapshot explicitly requested the expensive
    /// `/proc/*/fd` inventory. Periodic telemetry leaves the previous UI
    /// inventory untouched; an explicitly requested failed scan fails closed.
    #[serde(default)]
    pub dgpu_consumers_scan_requested: bool,
    /// False when the `/proc`/DRM holder scan was incomplete. Unload controls
    /// must fail closed because an unobserved compositor may own the device.
    #[serde(default)]
    pub dgpu_consumers_scan_complete: bool,
    /// Extra temperatures (chassis, Wi-Fi module, SSDs) that don't have
    /// their own big card. Rendered as compact rows in the Cooling widget.
    #[serde(default)]
    pub extra_temps: Vec<TempEntry>,
    /// True when at least one NVIDIA kernel module is currently loaded.
    /// This is driver state, independent of firmware policy and PCI power.
    #[serde(default)]
    pub nvidia_loaded: bool,
    /// Exact NVIDIA kernel-module set observed in `/proc/modules`.
    #[serde(default)]
    pub nvidia_modules: Vec<String>,
    /// Whether NVIDIA currently owns an enabled connected DRM output.
    /// `None` means the DRM scan was incomplete; safety controls fail closed.
    #[serde(default)]
    pub nvidia_active_display: Option<bool>,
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

/// Narrow, high-frequency sample used by the tray. It intentionally omits
/// battery, GPU, module and fan-table inventory performed by [`snapshot`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TraySample {
    pub cpu_temp_c: Option<i64>,
    pub fans: Vec<i64>,
    pub fan_readings: Vec<FanReading>,
    pub fan_max_rpm: Vec<i64>,
    pub cpu_freq_mhz: Option<i64>,
    pub cpu_power_w: Option<f32>,
    /// AC adapter state — the tray's power-source automation trigger.
    pub ac_online: Option<bool>,
}

#[derive(Debug, Default)]
struct FanMaxCache {
    refreshed_at: Option<Instant>,
    retry_after: Duration,
    value: Vec<i64>,
}

impl FanMaxCache {
    fn clear(&mut self) {
        self.refreshed_at = None;
        self.retry_after = Duration::ZERO;
        self.value.clear();
    }

    fn get_or_refresh<F>(&mut self, now: Instant, read: F) -> Vec<i64>
    where
        F: FnOnce() -> Result<Vec<u32>>,
    {
        if let Some(at) = self.refreshed_at
            && now.duration_since(at) < self.retry_after
        {
            return self.value.clone();
        }
        match read() {
            Ok(values) if !values.is_empty() => {
                self.value = values.into_iter().map(i64::from).collect();
                self.retry_after = Duration::from_secs(60);
            }
            Ok(_) => {
                self.value.clear();
                self.retry_after = Duration::from_secs(10);
            }
            Err(error) => {
                log::debug!("tray fan maximum refresh unavailable: {error}");
                self.retry_after = Duration::from_secs(10);
            }
        }
        self.refreshed_at = Some(now);
        self.value.clone()
    }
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

fn cpu_vendor() -> Option<String> {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("vendor_id\t: ").map(str::to_owned))
}

fn read_msr(cpu: u32, register: u64) -> Option<u64> {
    let file = File::open(format!("/dev/cpu/{cpu}/msr")).ok()?;
    let mut bytes = [0_u8; 8];
    file.read_at(&mut bytes, register).ok()?;
    Some(u64::from_le_bytes(bytes))
}

fn rapl_energy_unit_j(register: u64) -> Option<f64> {
    let exponent = ((register >> 8) & 0x1f) as i32;
    let unit = 2_f64.powi(-exponent);
    (unit.is_normal() && unit < 1.0).then_some(unit)
}

fn physical_core_cpus() -> Vec<u32> {
    let mut seen = BTreeSet::new();
    let mut cpus = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/devices/system/cpu") else {
        return cpus;
    };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(number) = name.strip_prefix("cpu").and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let topology = entry.path().join("topology");
        let package = std::fs::read_to_string(topology.join("physical_package_id"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        let core = std::fs::read_to_string(topology.join("core_id"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        if let (Some(package), Some(core)) = (package, core)
            && seen.insert((package, core))
        {
            cpus.push(number);
        }
    }
    cpus.sort_unstable();
    cpus
}

fn read_intel_msr_energy() -> Option<CpuEnergyReading> {
    // Intel SDM: RAPL power unit, package energy, and PP0/core energy.
    const MSR_RAPL_POWER_UNIT: u64 = 0x606;
    const MSR_PKG_ENERGY_STATUS: u64 = 0x611;
    const MSR_PP0_ENERGY_STATUS: u64 = 0x639;
    let unit_j = rapl_energy_unit_j(read_msr(0, MSR_RAPL_POWER_UNIT)?)?;
    let package = read_msr(0, MSR_PKG_ENERGY_STATUS)? as u32;
    let cores = read_msr(0, MSR_PP0_ENERGY_STATUS)? as u32;
    Some(CpuEnergyReading::IntelMsr {
        unit_j,
        package,
        cores,
    })
}

fn read_amd_msr_energy() -> Option<CpuEnergyReading> {
    // AMD PPR: RAPL units, package energy, and per-physical-core energy.
    const MSR_RAPL_PWR_UNIT: u64 = 0xc001_0299;
    const MSR_CORE_ENERGY_STAT: u64 = 0xc001_029a;
    const MSR_PKG_ENERGY_STAT: u64 = 0xc001_029b;
    let unit_j = rapl_energy_unit_j(read_msr(0, MSR_RAPL_PWR_UNIT)?)?;
    let package = read_msr(0, MSR_PKG_ENERGY_STAT)?;
    let cores = physical_core_cpus()
        .into_iter()
        .filter_map(|cpu| read_msr(cpu, MSR_CORE_ENERGY_STAT).map(|raw| (cpu, raw as u32)))
        .collect::<Vec<_>>();
    Some(CpuEnergyReading::AmdMsr {
        unit_j,
        package,
        cores,
    })
}

fn read_cpu_energy() -> Option<CpuEnergyReading> {
    match cpu_vendor().as_deref() {
        Some("AuthenticAMD") => read_amd_msr_energy().or_else(|| {
            read_rapl_energy_uj().map(|package_uj| CpuEnergyReading::Rapl { package_uj })
        }),
        Some("GenuineIntel") => read_intel_msr_energy().or_else(|| {
            read_rapl_energy_uj().map(|package_uj| CpuEnergyReading::Rapl { package_uj })
        }),
        _ => read_rapl_energy_uj().map(|package_uj| CpuEnergyReading::Rapl { package_uj }),
    }
}

fn watts(delta_j: f64, dt: f32) -> Option<f32> {
    let watts = delta_j / f64::from(dt);
    (watts.is_finite() && (0.0..=1_000.0).contains(&watts)).then_some(watts as f32)
}

fn power_delta(
    previous: &CpuEnergyReading,
    current: &CpuEnergyReading,
    dt: f32,
) -> Option<(f32, Option<f32>)> {
    match (previous, current) {
        (
            CpuEnergyReading::Rapl { package_uj: old },
            CpuEnergyReading::Rapl { package_uj: new },
        ) => watts(new.wrapping_sub(*old) as f64 / 1_000_000.0, dt).map(|package| (package, None)),
        (
            CpuEnergyReading::IntelMsr {
                unit_j,
                package: old_package,
                cores: old_cores,
            },
            CpuEnergyReading::IntelMsr {
                package: new_package,
                cores: new_cores,
                ..
            },
        ) => {
            let package = watts(new_package.wrapping_sub(*old_package) as f64 * unit_j, dt)?;
            let cores = watts(new_cores.wrapping_sub(*old_cores) as f64 * unit_j, dt);
            Some((package, cores))
        }
        (
            CpuEnergyReading::AmdMsr {
                unit_j,
                package: old_package,
                cores: old_cores,
            },
            CpuEnergyReading::AmdMsr {
                package: new_package,
                cores: new_cores,
                ..
            },
        ) => {
            let package = watts(new_package.wrapping_sub(*old_package) as f64 * unit_j, dt)?;
            let mut core_delta = 0_u64;
            let mut matched = 0_usize;
            for (cpu, new) in new_cores {
                if let Some((_, old)) = old_cores.iter().find(|(old_cpu, _)| old_cpu == cpu) {
                    core_delta = core_delta.saturating_add(new.wrapping_sub(*old) as u64);
                    matched += 1;
                }
            }
            let cores = (matched > 0)
                .then(|| watts(core_delta as f64 * unit_j, dt))
                .flatten();
            Some((package, cores))
        }
        _ => None,
    }
}

fn sample_cpu_power_w() -> (Option<f32>, Option<f32>) {
    let now = Instant::now();
    let Some(reading) = read_cpu_energy() else {
        if NO_CPU_POWER_SOURCE_LOGGED.set(()).is_ok() {
            log::info!(
                "telemetry: CPU power unavailable: no readable RAPL powercap or supported /dev/cpu/*/msr energy counter"
            );
        }
        return (None, None);
    };
    let Ok(mut last) = CPU_ENERGY_LAST.lock() else {
        return (None, None);
    };
    match last.as_ref() {
        None => {
            *last = Some(CpuEnergySample {
                at: now,
                reading,
                package_w: None,
                cores_w: None,
            });
            (None, None)
        }
        Some(previous) => {
            let dt = now.duration_since(previous.at).as_secs_f32();
            if dt < 0.1 {
                return (previous.package_w, previous.cores_w);
            }
            let Some((package_w, cores_w)) = power_delta(&previous.reading, &reading, dt) else {
                // A source changed (for example the msr driver appeared) or a
                // counter reset. Prime the new source and wait one interval.
                *last = Some(CpuEnergySample {
                    at: now,
                    reading,
                    package_w: None,
                    cores_w: None,
                });
                return (None, None);
            };
            *last = Some(CpuEnergySample {
                at: now,
                reading,
                package_w: Some(package_w),
                cores_w,
            });
            (Some(package_w), cores_w)
        }
    }
}

fn sample_gpus(query_nvidia_metrics: bool) -> Vec<GpuSnapshot> {
    legionix_hal::gpu::discover_with_nvidia_metrics(query_nvidia_metrics)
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
            runtime_status: g.runtime_status(),
            vendor_driver_bound: g.vendor_driver_bound(),
        })
        .collect()
}

/// Pick out "interesting" temperatures the top-of-dashboard cards don't
/// already surface: the ACPI thermal zone, Wi-Fi module, SSDs (both NVMe extras
/// beyond the top-level nvme_temp_c, and any SATA drives via drivetemp).
/// We deliberately skip k10temp / coretemp / amdgpu / nvidia / yogafan /
/// legionix — they belong to the CPU / GPU / fan panels.
fn sample_extra_temps(hwmons: &[&Hwmon]) -> Vec<TempEntry> {
    let mut out = Vec::new();
    // ACPI thermal zone. Its meaning is firmware-defined and varies per
    // model (skin sensor on some chassis, CPU-tracking on 16APH8), so the
    // label stays "acpi" rather than guessing "chassis". Labels are i18n
    // keys resolved on the GUI side, so the daemon stays locale-agnostic
    // (systemd runs it under C locale by default).
    if let Some(h) = hwmon_by_name(hwmons, "acpitz")
        && let Some(c) = temp1_c(h)
    {
        out.push(TempEntry {
            label: "acpi".into(),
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

fn fan_role_from_driver_label(label: &str) -> Option<FanRole> {
    match label.trim().to_ascii_lowercase().as_str() {
        "cpu" | "cpu fan" => Some(FanRole::Cpu),
        "gpu" | "gpu fan" => Some(FanRole::Gpu),
        _ => None,
    }
}

fn fan_role_from_firmware_id(id: u32) -> Option<FanRole> {
    match id {
        0x0403_0001 => Some(FanRole::Cpu),
        0x0403_0002 => Some(FanRole::Gpu),
        _ => None,
    }
}

fn assign_auxiliary_roles(readings: &mut [FanReading]) {
    let has_cpu = readings.iter().any(|fan| fan.role == Some(FanRole::Cpu));
    let has_gpu = readings.iter().any(|fan| fan.role == Some(FanRole::Gpu));
    if has_cpu && has_gpu {
        for fan in readings {
            if fan.role.is_none() && fan.firmware_id.is_some_and(|id| id > 0x0403_0002) {
                fan.role = Some(FanRole::Auxiliary);
            }
        }
    }
}

fn read_fans(h: &Hwmon) -> Vec<FanReading> {
    let mut readings: Vec<FanReading> = h
        .fans()
        .iter()
        .filter_map(|(&channel, sensor)| {
            let rpm = sensor.read_input().ok()?.as_rpm() as i64;
            let fallback_name = format!("fan{channel}");
            let sensor_name = sensor.name();
            let driver_label = (sensor_name != fallback_name).then_some(sensor_name);
            let firmware_id = (h.name() == "legionix").then_some(0x0403_0000 | u32::from(channel));
            let role = driver_label
                .as_deref()
                .and_then(fan_role_from_driver_label)
                .or_else(|| firmware_id.and_then(fan_role_from_firmware_id));
            Some(FanReading {
                rpm,
                role,
                driver_label,
                source: h.name().to_string(),
                channel,
                firmware_id,
            })
        })
        .collect();

    // Extra capability-addressed channels are auxiliary only after the driver
    // has authoritatively identified both primary roles. Otherwise leave them
    // unknown instead of inferring a missing CPU/GPU role by index.
    assign_auxiliary_roles(&mut readings);
    readings
}

fn sample_fans(hwmons: &[&Hwmon]) -> Vec<FanReading> {
    // Preference order for the fan RPM source:
    //   1. `lenovo_wmi_other` — capability-gated in-tree driver.
    //   2. `legionix` — compatibility bridge for endpoints mainline does not
    //      expose on this boot.
    //   3. Any other non-yogafan hwmon publishing `fan_input`.
    //   4. `yogafan` — last resort. Its output is unpredictable across
    //      Legion generations (sometimes real RPM, sometimes fan-level
    //      0-10 that presents as tiny "RPM", sometimes 0). Ship it only
    //      when nothing better is available — better a rough number than
    //      an empty panel.
    for preferred in ["lenovo_wmi_other", "legionix"] {
        let Some(h) = hwmons.iter().find(|h| h.name() == preferred) else {
            continue;
        };
        let readings = read_fans(h);
        if !readings.is_empty() {
            note_fan_source(preferred, readings.len());
            return readings;
        }
    }
    let others: Vec<FanReading> = hwmons
        .iter()
        .filter(|h| !matches!(h.name(), "yogafan" | "legionix" | "lenovo_wmi_other"))
        .flat_map(|h| read_fans(h))
        .collect();
    if !others.is_empty() {
        note_fan_source("kernel fan hwmon", others.len());
        return others;
    }
    let fallback: Vec<FanReading> = hwmons
        .iter()
        .filter(|h| h.name() == "yogafan")
        .flat_map(|h| read_fans(h))
        .collect();
    if fallback.is_empty() {
        note_fan_source("none", 0);
        log_no_fan_source_once();
    } else {
        note_fan_source("yogafan fallback", fallback.len());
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

/// Read the chassis battery's status without confusing a Bluetooth mouse or
/// keyboard (`scope=Device`) for the laptop battery.
fn physical_battery_status_in(root: &Path) -> Option<String> {
    let mut entries = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    entries.sort();
    entries.into_iter().find_map(|path| {
        let ty = std::fs::read_to_string(path.join("type")).ok()?;
        if ty.trim() != "Battery" {
            return None;
        }
        let device_scoped = std::fs::read_to_string(path.join("scope"))
            .is_ok_and(|scope| scope.trim().eq_ignore_ascii_case("Device"));
        let absent = std::fs::read_to_string(path.join("present"))
            .is_ok_and(|present| present.trim() == "0");
        if device_scoped || absent {
            return None;
        }
        std::fs::read_to_string(path.join("status"))
            .ok()
            .map(|status| status.trim().to_owned())
    })
}

/// Populate every `battery_*` field on the snapshot using the starship-battery
/// crate. The authoritative status is read separately from the physical
/// system-scoped battery selected above.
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
    let sysfs_status = physical_battery_status_in(Path::new("/sys/class/power_supply"));
    let (status, state_sign) = match bat.state() {
        BatteryState::Charging => ("Charging", 1.0f32),
        BatteryState::Discharging => ("Discharging", -1.0),
        BatteryState::Full => ("Full", 1.0),
        BatteryState::Empty => ("Empty", -1.0),
        _ => ("Unknown", 1.0),
    };
    let status = sysfs_status.unwrap_or_else(|| status.into());
    let sign = if status == "Discharging" {
        -1.0
    } else {
        state_sign
    };
    snap.battery_status = Some(status.clone());
    snap.battery_energy_now_wh = Some(bat.energy().get::<watt_hour>());
    snap.battery_energy_full_wh = Some(bat.energy_full().get::<watt_hour>());
    snap.battery_energy_full_design_wh = Some(bat.energy_full_design().get::<watt_hour>());
    let rate_w = bat.energy_rate().get::<watt>();
    snap.battery_power_w = Some(sign * rate_w);
    if status == "Discharging" && rate_w > 0.05 {
        snap.system_power_w = Some(rate_w);
    }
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

pub fn tray_sample() -> Result<TraySample> {
    let hwmons_container = parse_hwmons()
        .inspect_err(|error| log::warn!("libmedium: tray hwmon parse failed: {error}"))
        .ok();
    let hwmons: Vec<&Hwmon> = hwmons_container
        .as_ref()
        .map(|container| container.into_iter().collect())
        .unwrap_or_default();
    let mut temperatures = Snapshot::default();
    sample_temps(&hwmons, &mut temperatures);
    let (cpu_power_w, _) = sample_cpu_power_w();
    let bridge_available = crate::firmware::wmi_bridge::available();
    let fan_max_rpm = TRAY_FAN_MAX_CACHE
        .lock()
        .map(|mut cache| {
            if !bridge_available {
                cache.clear();
                Vec::new()
            } else {
                cache.get_or_refresh(Instant::now(), || {
                    crate::firmware::wmi_bridge::get_fan_max_rpm()
                })
            }
        })
        .unwrap_or_default();
    let fan_readings = sample_fans(&hwmons);
    let fans = fan_readings.iter().map(|fan| fan.rpm).collect();
    Ok(TraySample {
        cpu_temp_c: temperatures.cpu_temp_c,
        fans,
        fan_readings,
        fan_max_rpm,
        cpu_freq_mhz: read_cpu_freq_mhz(),
        cpu_power_w,
        ac_online: sample_ac_online(),
    })
}

fn should_query_nvidia_metrics(
    gpu_mode: Option<u32>,
    has_workload: bool,
    active_display: bool,
) -> bool {
    matches!(gpu_mode, Some(mode) if mode != 1) && (has_workload || active_display)
}

fn is_nvidia_metrics_observer(name: &str) -> bool {
    name == "nvidia-smi"
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SnapshotScope {
    Full,
    Telemetry,
}

impl SnapshotScope {
    fn includes_dgpu_consumers(self) -> bool {
        self == Self::Full
    }
}

/// Complete inventory for explicit status/diagnostics refreshes.
pub fn snapshot() -> Result<Snapshot> {
    snapshot_with_scope(SnapshotScope::Full)
}

/// High-frequency live telemetry. This deliberately does not walk
/// `/proc/*/fd`; dGPU holder inventory belongs to explicit status refreshes
/// and fresh mutation preflights.
pub fn telemetry_snapshot() -> Result<Snapshot> {
    snapshot_with_scope(SnapshotScope::Telemetry)
}

fn snapshot_with_scope(scope: SnapshotScope) -> Result<Snapshot> {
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

    snap.fan_readings = sample_fans(&hwmons);
    snap.fans = snap.fan_readings.iter().map(|fan| fan.rpm).collect();

    snap.ac_online = sample_ac_online();
    sample_battery(&mut snap);
    snap.battery_conservation = observe_firmware_probe(
        "ideapad_laptop.conservation_mode",
        crate::battery::conservation(),
    );

    snap.cpu_freq_mhz = read_cpu_freq_mhz();
    snap.cpu_util_pct = sample_cpu_util_pct();
    let (package_power_w, core_power_w) = sample_cpu_power_w();
    snap.cpu_power_w = package_power_w;
    snap.cpu_core_power_w = core_power_w;

    let (mem_used, mem_total) = sample_mem();
    snap.mem_used_gib = mem_used;
    snap.mem_total_gib = mem_total;

    snap.rapid_charge = observe_optional_firmware_probe(
        "ideapad_laptop.rapid_charge",
        crate::firmware::ideapad::rapid_charge(),
    );
    snap.fn_lock = observe_optional_firmware_probe(
        "ideapad_laptop.fn_lock",
        crate::firmware::ideapad::fn_lock(),
    );
    snap.camera_power = observe_optional_firmware_probe(
        "ideapad_laptop.camera_power",
        crate::firmware::ideapad::camera_power(),
    );
    snap.usb_charging = observe_optional_firmware_probe(
        "ideapad_laptop.usb_charging",
        crate::firmware::ideapad::usb_charging(),
    );

    snap.dgpu_consumers_scan_requested = scope.includes_dgpu_consumers();
    if snap.dgpu_consumers_scan_requested {
        match legionix_hal::gpu::dgpu_consumers_checked() {
            Ok(consumers) => {
                snap.dgpu_consumers = consumers;
                snap.dgpu_consumers_scan_complete = true;
            }
            Err(error) => log::warn!("NVIDIA consumer scan unavailable: {error}"),
        }
    }
    snap.extra_temps = sample_extra_temps(&hwmons);
    snap.nvidia_modules = legionix_hal::gpu::nvidia_loaded_modules();
    snap.nvidia_loaded = !snap.nvidia_modules.is_empty();
    snap.nvidia_active_display = legionix_hal::gpu::nvidia_active_display_connected()
        .inspect_err(|error| log::warn!("NVIDIA display ownership unavailable: {error}"))
        .ok();
    snap.nvidia_boot_blacklisted = legionix_hal::gpu::nvidia_boot_blacklisted();

    if crate::firmware::wmi_bridge::available() {
        snap.gpu_modes = observe_firmware_probe(
            "wmi_bridge.gpu_working_modes",
            crate::firmware::wmi_bridge::supported_gpu_modes(),
        )
        .map(|modes| modes.into_iter().map(|mode| mode as u32).collect())
        .unwrap_or_default();
        snap.gpu_mode = observe_firmware_probe(
            "wmi_bridge.gpu_working_mode",
            crate::firmware::wmi_bridge::get_gpu_mode(),
        )
        .map(|m| m as u32);
        snap.dgpu_deactivation_supported =
            crate::firmware::wmi_bridge::dgpu_deactivation_available();
        // This legacy diagnostic bit is optional and is not an apply verdict.
        // Do not emit a warning on every snapshot when capability discovery
        // intentionally withheld the endpoint.
        snap.gpu_mode_applied = crate::firmware::wmi_bridge::gpu_mode_status_available()
            .then(|| {
                observe_firmware_probe(
                    "wmi_bridge.gpu_mode_status",
                    crate::firmware::wmi_bridge::get_gpu_mode_status(),
                )
            })
            .flatten();
        snap.fan_curve = observe_firmware_probe(
            "wmi_bridge.fan_curve",
            crate::firmware::wmi_bridge::get_fan_curve(),
        )
        .map(|arr| arr.to_vec());
        snap.fan_tables = observe_firmware_probe(
            "wmi_bridge.fan_table",
            crate::firmware::wmi_bridge::get_fan_tables(),
        )
        .map(|tables| {
            tables
                .into_iter()
                .map(|table| FanTableSnapshot {
                    instance: table.instance,
                    mode: table.mode,
                    fan_id: table.fan_id,
                    sensor_id: table.sensor_id,
                    speeds_rpm: table.speeds_rpm,
                    temps_c: table.temps_c,
                })
                .collect()
        })
        .unwrap_or_default();
        snap.fan_max_rpm = observe_firmware_probe(
            "wmi_bridge.fan_max_rpm",
            crate::firmware::wmi_bridge::get_fan_max_rpm(),
        )
        .map(|v| v.into_iter().map(|x| x as i64).collect())
        .unwrap_or_default();
    }

    // `nvidia-smi` wakes an Optimus dGPU or prolongs its D0 residency. Query
    // vendor metrics only when a real workload already holds NVIDIA or it
    // owns an active display, and the firmware policy is not iGPU-only.
    // Driver-owned bookkeeping and an existing nvidia-smi observer are not
    // workload evidence: spawning our own query for either would only prolong
    // D0 residency. Runtime/D-state and binding remain observable through
    // non-waking sysfs fields in every snapshot.
    let has_nvidia_workload = snap.dgpu_consumers.iter().any(|consumer| {
        !legionix_hal::gpu::is_system_dgpu_holder(&consumer.name)
            && !is_nvidia_metrics_observer(&consumer.name)
    });
    let query_nvidia_metrics = should_query_nvidia_metrics(
        snap.gpu_mode,
        has_nvidia_workload,
        snap.nvidia_active_display == Some(true),
    );
    snap.gpus = sample_gpus(query_nvidia_metrics);
    snap.has_igpu = snap.gpus.iter().any(|g| g.kind == "Integrated");

    Ok(snap)
}

#[cfg(test)]
mod tray_cache_tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fan(role: Option<FanRole>, channel: u16) -> FanReading {
        FanReading {
            rpm: 3000,
            role,
            driver_label: None,
            source: "legionix".to_string(),
            channel,
            firmware_id: Some(0x0403_0000 | u32::from(channel)),
        }
    }

    #[test]
    fn fan_roles_use_driver_semantics_or_exact_firmware_capability() {
        assert_eq!(fan_role_from_driver_label("CPU"), Some(FanRole::Cpu));
        assert_eq!(fan_role_from_driver_label("gpu fan"), Some(FanRole::Gpu));
        assert_eq!(fan_role_from_driver_label("Firmware fan 0x04030001"), None);
        assert_eq!(fan_role_from_driver_label("fan1"), None);
        assert_eq!(fan_role_from_firmware_id(0x0403_0001), Some(FanRole::Cpu));
        assert_eq!(fan_role_from_firmware_id(0x0403_0002), Some(FanRole::Gpu));
        assert_eq!(fan_role_from_firmware_id(0x0403_0003), None);
    }

    #[test]
    fn extra_channels_become_auxiliary_only_beside_a_known_role() {
        let mut identified = vec![
            fan(Some(FanRole::Cpu), 1),
            fan(Some(FanRole::Gpu), 2),
            fan(None, 3),
        ];
        assign_auxiliary_roles(&mut identified);
        assert_eq!(identified[2].role, Some(FanRole::Auxiliary));

        let mut incomplete = vec![fan(Some(FanRole::Cpu), 1), fan(None, 2)];
        assign_auxiliary_roles(&mut incomplete);
        assert!(incomplete[1].role.is_none());
    }

    #[test]
    fn legacy_fan_snapshot_without_identity_remains_compatible() {
        let snapshot: Snapshot = serde_json::from_value(serde_json::json!({
            "fans": [3100, 3200]
        }))
        .unwrap();
        assert_eq!(snapshot.fans, vec![3100, 3200]);
        assert!(snapshot.fan_readings.is_empty());
    }

    #[test]
    fn fan_max_cache_uses_long_success_ttl() {
        let start = Instant::now();
        let mut cache = FanMaxCache::default();
        assert_eq!(
            cache.get_or_refresh(start, || Ok(vec![5100, 4900])),
            vec![5100, 4900]
        );
        assert_eq!(
            cache.get_or_refresh(start + Duration::from_secs(59), || {
                panic!("cache should not refresh before success TTL")
            }),
            vec![5100, 4900]
        );
        assert_eq!(
            cache.get_or_refresh(start + Duration::from_secs(60), || Ok(vec![5200, 5000])),
            vec![5200, 5000]
        );
    }

    #[test]
    fn fan_max_cache_retries_missing_data_quickly() {
        let start = Instant::now();
        let mut cache = FanMaxCache::default();
        assert!(
            cache
                .get_or_refresh(start, || Ok(Vec::<u32>::new()))
                .is_empty()
        );
        assert!(
            cache
                .get_or_refresh(start + Duration::from_secs(9), || {
                    panic!("empty result should retain its short retry TTL")
                })
                .is_empty()
        );
        assert_eq!(
            cache.get_or_refresh(start + Duration::from_secs(10), || Ok(vec![4800])),
            vec![4800]
        );
        cache.clear();
        assert!(cache.value.is_empty());
    }

    #[test]
    fn fan_max_cache_drops_stale_value_on_authoritative_empty_result() {
        let start = Instant::now();
        let mut cache = FanMaxCache::default();
        assert_eq!(cache.get_or_refresh(start, || Ok(vec![5100])), vec![5100]);
        assert!(
            cache
                .get_or_refresh(start + Duration::from_secs(60), || Ok(Vec::new()))
                .is_empty()
        );
    }

    #[test]
    fn periodic_telemetry_excludes_dgpu_consumer_inventory() {
        assert!(SnapshotScope::Full.includes_dgpu_consumers());
        assert!(!SnapshotScope::Telemetry.includes_dgpu_consumers());
    }

    #[test]
    fn physical_battery_status_ignores_device_scoped_peripherals() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "legionix-power-supply-{}-{unique}",
            std::process::id()
        ));
        let mouse = root.join("hidpp_battery_0");
        let laptop = root.join("BAT0");
        std::fs::create_dir_all(&mouse).unwrap();
        std::fs::create_dir_all(&laptop).unwrap();
        for (path, values) in [
            (
                &mouse,
                [
                    ("type", "Battery"),
                    ("scope", "Device"),
                    ("present", "1"),
                    ("status", "Discharging"),
                ],
            ),
            (
                &laptop,
                [
                    ("type", "Battery"),
                    ("scope", "System"),
                    ("present", "1"),
                    ("status", "Charging"),
                ],
            ),
        ] {
            for (name, value) in values {
                std::fs::write(path.join(name), value).unwrap();
            }
        }

        assert_eq!(
            physical_battery_status_in(&root).as_deref(),
            Some("Charging")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn nvidia_metrics_never_override_igpu_only_policy() {
        assert!(!should_query_nvidia_metrics(Some(1), true, true));
        assert!(!should_query_nvidia_metrics(Some(1), true, false));
    }

    #[test]
    fn nvidia_metrics_require_preexisting_runtime_use() {
        assert!(!should_query_nvidia_metrics(Some(0), false, false));
        assert!(should_query_nvidia_metrics(Some(0), true, false));
        assert!(should_query_nvidia_metrics(Some(0), false, true));
        assert!(!should_query_nvidia_metrics(None, true, true));
    }

    #[test]
    fn nvidia_smi_is_not_evidence_for_an_additional_vendor_query() {
        assert!(is_nvidia_metrics_observer("nvidia-smi"));
        assert!(!is_nvidia_metrics_observer("blender"));
    }
}
