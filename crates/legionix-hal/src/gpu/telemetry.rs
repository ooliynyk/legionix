//! Vendor-neutral GPU telemetry facade.
//!
//! Wraps `amdgpu-sysfs` (and — planned — `nvml-wrapper` for NVIDIA) behind a
//! single trait so consumers see every GPU in the machine as one uniform
//! interface: iGPU, dGPU, or both. Multi-GPU by construction — `discover()`
//! returns a `Vec` with one entry per detected card.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use amdgpu_sysfs::gpu_handle::GpuHandle;

/// A cached `None` records that the device's normal telemetry source did not
/// advertise a usable limit. Cache access and invalidation are memory-only:
/// hardware reads happen separately during ordinary GPU discovery.
#[derive(Default)]
struct GpuPowerLimitCache {
    revision: u64,
    entries: HashMap<String, Option<f32>>,
}

static GPU_POWER_LIMIT_CACHE: LazyLock<Mutex<GpuPowerLimitCache>> =
    LazyLock::new(|| Mutex::new(GpuPowerLimitCache::default()));

fn cached_gpu_power_limit(pci_id: &str) -> (u64, Option<Option<f32>>) {
    let cache = GPU_POWER_LIMIT_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (cache.revision, cache.entries.get(pci_id).copied())
}

fn cache_gpu_power_limit_if_current(revision: u64, pci_id: &str, limit_w: Option<f32>) -> bool {
    let mut cache = GPU_POWER_LIMIT_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if cache.revision != revision {
        return false;
    }
    cache.entries.insert(pci_id.to_string(), limit_w);
    true
}

/// Invalidate the presentation-only power-limit cache for one PCI function.
///
/// This is a pure in-memory operation and never reads sysfs or invokes a
/// vendor tool. The next normal telemetry discovery may repopulate the entry.
pub fn invalidate_gpu_power_limit_cache(pci_id: &str) {
    let mut cache = GPU_POWER_LIMIT_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.entries.remove(pci_id);
    cache.revision = cache.revision.wrapping_add(1);
}

/// Clear every presentation-only cached GPU power limit.
///
/// This is intended for mutation boundaries where more than one device's cap
/// may have changed. It never reads hardware or invokes a vendor tool.
pub fn clear_gpu_power_limit_cache() {
    let mut cache = GPU_POWER_LIMIT_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache.entries.clear();
    cache.revision = cache.revision.wrapping_add(1);
}

fn valid_power_limit_w(value: f32) -> Option<f32> {
    value
        .is_finite()
        .then_some(value)
        .filter(|value| *value > 0.0)
}

fn pci_id_for(device_path: &Path) -> String {
    std::fs::canonicalize(device_path)
        .ok()
        .and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| device_path.to_string_lossy().into_owned())
}

fn first_hwmon(device_path: &Path) -> Option<PathBuf> {
    std::fs::read_dir(device_path.join("hwmon"))
        .ok()?
        .flatten()
        .next()
        .map(|entry| entry.path())
}

fn read_hwmon_power_limit_w(device_path: &Path) -> Option<f32> {
    let raw = std::fs::read_to_string(first_hwmon(device_path)?.join("power1_cap")).ok()?;
    let microwatts = raw.trim().parse::<f32>().ok()?;
    valid_power_limit_w(microwatts / 1_000_000.0)
}

fn discover_sysfs_power_limit(pci_id: &str, device_path: &Path) -> Option<f32> {
    let (revision, cached) = cached_gpu_power_limit(pci_id);
    if let Some(cached) = cached {
        return cached;
    }

    // Keep the cache mutex out of sysfs I/O. A simultaneous first discovery
    // may perform the same harmless read twice, but cannot serialize on I/O.
    let discovered = read_hwmon_power_limit_w(device_path);
    if cache_gpu_power_limit_if_current(revision, pci_id, discovered) {
        discovered
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuKind {
    Integrated,
    Discrete,
    Unknown,
}

/// Per-GPU metrics for the dashboard.
///
/// Presentation only. `GpuKind` here is a VRAM-based UI classification and is
/// never authority for a hardware mutation — the domain derives roles from PCI
/// topology instead.
pub trait GpuTelemetry {
    fn vendor(&self) -> &'static str;
    /// Human-readable model such as "AMD Radeon 780M". `None` if the driver
    /// doesn't expose a product name.
    fn model(&self) -> Option<String>;
    fn kind(&self) -> GpuKind;
    /// Stable per-boot identifier (PCI bus path). Used to key metrics across
    /// snapshots so the UI can label rows consistently.
    fn id(&self) -> String;
    /// PCIe D-state string as reported by the kernel — "D0" (fully powered,
    /// running), "D3cold" (suspended by PRIME / runpm), etc. `None` when
    /// the driver doesn't expose it.
    fn power_state(&self) -> Option<String>;
    /// Runtime-PM state from `power/runtime_status`. Unlike vendor telemetry,
    /// reading this file does not wake a suspended PCI device.
    fn runtime_status(&self) -> Option<String>;
    /// Firmware's boot display owner bit. This is topology evidence, not a
    /// policy decision.
    fn boot_vga(&self) -> Option<bool>;
    fn freq_mhz(&self) -> Option<i64>;
    fn power_w(&self) -> Option<f32>;
    /// Current configured board power limit in watts, captured during normal
    /// discovery. Calling this accessor never queries hardware or a vendor
    /// process.
    fn power_limit_w(&self) -> Option<f32>;
    fn util_pct(&self) -> Option<f32>;
    fn temp_c(&self) -> Option<i64>;
    fn vram_used_mb(&self) -> Option<u64>;
    fn vram_total_mb(&self) -> Option<u64>;
}

fn read_power_state(device_path: &Path) -> Option<String> {
    std::fs::read_to_string(device_path.join("power_state"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_runtime_status(device_path: &Path) -> Option<String> {
    std::fs::read_to_string(device_path.join("power/runtime_status"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_boot_vga(device_path: &Path) -> Option<bool> {
    match std::fs::read_to_string(device_path.join("boot_vga"))
        .ok()?
        .trim()
    {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// AMD GPU backed by the `amdgpu-sysfs` crate. Covers Ryzen iGPUs and the
/// Radeon dGPUs shipped in some Legion configurations.
pub struct AmdGpu {
    handle: GpuHandle,
    device_path: PathBuf,
    power_limit_w: Option<f32>,
}

impl AmdGpu {
    fn new(device_path: PathBuf) -> Option<Self> {
        let pci_id = pci_id_for(&device_path);
        match GpuHandle::new_from_path(device_path.clone()) {
            Ok(handle) => {
                let power_limit_w = discover_sysfs_power_limit(&pci_id, &device_path);
                Some(Self {
                    handle,
                    device_path,
                    power_limit_w,
                })
            }
            Err(e) => {
                log::debug!("amdgpu-sysfs: init {device_path:?} failed: {e}");
                None
            }
        }
    }

    /// First hwmon subdir under `device/hwmon/`.
    fn hwmon(&self) -> Option<PathBuf> {
        first_hwmon(&self.device_path)
    }

    fn hwmon_i64(&self, file: &str) -> Option<i64> {
        let path = self.hwmon()?.join(file);
        let s = std::fs::read_to_string(&path).ok()?;
        s.trim().parse().ok()
    }

    fn gpu_metrics_format_revision(&self) -> Option<u8> {
        // Header per kgd_pp_interface.h: u16 structure_size,
        // u8 format_revision, u8 content_revision.
        let bytes = std::fs::read(self.device_path.join("gpu_metrics")).ok()?;
        bytes.get(2).copied()
    }
}

impl GpuTelemetry for AmdGpu {
    fn vendor(&self) -> &'static str {
        "AMD"
    }

    fn model(&self) -> Option<String> {
        // `product_name` is only present on some cards; fall back to reading
        // pp_dpm_pcie for a "Vega/Navi X" style fingerprint later if needed.
        let s = std::fs::read_to_string(self.device_path.join("product_name")).ok()?;
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    fn kind(&self) -> GpuKind {
        // Documented amdgpu ABI (kgd_pp_interface.h): the gpu_metrics header
        // format_revision is 1 on discrete ASICs and 2/3 on APUs. UMA carve
        // size is a BIOS knob, so VRAM size alone cannot prove either kind.
        match self.gpu_metrics_format_revision() {
            Some(1) => return GpuKind::Discrete,
            Some(2 | 3) => return GpuKind::Integrated,
            _ => {}
        }
        // ponytail: VRAM fallback for cards without gpu_metrics; misreads
        // UMA carves > 2 GiB — extend the revision table if such a chassis
        // shows up instead of tuning this threshold.
        match self.vram_total_mb() {
            Some(mb) if mb <= 2048 => GpuKind::Integrated,
            Some(_) => GpuKind::Discrete,
            None => GpuKind::Unknown,
        }
    }

    fn id(&self) -> String {
        pci_id_for(&self.device_path)
    }

    fn freq_mhz(&self) -> Option<i64> {
        // amdgpu-sysfs's hw_mon exposes freq1_input via hwmon (Hz).
        self.hwmon_i64("freq1_input").map(|hz| hz / 1_000_000)
    }

    fn power_w(&self) -> Option<f32> {
        // power1_average is in microwatts.
        self.hwmon_i64("power1_average")
            .map(|uw| uw as f32 / 1_000_000.0)
    }

    fn power_limit_w(&self) -> Option<f32> {
        self.power_limit_w
    }

    fn util_pct(&self) -> Option<f32> {
        match self.handle.get_busy_percent() {
            Ok(v) => Some(v as f32),
            Err(e) => {
                log::debug!("amdgpu-sysfs: busy_percent {:?}: {e}", self.device_path);
                None
            }
        }
    }

    fn temp_c(&self) -> Option<i64> {
        // temp1_input is in millidegrees C.
        self.hwmon_i64("temp1_input").map(|v| v / 1000)
    }

    fn vram_used_mb(&self) -> Option<u64> {
        self.handle.get_used_vram().ok().map(|b| b / 1024 / 1024)
    }

    fn vram_total_mb(&self) -> Option<u64> {
        self.handle.get_total_vram().ok().map(|b| b / 1024 / 1024)
    }

    fn power_state(&self) -> Option<String> {
        read_power_state(&self.device_path)
    }
    fn runtime_status(&self) -> Option<String> {
        read_runtime_status(&self.device_path)
    }
    fn boot_vga(&self) -> Option<bool> {
        read_boot_vga(&self.device_path)
    }
}

/// NVIDIA GPU with non-waking identity/runtime fields from sysfs and optional
/// vendor metrics from `nvidia-smi`. The vendor query is opt-in because it can
/// wake an Optimus dGPU or extend its active residency.
pub struct NvidiaGpu {
    pci_id: String,
    device_path: PathBuf,
    model: Option<String>,
    power_state: Option<String>,
    runtime_status: Option<String>,
    temp_c: Option<i64>,
    util_pct: Option<f32>,
    power_w: Option<f32>,
    power_limit_w: Option<f32>,
    freq_mhz: Option<i64>,
    vram_used_mb: Option<u64>,
    vram_total_mb: Option<u64>,
}

impl NvidiaGpu {
    fn new(device_path: PathBuf, query_metrics: bool) -> Option<Self> {
        let pci_id = std::fs::canonicalize(&device_path)
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))?;
        let power_state = read_power_state(&device_path);
        let runtime_status = read_runtime_status(&device_path);
        let (cache_revision, cached_power_limit) = cached_gpu_power_limit(&pci_id);
        let mut gpu = Self {
            pci_id: pci_id.clone(),
            device_path: device_path.clone(),
            model: None,
            power_state: power_state.clone(),
            runtime_status,
            temp_c: None,
            util_pct: None,
            power_w: None,
            power_limit_w: cached_power_limit.flatten(),
            freq_mhz: None,
            vram_used_mb: None,
            vram_total_mb: None,
        };
        // If the dGPU is asleep (power_state != D0), skip nvidia-smi — it
        // would wake the card to answer, defeating Auto/iGPU-only power
        // savings. Report the card's presence but leave metrics as None.
        if !query_metrics || power_state.as_deref() != Some("D0") {
            log::debug!(
                "nvidia gpu {pci_id} power_state={power_state:?}, query_metrics={query_metrics}; skipping nvidia-smi"
            );
            return Some(gpu);
        }
        let query_power_limit = cached_power_limit.is_none();
        let query = nvidia_smi_query(query_power_limit);
        let out = match std::process::Command::new("nvidia-smi")
            .args(["-i", &pci_id, &query, "--format=csv,noheader,nounits"])
            .output()
        {
            Ok(o) if o.status.success() => o.stdout,
            Ok(o) => {
                log::debug!(
                    "nvidia-smi non-zero on {pci_id}: {}",
                    String::from_utf8_lossy(&o.stderr)
                );
                return Some(gpu);
            }
            Err(e) => {
                log::debug!("nvidia-smi spawn failed: {e}");
                return Some(gpu);
            }
        };
        let line = String::from_utf8_lossy(&out).trim().to_string();
        let cols: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if query_power_limit {
            let power_limit_w = parse_nvidia_power_limit(&cols);
            if cache_gpu_power_limit_if_current(cache_revision, &pci_id, power_limit_w) {
                gpu.power_limit_w = power_limit_w;
            }
        }
        if cols.len() < 7 {
            log::debug!("nvidia-smi short output: {line:?}");
            return Some(gpu);
        }
        let parse_f32 = |s: &str| s.parse::<f32>().ok();
        gpu.model = Some(cols[0].to_string());
        gpu.temp_c = cols[1].parse().ok();
        gpu.util_pct = parse_f32(cols[2]);
        gpu.power_w = parse_f32(cols[3]);
        gpu.freq_mhz = cols[4].parse().ok();
        gpu.vram_used_mb = cols[5].parse().ok();
        gpu.vram_total_mb = cols[6].parse().ok();
        Some(gpu)
    }
}

impl GpuTelemetry for NvidiaGpu {
    fn vendor(&self) -> &'static str {
        "NVIDIA"
    }
    fn model(&self) -> Option<String> {
        self.model.clone()
    }
    fn kind(&self) -> GpuKind {
        // Any NVIDIA GPU on a laptop chassis is a discrete Optimus card —
        // there's no NVIDIA iGPU in this class of hardware.
        GpuKind::Discrete
    }
    fn id(&self) -> String {
        self.pci_id.clone()
    }
    fn freq_mhz(&self) -> Option<i64> {
        self.freq_mhz
    }
    fn power_w(&self) -> Option<f32> {
        self.power_w
    }
    fn power_limit_w(&self) -> Option<f32> {
        self.power_limit_w
    }
    fn util_pct(&self) -> Option<f32> {
        self.util_pct
    }
    fn temp_c(&self) -> Option<i64> {
        self.temp_c
    }
    fn vram_used_mb(&self) -> Option<u64> {
        self.vram_used_mb
    }
    fn vram_total_mb(&self) -> Option<u64> {
        self.vram_total_mb
    }
    fn power_state(&self) -> Option<String> {
        self.power_state.clone()
    }
    fn runtime_status(&self) -> Option<String> {
        self.runtime_status.clone()
    }
    fn boot_vga(&self) -> Option<bool> {
        read_boot_vga(&self.device_path)
    }
}

/// Generic DRM GPU — for any driver we don't have a vendor-specific impl
/// for (Intel `i915`/`xe`, VMware `vmwgfx`, virtio-gpu on VMs, etc). Reads
/// whatever the driver exposes through standard hwmon: temp, power, and
/// (best-effort) VRAM. Freq and util are usually driver-specific, so we
/// leave them None rather than guess.
pub struct GenericGpu {
    device_path: PathBuf,
    driver: String,
    vendor_id: Option<u16>,
    power_limit_w: Option<f32>,
}

impl GenericGpu {
    fn new(device_path: PathBuf, driver: String) -> Option<Self> {
        let pci_id = pci_id_for(&device_path);
        let power_limit_w = discover_sysfs_power_limit(&pci_id, &device_path);
        let vendor_id = std::fs::read_to_string(device_path.join("vendor"))
            .ok()
            .and_then(|s| {
                let s = s.trim().trim_start_matches("0x");
                u16::from_str_radix(s, 16).ok()
            });
        Some(Self {
            device_path,
            driver,
            vendor_id,
            power_limit_w,
        })
    }

    fn hwmon(&self) -> Option<PathBuf> {
        first_hwmon(&self.device_path)
    }

    fn hwmon_i64(&self, file: &str) -> Option<i64> {
        let path = self.hwmon()?.join(file);
        let s = std::fs::read_to_string(&path).ok()?;
        s.trim().parse().ok()
    }
}

impl GpuTelemetry for GenericGpu {
    fn vendor(&self) -> &'static str {
        // Map the PCI vendor id → human vendor label. The full IANA list
        // is huge; we recognise the three vendors that ship laptop GPUs.
        match self.vendor_id {
            Some(0x8086) => "Intel",
            Some(0x10de) => "NVIDIA",
            Some(0x1002) => "AMD",
            _ => "GPU",
        }
    }
    fn model(&self) -> Option<String> {
        // Some drivers publish product_name in device/; fall back to the
        // driver name so the card at least has an identifier in the UI.
        std::fs::read_to_string(self.device_path.join("product_name"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| Some(self.driver.clone()))
    }
    fn kind(&self) -> GpuKind {
        // Intel iGPU on 8086 is always integrated; anything else without
        // a VRAM hint we can't tell apart, so mark Unknown.
        match self.vendor_id {
            Some(0x8086) => GpuKind::Integrated,
            _ => GpuKind::Unknown,
        }
    }
    fn id(&self) -> String {
        pci_id_for(&self.device_path)
    }
    fn power_state(&self) -> Option<String> {
        read_power_state(&self.device_path)
    }
    fn runtime_status(&self) -> Option<String> {
        read_runtime_status(&self.device_path)
    }
    fn boot_vga(&self) -> Option<bool> {
        read_boot_vga(&self.device_path)
    }
    fn freq_mhz(&self) -> Option<i64> {
        None
    }
    fn power_w(&self) -> Option<f32> {
        self.hwmon_i64("power1_average")
            .map(|uw| uw as f32 / 1_000_000.0)
    }
    fn power_limit_w(&self) -> Option<f32> {
        self.power_limit_w
    }
    fn util_pct(&self) -> Option<f32> {
        None
    }
    fn temp_c(&self) -> Option<i64> {
        self.hwmon_i64("temp1_input").map(|v| v / 1000)
    }
    fn vram_used_mb(&self) -> Option<u64> {
        None
    }
    fn vram_total_mb(&self) -> Option<u64> {
        None
    }
}

/// Enumerate every GPU present. Vendor-specific implementations sit behind
/// the `GpuTelemetry` trait so callers don't branch on hardware — the
/// consumer just iterates the returned `Vec`.
///
/// After the DRM walk we also sweep `/sys/bus/pci/devices/` for Nvidia
/// cards not bound to a driver — happens when firmware puts dGPU into
/// iGPU-only mode or when the user unloaded modules. The card is still
/// physically on the PCI bus; a stub `SuspendedNvidiaGpu` surfaces it
/// as a "Suspended" entry so the widget doesn't blink out of existence.
pub fn discover() -> Vec<Box<dyn GpuTelemetry>> {
    discover_with_nvidia_metrics(false)
}

/// Enumerate GPUs and optionally collect NVIDIA vendor metrics.
///
/// `nvidia-smi` is not a passive sensor: on Optimus laptops it can wake the
/// dGPU and extend its active residency. Callers must opt in only when a real
/// workload already holds the device and firmware is not requesting
/// iGPU-only operation.
pub fn discover_with_nvidia_metrics(query_nvidia_metrics: bool) -> Vec<Box<dyn GpuTelemetry>> {
    let mut out: Vec<Box<dyn GpuTelemetry>> = Vec::new();
    let mut seen_pci = std::collections::HashSet::new();
    let entries = match std::fs::read_dir("/sys/class/drm") {
        Ok(e) => e,
        Err(e) => {
            log::warn!("gpu-bridge: read /sys/class/drm failed: {e}");
            return out;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let dev = entry.path().join("device");
        if let Ok(canon) = std::fs::canonicalize(&dev)
            && let Some(pci) = canon.file_name().and_then(|s| s.to_str())
        {
            seen_pci.insert(pci.to_string());
        }
        let driver = driver_of(&dev);
        match driver.as_deref() {
            Some("amdgpu") => {
                if let Some(gpu) = AmdGpu::new(dev) {
                    out.push(Box::new(gpu));
                }
            }
            Some("nvidia") => {
                if let Some(gpu) = NvidiaGpu::new(dev, query_nvidia_metrics) {
                    out.push(Box::new(gpu));
                }
            }
            // Any other driver (i915, xe, vmwgfx, virtio-gpu, …) falls
            // through to the generic hwmon reader. We publish temp/power
            // when the driver exposes them; freq/util/vram stay `None`
            // because they're vendor-specific.
            Some(other) => {
                if let Some(gpu) = GenericGpu::new(dev, other.to_string()) {
                    out.push(Box::new(gpu));
                }
            }
            None => log::debug!("gpu-bridge: skipping {name}: no driver bound"),
        }
    }

    // PCI-only fallback for Nvidia — device is still on the PCIe bus
    // but no DRM card was bound (firmware iGPU-only mode, modules
    // unloaded, or a manual PCI unbind). We add a stub so the widget
    // keeps showing the card with its power_state instead of blinking
    // out entirely.
    if let Ok(pci_entries) = std::fs::read_dir("/sys/bus/pci/devices") {
        for entry in pci_entries.flatten() {
            let pci_id = entry.file_name().to_string_lossy().into_owned();
            if seen_pci.contains(&pci_id) {
                continue;
            }
            let device_path = entry.path();
            let vendor = std::fs::read_to_string(device_path.join("vendor"))
                .ok()
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if vendor != "0x10de" {
                continue;
            }
            // 0x030000 = VGA controller, 0x030200 = 3D controller.
            // Filters out the Nvidia HDA audio function that shares
            // the PCIe endpoint.
            let class = std::fs::read_to_string(device_path.join("class"))
                .ok()
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if !class.starts_with("0x0300") && !class.starts_with("0x0302") {
                continue;
            }
            out.push(Box::new(SuspendedNvidiaGpu {
                pci_id,
                device_path,
            }));
        }
    }
    out
}

/// Stub `GpuTelemetry` for an NVIDIA PCI device that is not bound to a driver.
/// The device may still be D0; runtime/D-state reports the actual power state.
pub struct SuspendedNvidiaGpu {
    pci_id: String,
    device_path: PathBuf,
}

impl GpuTelemetry for SuspendedNvidiaGpu {
    fn vendor(&self) -> &'static str {
        "NVIDIA"
    }
    fn model(&self) -> Option<String> {
        let info = format!("/proc/driver/nvidia/gpus/{}/information", self.pci_id);
        if let Ok(raw) = std::fs::read_to_string(info) {
            for line in raw.lines() {
                if let Some(rest) = line.strip_prefix("Model:") {
                    return Some(rest.trim().to_string());
                }
            }
        }
        None
    }
    fn kind(&self) -> GpuKind {
        GpuKind::Discrete
    }
    fn id(&self) -> String {
        self.pci_id.clone()
    }
    fn power_state(&self) -> Option<String> {
        read_power_state(&self.device_path)
    }
    fn runtime_status(&self) -> Option<String> {
        read_runtime_status(&self.device_path)
    }
    fn boot_vga(&self) -> Option<bool> {
        read_boot_vga(&self.device_path)
    }
    fn freq_mhz(&self) -> Option<i64> {
        None
    }
    fn power_w(&self) -> Option<f32> {
        None
    }
    fn power_limit_w(&self) -> Option<f32> {
        // A PCI-only NVIDIA function must never surface stale cached vendor
        // telemetry, even if it was bound and active earlier in this boot.
        None
    }
    fn util_pct(&self) -> Option<f32> {
        None
    }
    fn temp_c(&self) -> Option<i64> {
        None
    }
    fn vram_used_mb(&self) -> Option<u64> {
        None
    }
    fn vram_total_mb(&self) -> Option<u64> {
        None
    }
}

fn driver_of(dev: &Path) -> Option<String> {
    std::fs::read_link(dev.join("driver"))
        .ok()?
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
}

fn nvidia_smi_query(include_power_limit: bool) -> String {
    let mut fields = String::from(
        "name,temperature.gpu,utilization.gpu,power.draw,clocks.gr,memory.used,memory.total",
    );
    if include_power_limit {
        fields.push_str(",power.limit");
    }
    format!("--query-gpu={fields}")
}

fn parse_nvidia_power_limit(columns: &[&str]) -> Option<f32> {
    columns
        .get(7)
        .and_then(|value| value.parse::<f32>().ok())
        .and_then(valid_power_limit_w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);
    static CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let sequence = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "legionix-hal-gpu-telemetry-{}-{sequence}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).expect("create telemetry test directory");
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn cache_for_test(pci_id: &str, value: Option<f32>) {
        let (revision, _) = cached_gpu_power_limit(pci_id);
        assert!(cache_gpu_power_limit_if_current(revision, pci_id, value));
    }

    fn cached_for_test(pci_id: &str) -> Option<Option<f32>> {
        cached_gpu_power_limit(pci_id).1
    }

    #[test]
    fn cache_distinguishes_known_absence_and_supports_both_invalidations() {
        let _guard = CACHE_TEST_LOCK.lock().expect("lock cache test");
        clear_gpu_power_limit_cache();
        cache_for_test("0000:01:00.0", Some(115.0));
        cache_for_test("0000:02:00.0", None);

        assert_eq!(cached_for_test("0000:01:00.0"), Some(Some(115.0)));
        assert_eq!(cached_for_test("0000:02:00.0"), Some(None));

        invalidate_gpu_power_limit_cache("0000:01:00.0");
        assert_eq!(cached_for_test("0000:01:00.0"), None);
        assert_eq!(cached_for_test("0000:02:00.0"), Some(None));

        clear_gpu_power_limit_cache();
        assert_eq!(cached_for_test("0000:02:00.0"), None);
    }

    #[test]
    fn sysfs_limit_is_cached_until_explicit_invalidation() {
        let _guard = CACHE_TEST_LOCK.lock().expect("lock cache test");
        clear_gpu_power_limit_cache();
        let root = TestDir::new();
        let hwmon = root.0.join("hwmon/hwmon0");
        std::fs::create_dir_all(&hwmon).expect("create fake hwmon");
        let cap = hwmon.join("power1_cap");
        std::fs::write(&cap, "80000000\n").expect("write initial cap");

        let pci_id = "test:sysfs-limit";
        assert_eq!(discover_sysfs_power_limit(pci_id, &root.0), Some(80.0));
        std::fs::write(&cap, "95000000\n").expect("replace cap");
        assert_eq!(discover_sysfs_power_limit(pci_id, &root.0), Some(80.0));

        invalidate_gpu_power_limit_cache(pci_id);
        assert_eq!(discover_sysfs_power_limit(pci_id, &root.0), Some(95.0));

        for invalid in ["NaN\n", "inf\n", "0\n", "-1000000\n"] {
            std::fs::write(&cap, invalid).expect("replace cap with invalid value");
            invalidate_gpu_power_limit_cache(pci_id);
            assert_eq!(discover_sysfs_power_limit(pci_id, &root.0), None);
        }
        clear_gpu_power_limit_cache();
    }

    #[test]
    fn power_limit_parsers_reject_unusable_values() {
        for raw in ["N/A", "NaN", "inf", "0", "-1"] {
            let columns = ["gpu", "40", "0", "20", "1000", "10", "100", raw];
            assert_eq!(parse_nvidia_power_limit(&columns), None, "raw={raw}");
        }
        let short = ["gpu", "40", "0", "20", "1000", "10", "100"];
        assert_eq!(parse_nvidia_power_limit(&short), None);

        let valid = ["gpu", "40", "0", "20", "1000", "10", "100", "115.5"];
        assert_eq!(parse_nvidia_power_limit(&valid), Some(115.5));
        assert_eq!(valid_power_limit_w(f32::NEG_INFINITY), None);
    }

    #[test]
    fn nvidia_cache_miss_only_extends_the_existing_metrics_query() {
        assert_eq!(
            nvidia_smi_query(false),
            "--query-gpu=name,temperature.gpu,utilization.gpu,power.draw,clocks.gr,memory.used,memory.total"
        );
        assert_eq!(
            nvidia_smi_query(true),
            "--query-gpu=name,temperature.gpu,utilization.gpu,power.draw,clocks.gr,memory.used,memory.total,power.limit"
        );
    }

    #[test]
    fn pci_only_nvidia_never_returns_a_stale_cached_limit() {
        let _guard = CACHE_TEST_LOCK.lock().expect("lock cache test");
        clear_gpu_power_limit_cache();
        cache_for_test("0000:01:00.0", Some(115.0));
        let gpu = SuspendedNvidiaGpu {
            pci_id: "0000:01:00.0".to_string(),
            device_path: PathBuf::from("/nonexistent/test-pci-device"),
        };

        assert_eq!(gpu.power_limit_w(), None);
        clear_gpu_power_limit_cache();
    }

    #[test]
    fn invalidation_discards_an_in_flight_old_result() {
        let _guard = CACHE_TEST_LOCK.lock().expect("lock cache test");
        clear_gpu_power_limit_cache();
        let (old_revision, _) = cached_gpu_power_limit("0000:01:00.0");

        clear_gpu_power_limit_cache();

        assert!(!cache_gpu_power_limit_if_current(
            old_revision,
            "0000:01:00.0",
            Some(115.0)
        ));
        assert_eq!(cached_for_test("0000:01:00.0"), None);
    }
}
