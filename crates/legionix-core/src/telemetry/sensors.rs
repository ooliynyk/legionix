//! Read-only telemetry: temperatures, fan speeds, AC/battery state.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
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
/// Authoritative configured CPU PL1, populated only by explicit daemon
/// refreshes after profile/attribute provider read-back. Periodic telemetry
/// must never turn this cache miss into firmware or profile I/O.
static CPU_POWER_LIMIT_W: LazyLock<Mutex<Option<f32>>> = LazyLock::new(|| Mutex::new(None));
static STORAGE_COUNTERS_LAST: LazyLock<Mutex<BTreeMap<String, StorageCounterSample>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

const BLOCK_SECTOR_BYTES: u64 = 512;
const STORAGE_RATE_MIN_INTERVAL: Duration = Duration::from_millis(100);
const STORAGE_RATE_MAX_INTERVAL: Duration = Duration::from_secs(30);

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
    /// Configured board power limit in watts, when an authoritative provider
    /// has already populated the HAL cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power_limit_w: Option<f32>,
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
    /// Firmware-selected boot display owner, when PCI sysfs exposes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_vga: Option<bool>,
}

/// Read-only telemetry for one physical NVMe or SCSI disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageSnapshot {
    /// Kernel-reported WWID, falling back to the device serial when no WWID
    /// exists. Devices without either identity are omitted.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Capacity derived from `/sys/block/<device>/size`, whose unit is always
    /// 512-byte sectors regardless of the device's logical block size.
    pub capacity_bytes: u64,
    /// Aggregate filesystem space only when every counted mount can be
    /// resolved through sysfs to this one physical disk. Multi-device and
    /// otherwise ambiguous stacks remain unavailable instead of being split
    /// heuristically between their members.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filesystem_used_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filesystem_total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_bytes_per_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_bytes_per_sec: Option<u64>,
    /// Fraction of the sample interval during which the kernel's `io_ticks`
    /// counter advanced. This is activity time, not a saturation verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_time_fraction: Option<f32>,
    /// Controller/drive temperature only when hwmon sysfs ancestry proves it
    /// belongs to this block device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<i64>,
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
    /// Configured active-profile PL1/PPT limit. Unlike `cpu_power_w`, this is
    /// a setting rather than measured consumption. It is a pure cached lookup
    /// so high-frequency telemetry never probes profile/attribute providers.
    #[serde(default)]
    pub cpu_power_limit_w: Option<f32>,
    /// CPU-core-domain power in watts when the processor exposes a separate
    /// hardware energy counter. Package power includes additional SoC/I/O.
    #[serde(default)]
    pub cpu_core_power_w: Option<f32>,
    /// Every GPU present in the machine (one entry per iGPU/dGPU).
    #[serde(default)]
    pub gpus: Vec<GpuSnapshot>,
    /// Physical NVMe and SCSI disks discovered under `/sys/block`.
    #[serde(default)]
    pub storage: Vec<StorageSnapshot>,
    #[serde(default)]
    pub mem_used_gib: Option<f32>,
    #[serde(default)]
    pub mem_total_gib: Option<f32>,
    /// Hottest readable DIMM thermal sensor. Present only when the bound
    /// hwmon driver itself identifies a JEDEC DIMM temperature source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_temp_c: Option<i64>,
    #[serde(default)]
    pub rapid_charge: Option<bool>,
    #[serde(default)]
    pub fn_lock: Option<bool>,
    #[serde(default)]
    pub camera_power: Option<bool>,
    /// Always-on USB charging (ideapad `usb_charging`); `None` when absent.
    #[serde(default)]
    pub usb_charging: Option<bool>,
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
    /// Extra temperatures (chassis, Wi-Fi module, SSDs) that don't have
    /// their own big card. Rendered as compact rows in the Cooling widget.
    #[serde(default)]
    pub extra_temps: Vec<TempEntry>,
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

fn is_acpi_hwmon_name(name: &str) -> bool {
    name == "acpitz" || name.starts_with("acpitz_")
}

fn is_dimm_thermal_hwmon_name(name: &str) -> bool {
    matches!(name, "spd5118" | "jc42")
}

/// Select the hottest valid DIMM reading across all authoritative chips.
///
/// `spd5118` and `jc42` are exact kernel hwmon driver names for DDR5 SPD-hub
/// and JEDEC JC42 DIMM thermal sensors. We deliberately do not infer memory
/// temperature from labels, I2C location, ACPI zones, or unrelated hwmon
/// sources. Taking the maximum is deterministic and conservatively represents
/// multiple populated DIMMs.
fn select_memory_temp_c<'a>(
    readings: impl IntoIterator<Item = (&'a str, Option<f64>)>,
) -> Option<i64> {
    readings
        .into_iter()
        .filter_map(|(source, value)| {
            if !is_dimm_thermal_hwmon_name(source) {
                return None;
            }
            let value = value?;
            value.is_finite().then_some(value)
        })
        .max_by(f64::total_cmp)
        .map(|value| value.round() as i64)
}

fn sample_memory_temp_c(hwmons: &[&Hwmon]) -> Option<i64> {
    select_memory_temp_c(hwmons.iter().flat_map(|hwmon| {
        hwmon.temps().values().map(move |sensor| {
            (
                hwmon.name(),
                sensor
                    .read_input()
                    .ok()
                    .map(|temperature| temperature.as_degrees_celsius()),
            )
        })
    }))
}

/// First `temp1_input` value on the given hwmon, in whole degrees Celsius.
fn temp1_c(hwmon: &Hwmon) -> Option<i64> {
    let (_, sensor) = hwmon.temps().iter().next()?;
    let temp = sensor.read_input().ok()?;
    Some(temp.as_degrees_celsius().round() as i64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StorageCounters {
    diskseq: u64,
    read_sectors: u64,
    write_sectors: u64,
    io_ticks_ms: u64,
}

#[derive(Clone, Debug)]
struct StorageCounterSample {
    at: Instant,
    counters: StorageCounters,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct StorageRates {
    read_bytes_per_sec: u64,
    write_bytes_per_sec: u64,
    active_time_fraction: f32,
}

struct StorageObservation {
    snapshot: StorageSnapshot,
    counters: Option<StorageCounters>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FilesystemUsage {
    used_bytes: u64,
    total_bytes: u64,
}

fn read_trimmed(path: &Path) -> Option<String> {
    let value = std::fs::read_to_string(path).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

fn decode_mountinfo_path(value: &str) -> PathBuf {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\'
            && index + 3 < bytes.len()
            && bytes[index + 1..=index + 3].iter().all(u8::is_ascii_digit)
        {
            let octal = &bytes[index + 1..=index + 3];
            if octal.iter().all(|digit| matches!(digit, b'0'..=b'7')) {
                decoded.push((octal[0] - b'0') * 64 + (octal[1] - b'0') * 8 + octal[2] - b'0');
                index += 4;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    PathBuf::from(std::ffi::OsString::from_vec(decoded))
}

fn filesystem_usage(path: &Path) -> Option<FilesystemUsage> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is a live NUL-terminated byte string and `stats` points
    // to writable storage which is initialized only on a successful call.
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: statvfs returned success and initialized the complete struct.
    let stats = unsafe { stats.assume_init() };
    if stats.f_frsize == 0 || stats.f_blocks == 0 {
        return None;
    }
    let block_size = u128::from(stats.f_frsize);
    let total = u128::from(stats.f_blocks).checked_mul(block_size)?;
    let free = u128::from(stats.f_bfree).checked_mul(block_size)?;
    let used = total.checked_sub(free)?;
    Some(FilesystemUsage {
        used_bytes: u64::try_from(used).ok()?,
        total_bytes: u64::try_from(total).ok()?,
    })
}

fn physical_storage_owner(sys_dev_block: &Path, major_minor: &str) -> Option<String> {
    fn collect(path: &Path, visited: &mut BTreeSet<PathBuf>, owners: &mut BTreeSet<String>) {
        let Ok(path) = path.canonicalize() else {
            return;
        };
        if !visited.insert(path.clone()) {
            return;
        }

        if path.join("partition").is_file() {
            if let Some(parent) = path.parent() {
                collect(parent, visited, owners);
            }
            return;
        }

        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if name.starts_with("nvme") || name.starts_with("sd") {
            owners.insert(name.to_owned());
            return;
        }

        let Ok(slaves) = std::fs::read_dir(path.join("slaves")) else {
            return;
        };
        for slave in slaves.flatten() {
            collect(&slave.path(), visited, owners);
        }
    }

    let mut owners = BTreeSet::new();
    collect(
        &sys_dev_block.join(major_minor),
        &mut BTreeSet::new(),
        &mut owners,
    );
    (owners.len() == 1)
        .then(|| owners.into_iter().next())
        .flatten()
}

fn mounted_filesystem_usage(
    mountinfo: &Path,
    sys_dev_block: &Path,
) -> BTreeMap<String, FilesystemUsage> {
    let Ok(raw) = std::fs::read_to_string(mountinfo) else {
        return BTreeMap::new();
    };
    let mut seen_filesystems = BTreeSet::new();
    let mut by_disk = BTreeMap::<String, FilesystemUsage>::new();
    for line in raw.lines() {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let (Some(major_minor), Some(mount_point)) = (fields.get(2), fields.get(4)) else {
            continue;
        };
        if !seen_filesystems.insert(*major_minor) {
            continue;
        }
        let Some(owner) = physical_storage_owner(sys_dev_block, major_minor) else {
            continue;
        };
        let Some(usage) = filesystem_usage(&decode_mountinfo_path(mount_point)) else {
            continue;
        };
        let aggregate = by_disk.entry(owner).or_insert(FilesystemUsage {
            used_bytes: 0,
            total_bytes: 0,
        });
        if let (Some(used_bytes), Some(total_bytes)) = (
            aggregate.used_bytes.checked_add(usage.used_bytes),
            aggregate.total_bytes.checked_add(usage.total_bytes),
        ) {
            *aggregate = FilesystemUsage {
                used_bytes,
                total_bytes,
            };
        }
    }
    by_disk
}

fn parse_block_stat(raw: &str, diskseq: u64) -> Option<StorageCounters> {
    let fields = raw
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .ok()?;
    (fields.len() >= 10).then(|| StorageCounters {
        diskseq,
        read_sectors: fields[2],
        write_sectors: fields[6],
        io_ticks_ms: fields[9],
    })
}

fn storage_byte_rate(delta_sectors: u64, elapsed: Duration) -> Option<u64> {
    let bytes = u128::from(delta_sectors).checked_mul(u128::from(BLOCK_SECTOR_BYTES))?;
    let nanos = elapsed.as_nanos();
    let per_second = bytes.checked_mul(1_000_000_000)?.checked_div(nanos)?;
    u64::try_from(per_second).ok()
}

fn storage_rates(
    previous: StorageCounters,
    current: StorageCounters,
    elapsed: Duration,
) -> Option<StorageRates> {
    if previous.diskseq != current.diskseq
        || !(STORAGE_RATE_MIN_INTERVAL..=STORAGE_RATE_MAX_INTERVAL).contains(&elapsed)
    {
        return None;
    }
    let read_sectors = current.read_sectors.checked_sub(previous.read_sectors)?;
    let write_sectors = current.write_sectors.checked_sub(previous.write_sectors)?;
    let io_ticks_ms = current.io_ticks_ms.checked_sub(previous.io_ticks_ms)?;
    let elapsed_ms = elapsed.as_secs_f64() * 1_000.0;
    let active_time_fraction = (io_ticks_ms as f64 / elapsed_ms).clamp(0.0, 1.0) as f32;
    Some(StorageRates {
        read_bytes_per_sec: storage_byte_rate(read_sectors, elapsed)?,
        write_bytes_per_sec: storage_byte_rate(write_sectors, elapsed)?,
        active_time_fraction,
    })
}

fn storage_rates_since(
    previous: Option<&StorageCounterSample>,
    current: StorageCounters,
    now: Instant,
) -> Option<StorageRates> {
    let previous = previous?;
    storage_rates(previous.counters, current, now.duration_since(previous.at))
}

fn stable_storage_id(path: &Path) -> Option<String> {
    for (kind, relative) in [
        ("wwid", "wwid"),
        ("wwid", "device/wwid"),
        ("serial", "device/serial"),
    ] {
        if let Some(value) = read_trimmed(&path.join(relative)) {
            return Some(format!("{kind}:{value}"));
        }
    }
    None
}

fn storage_temperature_c(path: &Path, device_name: &str, hwmons: &[&Hwmon]) -> Option<i64> {
    let wanted_hwmon = if device_name.starts_with("nvme") {
        "nvme"
    } else {
        "drivetemp"
    };
    let block_path = path.canonicalize().ok()?;
    hwmons.iter().find_map(|hwmon| {
        if hwmon.name() != wanted_hwmon {
            return None;
        }
        let hwmon_device = hwmon.path().join("device").canonicalize().ok()?;
        (block_path.starts_with(&hwmon_device) || hwmon_device.starts_with(&block_path))
            .then(|| temp1_c(hwmon))
            .flatten()
    })
}

fn storage_observations(root: &Path, hwmons: &[&Hwmon]) -> Vec<StorageObservation> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut paths = entries
        .flatten()
        .map(|entry| entry.path())
        .collect::<Vec<PathBuf>>();
    paths.sort();
    let mounted_usage = mounted_filesystem_usage(
        Path::new("/proc/self/mountinfo"),
        Path::new("/sys/dev/block"),
    );
    paths
        .into_iter()
        .filter_map(|path| {
            let device_name = path.file_name()?.to_str()?;
            if !device_name.starts_with("nvme") && !device_name.starts_with("sd") {
                return None;
            }
            let id = stable_storage_id(&path)?;
            let capacity_sectors = read_trimmed(&path.join("size"))?.parse::<u64>().ok()?;
            let capacity_bytes = capacity_sectors.checked_mul(BLOCK_SECTOR_BYTES)?;
            let model = read_trimmed(&path.join("device/model"));
            let mounted_usage = mounted_usage.get(device_name).copied();
            let temperature_c = storage_temperature_c(&path, device_name, hwmons);
            let counters = read_trimmed(&path.join("diskseq"))
                .and_then(|value| value.parse::<u64>().ok())
                .zip(read_trimmed(&path.join("stat")))
                .and_then(|(diskseq, stat)| parse_block_stat(&stat, diskseq));
            Some(StorageObservation {
                snapshot: StorageSnapshot {
                    id,
                    model,
                    capacity_bytes,
                    filesystem_used_bytes: mounted_usage.map(|usage| usage.used_bytes),
                    filesystem_total_bytes: mounted_usage.map(|usage| usage.total_bytes),
                    read_bytes_per_sec: None,
                    write_bytes_per_sec: None,
                    active_time_fraction: None,
                    temperature_c,
                },
                counters,
            })
        })
        .collect()
}

fn sample_storage(hwmons: &[&Hwmon]) -> Vec<StorageSnapshot> {
    let mut observations = storage_observations(Path::new("/sys/block"), hwmons);
    let now = Instant::now();
    let Ok(mut previous_by_id) = STORAGE_COUNTERS_LAST.lock() else {
        return observations
            .into_iter()
            .map(|observation| observation.snapshot)
            .collect();
    };
    let previous = std::mem::take(&mut *previous_by_id);
    for observation in &mut observations {
        let Some(current) = observation.counters else {
            continue;
        };
        if let Some(rates) =
            storage_rates_since(previous.get(&observation.snapshot.id), current, now)
        {
            observation.snapshot.read_bytes_per_sec = Some(rates.read_bytes_per_sec);
            observation.snapshot.write_bytes_per_sec = Some(rates.write_bytes_per_sec);
            observation.snapshot.active_time_fraction = Some(rates.active_time_fraction);
        }
        previous_by_id.insert(
            observation.snapshot.id.clone(),
            StorageCounterSample {
                at: now,
                counters: current,
            },
        );
    }
    observations
        .into_iter()
        .map(|observation| observation.snapshot)
        .collect()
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
            power_limit_w: g.power_limit_w(),
            util_pct: g.util_pct(),
            temp_c: g.temp_c(),
            vram_used_mb: g.vram_used_mb(),
            vram_total_mb: g.vram_total_mb(),
            power_state: g.power_state(),
            runtime_status: g.runtime_status(),
            boot_vga: g.boot_vga(),
        })
        .collect()
}

/// Pick out "interesting" temperatures the top-of-dashboard cards don't
/// already surface: the ACPI thermal zone and Wi-Fi module. Physical-drive
/// temperatures live in `Snapshot::storage`, which preserves disk identity.
/// We deliberately skip k10temp / coretemp / amdgpu / nvidia / yogafan /
/// legionix — they belong to the CPU / GPU / fan panels.
fn sample_extra_temps(hwmons: &[&Hwmon]) -> Vec<TempEntry> {
    let mut out = Vec::new();
    // ACPI thermal zone. Its meaning is firmware-defined and varies per
    // model (skin sensor on some chassis, CPU-tracking on 16APH8), so the
    // label stays "acpi" rather than guessing "chassis". Labels are i18n
    // keys resolved on the GUI side, so the daemon stays locale-agnostic
    // (systemd runs it under C locale by default).
    if let Some(h) = hwmons
        .iter()
        .copied()
        .find(|h| is_acpi_hwmon_name(h.name()))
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
    gpu_mode: Option<crate::gpu::GpuMode>,
    has_workload: bool,
    active_display: bool,
) -> bool {
    // Decode by the domain's documented mode table, never by a raw firmware
    // number written twice.
    gpu_mode.is_some_and(|mode| mode.keeps_discrete()) && (has_workload || active_display)
}

fn is_nvidia_metrics_observer(name: &str) -> bool {
    name == "nvidia-smi"
}

/// Whether one connector is actually driving a picture right now.
///
/// Both halves are required, and the `Connected` half is the load-bearing one:
/// a compositor can leave a modeset active on a connector the kernel already
/// reports as unplugged, which is exactly the state that keeps a discrete GPU
/// out of runtime suspend. Treating that as an active display would make this
/// telemetry query the card every couple of seconds and pin it awake — turning
/// the observer into a cause of the thing being observed.
fn connector_drives_display(
    state: legionix_hal::gpu::drm::ConnectorState,
    enabled: Option<bool>,
) -> bool {
    state == legionix_hal::gpu::drm::ConnectorState::Connected && enabled == Some(true)
}

/// Whether a connector on an NVIDIA card currently drives a display.
///
/// Used only to decide whether querying vendor metrics can wake the card;
/// an unreadable topology answers "no" so telemetry never wakes it on a guess.
fn nvidia_owns_enabled_display() -> bool {
    let Ok((cards, connectors)) = legionix_hal::gpu::drm::topology() else {
        return false;
    };
    let Ok(functions) = legionix_hal::gpu::pci::display_functions() else {
        return false;
    };
    connectors.iter().any(|connector| {
        connector_drives_display(connector.state, connector.enabled)
            && cards.iter().any(|card| {
                card.name == connector.card
                    && functions.iter().any(|function| {
                        function.address == card.pci_address && function.is_nvidia()
                    })
            })
    })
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

#[derive(Clone, Copy)]
struct CpuPowerLimitCandidate<'a> {
    profile: &'a str,
    name: &'a str,
    current_w: f64,
}

fn select_cpu_power_limit_w(
    active_profile: &str,
    custom: &[CpuPowerLimitCandidate<'_>],
    standard: &[CpuPowerLimitCandidate<'_>],
) -> Option<f32> {
    let candidates = if active_profile == "custom" {
        custom
    } else {
        standard
    };
    let mut matches = candidates
        .iter()
        .filter(|candidate| candidate.profile == active_profile && candidate.name == "ppt_pl1_spl");
    let candidate = matches.next()?;
    if matches.next().is_some() || !candidate.current_w.is_finite() || candidate.current_w <= 0.0 {
        return None;
    }
    let watts = candidate.current_w as f32;
    (watts.is_finite() && watts > 0.0).then_some(watts)
}

/// Replace the cached configured CPU limit from one verified authoritative
/// inventory. Custom uses only firmware-attribute `current`; every other
/// profile uses only the unique matching standard-profile tunable `current`.
pub fn cache_authoritative_cpu_power_limit(
    active_profile: &str,
    custom_attributes: &[crate::attributes::Attribute],
    standard_tunables: &[crate::profile_tuning::ProfileTunable],
) -> Option<f32> {
    let custom = custom_attributes
        .iter()
        .map(|attribute| CpuPowerLimitCandidate {
            profile: "custom",
            name: &attribute.name,
            current_w: attribute.current as f64,
        })
        .collect::<Vec<_>>();
    let standard = standard_tunables
        .iter()
        .map(|tunable| CpuPowerLimitCandidate {
            profile: &tunable.profile,
            name: &tunable.name,
            current_w: tunable.current as f64,
        })
        .collect::<Vec<_>>();
    let selected = select_cpu_power_limit_w(active_profile, &custom, &standard);
    let mut cached = CPU_POWER_LIMIT_W
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *cached = selected;
    selected
}

/// Invalidate configured CPU-limit telemetry before a mutation can make the
/// authoritative provider state diverge from the last verified read-back.
pub fn clear_cpu_power_limit_cache() {
    let mut cached = CPU_POWER_LIMIT_W
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *cached = None;
}

fn cached_cpu_power_limit_w() -> Option<f32> {
    *CPU_POWER_LIMIT_W
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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
    snap.cpu_power_limit_w = cached_cpu_power_limit_w();

    let (mem_used, mem_total) = sample_mem();
    snap.mem_used_gib = mem_used;
    snap.mem_total_gib = mem_total;
    snap.memory_temp_c = sample_memory_temp_c(&hwmons);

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

    snap.extra_temps = sample_extra_temps(&hwmons);
    snap.storage = sample_storage(&hwmons);

    if crate::firmware::wmi_bridge::available() {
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
    // vendor metrics only when a real workload already holds NVIDIA or it owns
    // an active display, and the firmware policy is not iGPU-only. Driver
    // bookkeeping and an existing nvidia-smi observer are not workload
    // evidence. Runtime/D-state and binding stay observable through non-waking
    // sysfs in every snapshot.
    let has_nvidia_workload = scope.includes_dgpu_consumers()
        && legionix_hal::gpu::consumers::dgpu_consumers_checked()
            .inspect_err(|error| log::warn!("NVIDIA consumer scan unavailable: {error}"))
            .map(|scan| {
                scan.scan_complete
                    && scan.consumers.iter().any(|consumer| {
                        !crate::gpu::model::is_protected_process_name(&consumer.process.comm)
                            && !is_nvidia_metrics_observer(&consumer.process.comm)
                    })
            })
            .unwrap_or(false);
    let query_nvidia_metrics = should_query_nvidia_metrics(
        legionix_hal::gpu::firmware::active_mode()
            .ok()
            .and_then(crate::gpu::GpuMode::from_raw),
        has_nvidia_workload,
        nvidia_owns_enabled_display(),
    );
    snap.gpus = sample_gpus(query_nvidia_metrics);

    Ok(snap)
}

#[cfg(test)]
mod tray_cache_tests {
    use super::*;
    use std::os::unix::fs::symlink;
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
    fn acpi_temperature_accepts_kernel_disambiguated_hwmon_names() {
        assert!(is_acpi_hwmon_name("acpitz"));
        assert!(is_acpi_hwmon_name("acpitz_0"));
        assert!(is_acpi_hwmon_name("acpitz_platform"));
        assert!(!is_acpi_hwmon_name("acpitz0"));
        assert!(!is_acpi_hwmon_name("acpi"));
    }

    #[test]
    fn memory_temperature_uses_only_exact_dimm_thermal_sources() {
        assert_eq!(
            select_memory_temp_c([
                ("k10temp", Some(91.0)),
                ("acpitz", Some(83.0)),
                ("spd5118", Some(47.4)),
                ("jc42", Some(51.6)),
                ("spd5118_extra", Some(99.0)),
            ]),
            Some(52)
        );
        assert_eq!(
            select_memory_temp_c([("k10temp", Some(91.0)), ("nvme", Some(70.0))]),
            None
        );
    }

    #[test]
    fn memory_temperature_ignores_unreadable_and_non_finite_values() {
        assert_eq!(
            select_memory_temp_c([
                ("spd5118", None),
                ("spd5118", Some(f64::NAN)),
                ("jc42", Some(f64::INFINITY)),
                ("jc42", Some(f64::NEG_INFINITY)),
            ]),
            None
        );
        assert_eq!(
            select_memory_temp_c([("spd5118", Some(f64::NAN)), ("jc42", Some(42.2)),]),
            Some(42)
        );
    }

    #[test]
    fn memory_temperature_is_backward_compatible_and_omits_absence() {
        let legacy: Snapshot = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(legacy.memory_temp_c, None);
        assert!(
            serde_json::to_value(&legacy)
                .unwrap()
                .get("memory_temp_c")
                .is_none()
        );

        let sampled: Snapshot =
            serde_json::from_value(serde_json::json!({ "memory_temp_c": 48 })).unwrap();
        assert_eq!(sampled.memory_temp_c, Some(48));
    }

    #[test]
    fn block_stat_uses_documented_sector_and_io_tick_fields() {
        let counters = parse_block_stat("10 1 20 3 40 5 60 7 0 80 9", 12).unwrap();
        assert_eq!(
            counters,
            StorageCounters {
                diskseq: 12,
                read_sectors: 20,
                write_sectors: 60,
                io_ticks_ms: 80,
            }
        );
        assert!(parse_block_stat("10 1 20", 12).is_none());
        assert!(parse_block_stat("10 1 bad 3 40 5 60 7 0 80", 12).is_none());
    }

    #[test]
    fn storage_rates_require_a_continuous_bounded_sample_pair() {
        let start = Instant::now();
        let previous_counters = StorageCounters {
            diskseq: 7,
            read_sectors: 100,
            write_sectors: 200,
            io_ticks_ms: 1_000,
        };
        let previous = StorageCounterSample {
            at: start,
            counters: previous_counters,
        };
        let current = StorageCounters {
            diskseq: 7,
            read_sectors: 108,
            write_sectors: 204,
            io_ticks_ms: 1_500,
        };

        assert!(storage_rates_since(None, current, start + Duration::from_secs(2)).is_none());
        assert_eq!(
            storage_rates_since(Some(&previous), current, start + Duration::from_secs(2)),
            Some(StorageRates {
                read_bytes_per_sec: 2_048,
                write_bytes_per_sec: 1_024,
                active_time_fraction: 0.25,
            })
        );

        let reattached = StorageCounters {
            diskseq: 8,
            ..current
        };
        assert!(
            storage_rates_since(Some(&previous), reattached, start + Duration::from_secs(2))
                .is_none()
        );
        let reset = StorageCounters {
            read_sectors: 99,
            ..current
        };
        assert!(
            storage_rates_since(Some(&previous), reset, start + Duration::from_secs(2)).is_none()
        );
        assert!(
            storage_rates_since(
                Some(&previous),
                current,
                start + STORAGE_RATE_MAX_INTERVAL + Duration::from_millis(1)
            )
            .is_none()
        );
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
    fn legacy_snapshot_without_storage_defaults_to_empty() {
        let snapshot: Snapshot = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(snapshot.storage.is_empty());
        assert_eq!(snapshot.cpu_power_limit_w, None);
        assert_eq!(snapshot.memory_temp_c, None);
    }

    #[test]
    fn legacy_storage_snapshot_defaults_filesystem_usage_to_unavailable() {
        let storage: StorageSnapshot = serde_json::from_value(serde_json::json!({
            "id": "serial:test",
            "capacity_bytes": 1_000_000
        }))
        .unwrap();
        assert_eq!(storage.filesystem_used_bytes, None);
        assert_eq!(storage.filesystem_total_bytes, None);
    }

    #[test]
    fn storage_owner_follows_partition_and_single_device_mapper_ancestry() {
        let root = std::env::temp_dir().join(format!(
            "legionix-storage-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sys_dev_block = root.join("sys/dev/block");
        let nvme = root.join("sys/devices/pci/nvme0n1");
        let partition = nvme.join("nvme0n1p2");
        let mapper = root.join("sys/devices/virtual/block/dm-0");
        std::fs::create_dir_all(&sys_dev_block).unwrap();
        std::fs::create_dir_all(mapper.join("slaves")).unwrap();
        std::fs::create_dir_all(&partition).unwrap();
        std::fs::write(partition.join("partition"), "2\n").unwrap();
        symlink(&partition, sys_dev_block.join("259:2")).unwrap();
        symlink(&mapper, sys_dev_block.join("253:0")).unwrap();
        symlink(&partition, mapper.join("slaves/nvme0n1p2")).unwrap();

        assert_eq!(
            physical_storage_owner(&sys_dev_block, "259:2"),
            Some("nvme0n1".into())
        );
        assert_eq!(
            physical_storage_owner(&sys_dev_block, "253:0"),
            Some("nvme0n1".into())
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn storage_owner_rejects_multi_device_mapper_stacks() {
        let root = std::env::temp_dir().join(format!(
            "legionix-storage-multi-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sys_dev_block = root.join("sys/dev/block");
        let mapper = root.join("sys/devices/virtual/block/dm-0");
        let nvme = root.join("sys/devices/pci/nvme0n1");
        let scsi = root.join("sys/devices/pci/sda");
        std::fs::create_dir_all(&sys_dev_block).unwrap();
        std::fs::create_dir_all(mapper.join("slaves")).unwrap();
        std::fs::create_dir_all(&nvme).unwrap();
        std::fs::create_dir_all(&scsi).unwrap();
        symlink(&mapper, sys_dev_block.join("253:0")).unwrap();
        symlink(&nvme, mapper.join("slaves/nvme0n1")).unwrap();
        symlink(&scsi, mapper.join("slaves/sda")).unwrap();

        assert_eq!(physical_storage_owner(&sys_dev_block, "253:0"), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mountinfo_paths_decode_kernel_octal_escapes() {
        assert_eq!(
            decode_mountinfo_path("/media/My\\040Drive\\134backup"),
            PathBuf::from("/media/My Drive\\backup")
        );
    }

    #[test]
    fn cpu_limit_selector_uses_only_exact_custom_pl1_current() {
        let custom = [
            CpuPowerLimitCandidate {
                profile: "custom",
                name: "ppt_pl1_spl",
                current_w: 45.0,
            },
            CpuPowerLimitCandidate {
                profile: "custom",
                name: "ppt_pl2_sppt",
                current_w: 80.0,
            },
        ];
        let standard = [CpuPowerLimitCandidate {
            profile: "custom",
            name: "ppt_pl1_spl",
            current_w: 99.0,
        }];
        assert_eq!(
            select_cpu_power_limit_w("custom", &custom, &standard),
            Some(45.0)
        );
    }

    #[test]
    fn cpu_limit_selector_uses_unique_exact_active_standard_profile() {
        let standard = [
            CpuPowerLimitCandidate {
                profile: "balanced",
                name: "ppt_pl1_spl",
                current_w: 54.0,
            },
            CpuPowerLimitCandidate {
                profile: "performance",
                name: "ppt_pl1_spl",
                current_w: 72.0,
            },
            CpuPowerLimitCandidate {
                profile: "performance",
                name: "ppt_pl3_fppt",
                current_w: 120.0,
            },
        ];
        assert_eq!(
            select_cpu_power_limit_w("performance", &[], &standard),
            Some(72.0)
        );
    }

    #[test]
    fn cpu_limit_selector_rejects_missing_ambiguous_and_invalid_values() {
        let candidate = |current_w| CpuPowerLimitCandidate {
            profile: "balanced",
            name: "ppt_pl1_spl",
            current_w,
        };
        assert_eq!(select_cpu_power_limit_w("balanced", &[], &[]), None);
        assert_eq!(
            select_cpu_power_limit_w("balanced", &[], &[candidate(45.0), candidate(46.0)]),
            None
        );
        for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                select_cpu_power_limit_w("balanced", &[], &[candidate(invalid)]),
                None
            );
        }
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
        use crate::gpu::GpuMode;
        // Named through the domain's mode table, not a raw firmware number.
        assert!(!should_query_nvidia_metrics(
            Some(GpuMode::IGpuOnly),
            true,
            true
        ));
        assert!(!should_query_nvidia_metrics(
            Some(GpuMode::IGpuOnly),
            true,
            false
        ));
    }

    #[test]
    fn nvidia_metrics_require_preexisting_runtime_use() {
        use crate::gpu::GpuMode;
        assert!(!should_query_nvidia_metrics(
            Some(GpuMode::Hybrid),
            false,
            false
        ));
        assert!(should_query_nvidia_metrics(
            Some(GpuMode::Hybrid),
            true,
            false
        ));
        assert!(should_query_nvidia_metrics(
            Some(GpuMode::Hybrid),
            false,
            true
        ));
        // An unreadable mode is not evidence for waking the card.
        assert!(!should_query_nvidia_metrics(None, true, true));
    }

    #[test]
    fn an_output_left_programmed_after_an_unplug_is_not_an_active_display() {
        use legionix_hal::gpu::drm::ConnectorState;
        // Measured on 82Y5: after unplugging HDMI the connector reports
        // disconnected while its modeset stays active, and the discrete GPU
        // stops suspending. If this counted as an active display, telemetry
        // would query the card every sample and hold it in D0 itself.
        assert!(!connector_drives_display(
            ConnectorState::Disconnected,
            Some(true)
        ));
        // A live display is the only thing that qualifies.
        assert!(connector_drives_display(
            ConnectorState::Connected,
            Some(true)
        ));
        // Connected but dark, and unreadable, are both "no".
        assert!(!connector_drives_display(
            ConnectorState::Connected,
            Some(false)
        ));
        assert!(!connector_drives_display(ConnectorState::Connected, None));
        assert!(!connector_drives_display(
            ConnectorState::Unknown,
            Some(true)
        ));
    }

    #[test]
    fn nvidia_smi_is_not_evidence_for_an_additional_vendor_query() {
        assert!(is_nvidia_metrics_observer("nvidia-smi"));
        assert!(!is_nvidia_metrics_observer("blender"));
    }
}
