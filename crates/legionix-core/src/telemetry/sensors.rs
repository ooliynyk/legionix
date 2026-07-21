//! Read-only telemetry: temperatures, fan speeds, AC/battery state.
//!
//! Fan speeds: the `yogafan` hwmon driver misreads this model — it treats the
//! EC fan *level* as raw RPM and floors anything below ~50, so low-to-mid fan
//! speeds show as 0. When we can reach the EC directly (root + acpi_call) we
//! read the real levels; otherwise we fall back to yogafan.

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::error::{Result, read_i64, read_trimmed};

const HWMON_DIR: &str = "/sys/class/hwmon";
const POWER_SUPPLY_DIR: &str = "/sys/class/power_supply";
const FAN_LEVEL_TO_RPM: i64 = 100;
const ACPI_CALL: &str = "/proc/acpi/call";

/// First `/sys/class/power_supply/*` entry whose `type` file matches.
/// Kernel exposes canonical names: `Battery`, `Mains`, `USB`, `UPS`, etc.
fn find_power_supply(kind: &str) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(POWER_SUPPLY_DIR)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    entries
        .into_iter()
        .find(|p| read_trimmed(&p.join("type")).ok().as_deref() == Some(kind))
}

#[derive(Clone, Copy, Default)]
struct CpuStat {
    user: u64,
    nice: u64,
    system: u64,
    idle: u64,
    iowait: u64,
    irq: u64,
    softirq: u64,
    steal: u64,
}

static CPU_LAST: LazyLock<Mutex<Option<CpuStat>>> = LazyLock::new(|| Mutex::new(None));
/// (last sample instant, last energy microjoules, last computed power W).
/// The power field is a small cache so back-to-back callers within 100ms —
/// e.g. the GUI Timer firing while a manual busctl query is in flight — see
/// the last computed value instead of a spurious None.
static CPU_ENERGY_LAST: LazyLock<Mutex<Option<(Instant, u64, f32)>>> =
    LazyLock::new(|| Mutex::new(None));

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

fn read_cpu_freq_mhz() -> Option<i64> {
    let path = Path::new("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq");
    let raw = read_i64(path).ok()?;
    Some(raw / 1000)
}

fn read_cpu_stat() -> Option<CpuStat> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    let line = s.lines().next()?;
    let mut parts = line.split_whitespace();
    parts.next()?; // "cpu"
    let user: u64 = parts.next()?.parse().ok()?;
    let nice: u64 = parts.next()?.parse().ok()?;
    let system: u64 = parts.next()?.parse().ok()?;
    let idle: u64 = parts.next()?.parse().ok()?;
    let iowait: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let irq: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let softirq: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let steal: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    Some(CpuStat {
        user,
        nice,
        system,
        idle,
        iowait,
        irq,
        softirq,
        steal,
    })
}

fn sample_cpu_util_pct() -> Option<f32> {
    let cur = read_cpu_stat()?;
    let mut last = CPU_LAST.lock().ok()?;
    let prev = last.replace(cur)?;
    let idle_now = cur.idle + cur.iowait;
    let idle_prev = prev.idle + prev.iowait;
    let total_now = idle_now + cur.user + cur.nice + cur.system + cur.irq + cur.softirq + cur.steal;
    let total_prev =
        idle_prev + prev.user + prev.nice + prev.system + prev.irq + prev.softirq + prev.steal;
    let total_delta = total_now.saturating_sub(total_prev) as f32;
    let idle_delta = idle_now.saturating_sub(idle_prev) as f32;
    if total_delta == 0.0 {
        return None;
    }
    Some(((total_delta - idle_delta) / total_delta * 100.0).clamp(0.0, 100.0))
}

fn read_rapl_energy_uj() -> Option<u64> {
    // Try Intel RAPL first, then AMD.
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

fn find_amdgpu_card() -> Option<PathBuf> {
    for entry in std::fs::read_dir("/sys/class/drm").ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !(name.starts_with("card") && !name.contains('-')) {
            continue;
        }
        let dev = entry.path().join("device");
        let driver = std::fs::read_link(dev.join("driver"))
            .ok()?
            .file_name()?
            .to_string_lossy()
            .to_string();
        if driver == "amdgpu" {
            return Some(dev);
        }
    }
    None
}

fn find_amdgpu_hwmon(dev: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dev.join("hwmon"))
        .ok()?
        .flatten()
        .next()
        .map(|e| e.path())
}

fn sample_gpu() -> (Option<i64>, Option<f32>, Option<f32>) {
    let Some(dev) = find_amdgpu_card() else {
        return (None, None, None);
    };
    let hwmon = find_amdgpu_hwmon(&dev);
    let freq_mhz = hwmon
        .as_ref()
        .and_then(|h| read_i64(&h.join("freq1_input")).ok())
        .map(|hz| hz / 1_000_000);
    let power_w = hwmon
        .as_ref()
        .and_then(|h| read_i64(&h.join("power1_average")).ok())
        .map(|uw| uw as f32 / 1_000_000.0);
    let util_pct = read_i64(&dev.join("gpu_busy_percent"))
        .ok()
        .map(|v| v as f32);
    (freq_mhz, power_w, util_pct)
}

fn sample_mem() -> (Option<f32>, Option<f32>) {
    let info = match std::fs::read_to_string("/proc/meminfo") {
        Ok(s) => s,
        Err(_) => return (None, None),
    };
    let mut total_kb: Option<u64> = None;
    let mut avail_kb: Option<u64> = None;
    for line in info.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest.split_whitespace().next().and_then(|v| v.parse().ok());
        }
    }
    let total_gib = total_kb.map(|kb| kb as f32 / 1024.0 / 1024.0);
    let used_gib = match (total_kb, avail_kb) {
        (Some(t), Some(a)) => Some(t.saturating_sub(a) as f32 / 1024.0 / 1024.0),
        _ => None,
    };
    (used_gib, total_gib)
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
    // prefer the EC (accurate across the whole range); fall back to yogafan.
    // Populate the generic `fans` vector as well so the UI can iterate over
    // whatever the chassis exposes without hardcoding two entries.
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

    // power_supply names vary by model: BAT0/AC0 on most Legions, BAT1/ACAD on
    // some (e.g. Legion 82Y9). Discover by `type=Battery` / `type=Mains` rather
    // than hardcoding names.
    if let Some(dir) = find_power_supply("Mains") {
        snap.ac_online = read_i64(&dir.join("online")).ok().map(|v| v == 1);
    }
    let bat_dir = find_power_supply("Battery");
    let bat = bat_dir.as_deref();
    snap.battery_percent = bat.and_then(|d| read_i64(&d.join("capacity")).ok());
    snap.battery_conservation = crate::battery::conservation().ok();
    let bat = bat.unwrap_or(std::path::Path::new(""));
    snap.battery_status = read_trimmed(&bat.join("status")).ok();
    snap.battery_cycle_count = read_i64(&bat.join("cycle_count")).ok();
    snap.battery_temp_c = read_i64(&bat.join("temp")).ok().map(|t| t / 10);
    snap.battery_manufacturer = read_trimmed(&bat.join("manufacturer")).ok();
    snap.battery_model = read_trimmed(&bat.join("model_name")).ok();
    snap.battery_technology = read_trimmed(&bat.join("technology")).ok();
    snap.battery_voltage_v = read_i64(&bat.join("voltage_now"))
        .ok()
        .map(|uv| uv as f32 / 1_000_000.0);
    // energy_* in µWh, power_now in µW.
    let uwh = |p: &Path| read_i64(p).ok().map(|v| v as f32 / 1_000_000.0);
    snap.battery_energy_now_wh = uwh(&bat.join("energy_now"));
    snap.battery_energy_full_wh = uwh(&bat.join("energy_full"));
    snap.battery_energy_full_design_wh = uwh(&bat.join("energy_full_design"));
    // Signed power: positive charging, negative discharging. Sysfs only
    // reports magnitude, so flip sign from status.
    if let Ok(magnitude) = read_i64(&bat.join("power_now")) {
        let watts = magnitude as f32 / 1_000_000.0;
        let signed = match snap.battery_status.as_deref() {
            Some("Discharging") => -watts,
            _ => watts,
        };
        snap.battery_power_w = Some(signed);
    }

    snap.cpu_freq_mhz = read_cpu_freq_mhz();
    snap.cpu_util_pct = sample_cpu_util_pct();
    snap.cpu_power_w = sample_cpu_power_w();

    let (g_freq, g_power, g_util) = sample_gpu();
    snap.gpu_freq_mhz = g_freq;
    snap.gpu_power_w = g_power;
    snap.gpu_util_pct = g_util;

    let (mem_used, mem_total) = sample_mem();
    snap.mem_used_gib = mem_used;
    snap.mem_total_gib = mem_total;

    snap.rapid_charge = crate::firmware::ideapad::rapid_charge();
    snap.fn_lock = crate::firmware::ideapad::fn_lock();
    snap.camera_power = crate::firmware::ideapad::camera_power();

    Ok(snap)
}
