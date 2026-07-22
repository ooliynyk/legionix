//! Sysfs client for the out-of-tree `legionix-wmi-bridge` kernel module
//! (see `dist/legionix-wmi-bridge/legionix-wmi-bridge.c`).
//!
//! On kernels 6.15-7.1 the module publishes fan RPM through hwmon and
//! GPU-mode + fan-curve endpoints under
//! `/sys/devices/platform/legionix-wmi-bridge/`. All operations are cheap
//! sysfs reads / writes; the kernel side owns the actual WMI evaluation.

use std::path::{Path, PathBuf};

use crate::{Error, Result, read_trimmed, write_str};

const SYSFS_ROOT: &str = "/sys/devices/platform/legionix-wmi-bridge";

/// Discrete iGPU/dGPU switching state exposed by LENOVO_OTHER_METHOD.
///
/// Mirrors the LenovoLegionToolkit `IGPUModeState` enum so upstream docs
/// and behaviour translate 1:1. Live-applicable on Legion Gaming AMD 2023+
/// generations (no reboot needed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuMode {
    /// Hybrid — dGPU is available to apps that request it; iGPU handles the rest.
    Hybrid = 0,
    /// iGPU-only — dGPU powered down entirely, best battery life.
    IGpuOnly = 1,
    /// Auto — firmware picks based on load; often the vendor default.
    Auto = 2,
}

impl GpuMode {
    pub fn from_raw(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Hybrid),
            1 => Some(Self::IGpuOnly),
            2 => Some(Self::Auto),
            _ => None,
        }
    }
}

/// True when the bridge module is loaded on this kernel — i.e. the sysfs
/// root exists. Callers that gate features on it should short-circuit when
/// this is false (e.g. on kernels ≥ 7.2 where upstream `lenovo-wmi-other`
/// covers the same functionality via different endpoints).
pub fn available() -> bool {
    let available = Path::new(SYSFS_ROOT).exists();
    log::debug!(
        "legionix-wmi-bridge sysfs root {}: {}",
        SYSFS_ROOT,
        if available { "present" } else { "absent" }
    );
    available
}

fn path(name: &str) -> PathBuf {
    Path::new(SYSFS_ROOT).join(name)
}

fn read_u32(name: &str) -> Result<u32> {
    let p = path(name);
    let raw = read_trimmed(&p)?;
    raw.parse().map_err(|_| Error::Parse {
        path: p,
        value: raw,
    })
}

pub fn get_gpu_mode() -> Result<GpuMode> {
    let p = path("gpu_mode");
    let v = read_u32("gpu_mode")?;
    GpuMode::from_raw(v).ok_or(Error::Parse {
        path: p,
        value: v.to_string(),
    })
}

pub fn set_gpu_mode(mode: GpuMode) -> Result<()> {
    let before = get_gpu_mode();
    log::info!("legionix-wmi-bridge: gpu_mode request={mode:?}; before={before:?}");
    write_str(&path("gpu_mode"), &(mode as u32).to_string())?;
    let after = get_gpu_mode();
    let applied = get_gpu_mode_status();
    match (&after, &applied) {
        (Ok(got), Ok(true)) if *got == mode => {
            log::info!("legionix-wmi-bridge: gpu_mode applied={got:?}");
            Ok(())
        }
        _ => {
            let consumers = crate::gpu::dgpu_consumers()
                .into_iter()
                .map(|c| format!("{}:{}", c.pid, c.name))
                .collect::<Vec<_>>();
            let detail = format!(
                "requested={mode:?}; read_back={after:?}; applied={applied:?}; dGPU consumers={consumers:?}"
            );
            log::warn!(
                "legionix-wmi-bridge: gpu_mode write accepted but not applied yet; {detail}; firmware queue or a hidden driver holder likely blocks it"
            );
            Err(Error::NotApplied(detail))
        }
    }
}

/// True when the last `set_gpu_mode` call has taken effect. Firmware
/// returns 0 while the dGPU is still busy (open GL/CL/CUDA context);
/// callers should retry after the user closes dGPU consumers.
pub fn get_gpu_mode_status() -> Result<bool> {
    Ok(read_u32("gpu_mode_status")? == 1)
}

/// Fire the firmware "deactivate dGPU" hint. Doesn't force-power-off the
/// PCI device — it lets BIOS suspend the dGPU if no one is currently
/// using it. Idempotent write; `1` is the only accepted value.
pub fn deactivate_dgpu() -> Result<()> {
    log::info!("legionix-wmi-bridge: request dGPU deactivation");
    write_str(&path("deactivate_dgpu"), "1")?;
    log::info!(
        "legionix-wmi-bridge: dGPU deactivation WMI request delivered; firmware does not expose a synchronous completion result"
    );
    Ok(())
}

pub const FAN_CURVE_POINTS: usize = 10;
pub const FAN_CURVE_MIN_LEVEL: u8 = 1;
pub const FAN_CURVE_MAX_LEVEL: u8 = 10;

pub fn get_fan_curve() -> Result<[u8; FAN_CURVE_POINTS]> {
    let p = path("fan_curve");
    let raw = read_trimmed(&p)?;
    let parts: Vec<&str> = raw.split_whitespace().collect();
    if parts.len() != FAN_CURVE_POINTS {
        return Err(Error::Parse {
            path: p,
            value: raw,
        });
    }
    let mut out = [0u8; FAN_CURVE_POINTS];
    for (i, s) in parts.iter().enumerate() {
        out[i] = s.parse().map_err(|_| Error::Parse {
            path: p.clone(),
            value: (*s).to_string(),
        })?;
    }
    Ok(out)
}

/// Per-fan firmware-declared maximum RPM. Vec index maps to fan_id-1 —
/// `[0]` = CPU fan (fan_id 1), `[1]` = GPU fan (fan_id 2). Read from the
/// bridge sysfs `fan_max_rpm` endpoint which emits space-separated values
/// in that fixed order. Consumers normalise EACH fan against its OWN max
/// (a single scalar under-fills the arc when the lower-rated fan peaks).
pub fn get_fan_max_rpm() -> Result<Vec<u32>> {
    let p = path("fan_max_rpm");
    let raw = read_trimmed(&p)?;
    raw.split_ascii_whitespace()
        .map(|s| {
            s.parse::<u32>().map_err(|_| Error::Parse {
                path: p.clone(),
                value: s.to_string(),
            })
        })
        .collect()
}

pub fn set_fan_curve(levels: &[u8; FAN_CURVE_POINTS]) -> Result<()> {
    for (i, &v) in levels.iter().enumerate() {
        if !(FAN_CURVE_MIN_LEVEL..=FAN_CURVE_MAX_LEVEL).contains(&v) {
            return Err(Error::OutOfRange {
                name: format!("fan_curve[{i}]"),
                value: v as i64,
                min: FAN_CURVE_MIN_LEVEL as i64,
                max: FAN_CURVE_MAX_LEVEL as i64,
            });
        }
    }
    let s = levels
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    log::info!("legionix-wmi-bridge: set fan curve={s}");
    write_str(&path("fan_curve"), &s)?;
    let read_back = get_fan_curve();
    if read_back.as_ref().is_ok_and(|got| got == levels) {
        log::info!("legionix-wmi-bridge: fan curve verified after write");
    } else {
        log::warn!(
            "legionix-wmi-bridge: fan curve read-back differs or failed: requested={levels:?}; read_back={read_back:?}"
        );
    }
    Ok(())
}
