//! Vendor-neutral GPU telemetry facade.
//!
//! Wraps `amdgpu-sysfs` (and — planned — `nvml-wrapper` for NVIDIA) behind a
//! single trait so consumers see every GPU in the machine as one uniform
//! interface: iGPU, dGPU, or both. Multi-GPU by construction — `discover()`
//! returns a `Vec` with one entry per detected card.

use std::path::{Path, PathBuf};

use amdgpu_sysfs::gpu_handle::GpuHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuKind {
    Integrated,
    Discrete,
    Unknown,
}

pub trait GpuTelemetry {
    fn vendor(&self) -> &'static str;
    /// Human-readable model such as "AMD Radeon 780M". `None` if the driver
    /// doesn't expose a product name.
    fn model(&self) -> Option<String>;
    fn kind(&self) -> GpuKind;
    /// Stable per-boot identifier (PCI bus path). Used to key metrics across
    /// snapshots so the UI can label rows consistently.
    fn id(&self) -> String;

    fn freq_mhz(&self) -> Option<i64>;
    fn power_w(&self) -> Option<f32>;
    fn util_pct(&self) -> Option<f32>;
    fn temp_c(&self) -> Option<i64>;
    fn vram_used_mb(&self) -> Option<u64>;
    fn vram_total_mb(&self) -> Option<u64>;
}

/// AMD GPU backed by the `amdgpu-sysfs` crate. Covers Ryzen iGPUs and the
/// Radeon dGPUs shipped in some Legion configurations.
pub struct AmdGpu {
    handle: GpuHandle,
    device_path: PathBuf,
}

impl AmdGpu {
    fn new(device_path: PathBuf) -> Option<Self> {
        match GpuHandle::new_from_path(device_path.clone()) {
            Ok(handle) => Some(Self {
                handle,
                device_path,
            }),
            Err(e) => {
                log::debug!("amdgpu-sysfs: init {device_path:?} failed: {e}");
                None
            }
        }
    }

    /// First hwmon subdir under `device/hwmon/`.
    fn hwmon(&self) -> Option<PathBuf> {
        std::fs::read_dir(self.device_path.join("hwmon"))
            .ok()?
            .flatten()
            .next()
            .map(|e| e.path())
    }

    fn hwmon_i64(&self, file: &str) -> Option<i64> {
        let path = self.hwmon()?.join(file);
        let s = std::fs::read_to_string(&path).ok()?;
        s.trim().parse().ok()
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
        // is_apu flag lives at /sys/class/drm/cardX/device/... on some kernels;
        // absent on many. Heuristic: integrated GPUs have very small VRAM
        // (usually UMA-carved 512 MB / 1 GB). Refine as we test on more chassis.
        match self.vram_total_mb() {
            Some(mb) if mb <= 2048 => GpuKind::Integrated,
            Some(_) => GpuKind::Discrete,
            None => GpuKind::Unknown,
        }
    }

    fn id(&self) -> String {
        // Resolve symlink to get the PCI address (e.g. .../0000:04:00.0).
        std::fs::canonicalize(&self.device_path)
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| self.device_path.to_string_lossy().into_owned())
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
}

/// NVIDIA GPU backed by `nvidia-smi`. The proprietary driver doesn't publish
/// per-clock/util/vram numbers via a stable sysfs interface — `nvidia-smi`
/// is the canonical read path. One CSV query per construction populates
/// every field; discover() rebuilds instances each snapshot so the numbers
/// stay fresh without long-lived state.
pub struct NvidiaGpu {
    pci_id: String,
    model: Option<String>,
    temp_c: Option<i64>,
    util_pct: Option<f32>,
    power_w: Option<f32>,
    freq_mhz: Option<i64>,
    vram_used_mb: Option<u64>,
    vram_total_mb: Option<u64>,
}

impl NvidiaGpu {
    fn new(device_path: PathBuf) -> Option<Self> {
        let pci_id = std::fs::canonicalize(&device_path)
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))?;
        let mut gpu = Self {
            pci_id: pci_id.clone(),
            model: None,
            temp_c: None,
            util_pct: None,
            power_w: None,
            freq_mhz: None,
            vram_used_mb: None,
            vram_total_mb: None,
        };
        // If the dGPU is asleep (power_state != D0), skip nvidia-smi — it
        // would wake the card to answer, defeating Auto/iGPU-only power
        // savings. Report the card's presence but leave metrics as None.
        let power_state = std::fs::read_to_string(device_path.join("power_state"))
            .ok()
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if power_state != "D0" {
            log::debug!("nvidia gpu {pci_id} power_state={power_state}, skipping nvidia-smi");
            return Some(gpu);
        }
        let out = match std::process::Command::new("nvidia-smi")
            .args([
                "-i",
                &pci_id,
                "--query-gpu=name,temperature.gpu,utilization.gpu,power.draw,clocks.gr,memory.used,memory.total",
                "--format=csv,noheader,nounits",
            ])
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
}

/// Enumerate every GPU present. Vendor-specific implementations sit behind
/// the `GpuTelemetry` trait so callers don't branch on hardware — the
/// consumer just iterates the returned `Vec`.
pub fn discover() -> Vec<Box<dyn GpuTelemetry>> {
    let mut out: Vec<Box<dyn GpuTelemetry>> = Vec::new();
    let entries = match std::fs::read_dir("/sys/class/drm") {
        Ok(e) => e,
        Err(e) => {
            log::warn!("gpu-facade: read /sys/class/drm failed: {e}");
            return out;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let dev = entry.path().join("device");
        let driver = driver_of(&dev);
        match driver.as_deref() {
            Some("amdgpu") => {
                if let Some(gpu) = AmdGpu::new(dev) {
                    out.push(Box::new(gpu));
                }
            }
            Some("nvidia") => {
                if let Some(gpu) = NvidiaGpu::new(dev) {
                    out.push(Box::new(gpu));
                }
            }
            other => log::debug!("gpu-facade: skipping {name}: driver={other:?}"),
        }
    }
    out
}

fn driver_of(dev: &Path) -> Option<String> {
    std::fs::read_link(dev.join("driver"))
        .ok()?
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
}
