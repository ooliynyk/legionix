//! Sysfs client for the out-of-tree `legionix-wmi-bridge` kernel module
//! (see `dist/legionix-wmi-bridge/legionix-wmi-bridge.c`).
//!
//! The module publishes fan RPM through hwmon and firmware-probed GPU
//! working-mode + fan-curve endpoints under
//! `/sys/devices/platform/legionix-wmi-bridge/`. All operations are cheap
//! sysfs reads / writes; the kernel side owns the actual WMI evaluation.

use std::{
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, read_trimmed, write_str};

const SYSFS_ROOT: &str = "/sys/devices/platform/legionix-wmi-bridge";

/// A GPU working mode assembled from the firmware's independently advertised
/// iGPU-policy and dynamic-display-switching capabilities.
///
/// These are protocol meanings, not a per-model list. [`supported_gpu_modes`]
/// is the source of truth for which entries may be offered on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuMode {
    /// Hybrid — dGPU is available to apps that request it; iGPU handles the rest.
    Hybrid = 0,
    /// iGPU-only — dGPU powered down entirely, best battery life.
    IGpuOnly = 1,
    /// Auto — firmware picks based on load; often the vendor default.
    Auto = 2,
    /// dGPU-only — internal display is routed to the dGPU. This is exposed
    /// only when firmware implements dynamic display switching.
    DGpuOnly = 3,
}

/// Next-boot display routing selected by the BIOS Setup variable.
///
/// This is deliberately separate from Lenovo's WMI iGPU policy. Some
/// firmware exposes Hybrid/iGPU-only/Auto through WMI while selecting
/// Switchable versus Discrete display routing through an independent UEFI
/// variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BiosGraphicsMode {
    Switchable = 0,
    Discrete = 1,
}

impl BiosGraphicsMode {
    fn from_raw(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Switchable),
            1 => Some(Self::Discrete),
            _ => None,
        }
    }
}

impl GpuMode {
    pub fn from_raw(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Hybrid),
            1 => Some(Self::IGpuOnly),
            2 => Some(Self::Auto),
            3 => Some(Self::DGpuOnly),
            _ => None,
        }
    }
}

/// True when the bridge module published its sysfs root. Individual features
/// must still be gated by their endpoint/capability files; kernel version and
/// module presence are not sufficient capability tests.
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

/// Returns exactly the WMI working modes accepted by this boot's firmware.
/// An absent `gpu_working_modes` file means an older bridge; it is treated as
/// unsupported instead of guessing a model-specific list.
fn supported_wmi_gpu_modes() -> Result<Vec<GpuMode>> {
    let p = path("gpu_working_modes");
    let raw = read_trimmed(&p)?;
    parse_supported_gpu_modes(&p, &raw)
}

/// Returns exactly the composed working modes accepted by this boot's
/// providers. A complete WMI route is authoritative; the independent BIOS
/// route is only a fallback when WMI exposes the three policy-only modes.
pub fn supported_gpu_modes() -> Result<Vec<GpuMode>> {
    let wmi_modes = supported_wmi_gpu_modes()?;
    let bios_provider_present = path("bios_graphics_mode").is_file();
    let bios_modes = bios_provider_present
        .then(supported_bios_graphics_modes)
        .transpose()
        .ok()
        .flatten();
    Ok(compose_supported_gpu_modes(
        wmi_modes,
        bios_provider_present,
        bios_modes.as_deref(),
    ))
}

fn compose_supported_gpu_modes(
    mut modes: Vec<GpuMode>,
    bios_provider_present: bool,
    bios_modes: Option<&[BiosGraphicsMode]>,
) -> Vec<GpuMode> {
    if !modes.contains(&GpuMode::DGpuOnly)
        && bios_provider_present
        && bios_modes.is_some_and(|bios_modes| {
            bios_modes.contains(&BiosGraphicsMode::Switchable)
                && bios_modes.contains(&BiosGraphicsMode::Discrete)
        })
    {
        modes.push(GpuMode::DGpuOnly);
    }
    modes
}

fn parse_supported_gpu_modes(p: &Path, raw: &str) -> Result<Vec<GpuMode>> {
    raw.split_ascii_whitespace()
        .map(|part| {
            let value = part.parse::<u32>().map_err(|_| Error::Parse {
                path: p.to_path_buf(),
                value: part.to_owned(),
            })?;
            GpuMode::from_raw(value).ok_or_else(|| Error::Parse {
                path: p.to_path_buf(),
                value: value.to_string(),
            })
        })
        .collect()
}

fn get_wmi_gpu_mode() -> Result<GpuMode> {
    let p = path("gpu_working_mode");
    let v = read_u32("gpu_working_mode")?;
    GpuMode::from_raw(v).ok_or(Error::Parse {
        path: p,
        value: v.to_string(),
    })
}

fn parse_supported_bios_graphics_modes(p: &Path, raw: &str) -> Result<Vec<BiosGraphicsMode>> {
    raw.split_ascii_whitespace()
        .map(|part| {
            let value = part.parse::<u32>().map_err(|_| Error::Parse {
                path: p.to_path_buf(),
                value: part.to_owned(),
            })?;
            BiosGraphicsMode::from_raw(value).ok_or_else(|| Error::Parse {
                path: p.to_path_buf(),
                value: value.to_string(),
            })
        })
        .collect()
}

/// Writable BIOS display routes advertised by the kernel transaction
/// provider. This file is absent while the provider is read-only.
pub fn supported_bios_graphics_modes() -> Result<Vec<BiosGraphicsMode>> {
    let p = path("bios_graphics_modes");
    let raw = read_trimmed(&p)?;
    parse_supported_bios_graphics_modes(&p, &raw)
}

pub fn get_bios_graphics_mode() -> Result<BiosGraphicsMode> {
    let p = path("bios_graphics_mode");
    let value = read_u32("bios_graphics_mode")?;
    BiosGraphicsMode::from_raw(value).ok_or(Error::Parse {
        path: p,
        value: value.to_string(),
    })
}

fn set_bios_graphics_mode(mode: BiosGraphicsMode) -> Result<()> {
    let supported = supported_bios_graphics_modes()?;
    if !supported.contains(&mode) {
        return Err(Error::NotSupported(format!(
            "BIOS graphics mode {mode:?} is not advertised writable; supported={supported:?}"
        )));
    }
    let before = get_bios_graphics_mode()?;
    if before == mode {
        return Ok(());
    }
    crate::gpu::preflight_bios_graphics_mode_transition(mode).map_err(|error| {
        Error::NotSupported(format!(
            "BIOS graphics-route safety preflight failed: {error}"
        ))
    })?;
    write_str(&path("bios_graphics_mode"), &(mode as u32).to_string())?;
    let after = get_bios_graphics_mode()?;
    if after != mode {
        return Err(Error::NotApplied(format!(
            "BIOS graphics route requested={mode:?}; read_back={after:?}"
        )));
    }
    Ok(())
}

/// Composed firmware configuration. A complete WMI provider is authoritative.
/// The audited BIOS selector is consulted only on policy-only firmware where
/// no coherent WMI display-route provider was advertised.
pub fn get_gpu_mode() -> Result<GpuMode> {
    if supported_wmi_gpu_modes()?.contains(&GpuMode::DGpuOnly) {
        return get_wmi_gpu_mode();
    }
    let bios_path = path("bios_graphics_mode");
    if bios_path.is_file() {
        match get_bios_graphics_mode()? {
            BiosGraphicsMode::Discrete => return Ok(GpuMode::DGpuOnly),
            BiosGraphicsMode::Switchable => {}
        }
    }
    get_wmi_gpu_mode()
}

fn set_wmi_gpu_mode(mode: GpuMode) -> Result<()> {
    let supported = supported_wmi_gpu_modes()?;
    if !supported.contains(&mode) {
        return Err(Error::NotSupported(format!(
            "WMI GPU policy {mode:?} is not advertised; supported={supported:?}"
        )));
    }
    let before = get_wmi_gpu_mode();
    if before.as_ref().is_ok_and(|current| *current == mode) {
        log::info!("legionix-wmi-bridge: WMI GPU-policy request={mode:?}; already applied");
        return Ok(());
    }
    log::info!(
        "legionix-wmi-bridge: WMI GPU-policy request={mode:?}; before={before:?}; supported={supported:?}"
    );
    write_str(&path("gpu_working_mode"), &(mode as u32).to_string())?;

    // GameZone method 42 queues a next-boot display-route command. Its paired
    // method 41 reports the settled state of this boot, not pending intent, so
    // crossing the dGPU-only boundary cannot be synchronously read back. The
    // bridge still verifies method-65 policy changes independently and returns
    // success only after every required setter was accepted.
    if before
        .as_ref()
        .is_ok_and(|current| *current == GpuMode::DGpuOnly)
        || mode == GpuMode::DGpuOnly
    {
        log::info!(
            "legionix-wmi-bridge: GPU display-route request accepted for next boot; requested={mode:?}; current_boot={before:?}"
        );
        return Ok(());
    }

    // Some firmware accepts the WMI write synchronously but updates the
    // readable working-mode field a little later. A single immediate read
    // made a valid queued transition look like a failure in the UI. Poll a
    // short, bounded window and report the final observed value — never
    // claim success merely because the write itself returned OK.
    const READBACK_ATTEMPTS: u8 = 8;
    const READBACK_DELAY: Duration = Duration::from_millis(125);
    let mut after = get_wmi_gpu_mode();
    for attempt in 1..=READBACK_ATTEMPTS {
        if after.as_ref().is_ok_and(|got| *got == mode) {
            log::info!(
                "legionix-wmi-bridge: WMI GPU-policy read-back confirmed={mode:?}; attempt={attempt}/{READBACK_ATTEMPTS}"
            );
            return Ok(());
        }
        if attempt < READBACK_ATTEMPTS {
            log::debug!(
                "legionix-wmi-bridge: GPU mode read-back pending; requested={mode:?}; attempt={attempt}/{READBACK_ATTEMPTS}; observed={after:?}"
            );
            thread::sleep(READBACK_DELAY);
            after = get_wmi_gpu_mode();
        }
    }
    // `gpu_mode_status` is not a portable completion signal: on some
    // firmware it remains 0 even after a mode read-back has changed (for
    // example Auto on the 14APH8). The only cross-generation confirmation
    // is the value we can read back from the mode endpoint itself.
    let consumers = crate::gpu::dgpu_consumers()
        .into_iter()
        .map(|c| format!("{}:{}", c.pid, c.name))
        .collect::<Vec<_>>();
    let legacy_status = get_gpu_mode_status();
    let detail = format!(
        "requested={mode:?}; read_back={after:?}; attempts={READBACK_ATTEMPTS}; legacy_status={legacy_status:?}; dGPU consumers={consumers:?}"
    );
    log::warn!(
        "legionix-wmi-bridge: GPU working-mode write did not read back as requested; {detail}; firmware queue or a driver/display holder may block it. Legionix will not restart the compositor or kill session processes."
    );
    Err(Error::NotApplied(detail))
}

pub fn set_gpu_mode(mode: GpuMode) -> Result<()> {
    let supported = supported_gpu_modes()?;
    if !supported.contains(&mode) {
        return Err(Error::NotSupported(format!(
            "GPU working mode {mode:?} is not advertised by this firmware; supported={supported:?}"
        )));
    }
    let before = get_gpu_mode()?;
    if before == mode {
        log::info!("legionix-wmi-bridge: GPU working-mode request={mode:?}; already applied");
        return Ok(());
    }
    crate::gpu::preflight_gpu_mode_transition(mode).map_err(|error| {
        Error::NotSupported(format!("GPU working-mode safety preflight failed: {error}"))
    })?;
    log::info!(
        "legionix-wmi-bridge: composed GPU working-mode request={mode:?}; before={before:?}; supported={supported:?}"
    );

    if supported_wmi_gpu_modes()?.contains(&GpuMode::DGpuOnly) {
        return set_wmi_gpu_mode(mode);
    }

    match mode {
        GpuMode::DGpuOnly => {
            if !path("bios_graphics_mode").is_file() {
                set_wmi_gpu_mode(GpuMode::DGpuOnly)?;
                return Ok(());
            }
            let prior_policy = get_wmi_gpu_mode()?;
            if prior_policy != GpuMode::Hybrid {
                set_wmi_gpu_mode(GpuMode::Hybrid)?;
            }
            if let Err(error) = set_bios_graphics_mode(BiosGraphicsMode::Discrete) {
                if prior_policy != GpuMode::Hybrid
                    && let Err(rollback) = set_wmi_gpu_mode(prior_policy)
                {
                    return Err(Error::NotApplied(format!(
                        "BIOS route failed ({error}); WMI policy rollback to {prior_policy:?} also failed ({rollback})"
                    )));
                }
                return Err(error);
            }
        }
        target_policy => {
            let prior_bios = path("bios_graphics_mode")
                .is_file()
                .then(get_bios_graphics_mode)
                .transpose()?;
            if prior_bios == Some(BiosGraphicsMode::Discrete) {
                set_bios_graphics_mode(BiosGraphicsMode::Switchable)?;
            }
            if let Err(error) = set_wmi_gpu_mode(target_policy) {
                if prior_bios == Some(BiosGraphicsMode::Discrete)
                    && let Err(rollback) = set_bios_graphics_mode(BiosGraphicsMode::Discrete)
                {
                    return Err(Error::NotApplied(format!(
                        "WMI policy failed ({error}); BIOS route rollback to Discrete also failed ({rollback})"
                    )));
                }
                return Err(error);
            }
        }
    }

    let after = get_gpu_mode()?;
    if after != mode {
        return Err(Error::NotApplied(format!(
            "composed GPU mode requested={mode:?}; read_back={after:?}"
        )));
    }
    Ok(())
}

/// Raw legacy status bit exported by some firmware. It is diagnostic only:
/// it is known to remain 0 on firmware that has already accepted and exposed
/// a new working mode, so UI must not use it as an apply verdict.
pub fn get_gpu_mode_status() -> Result<bool> {
    Ok(read_u32("gpu_mode_status")? == 1)
}

pub fn gpu_mode_status_available() -> bool {
    path("gpu_mode_status").is_file()
}

pub fn dgpu_deactivation_available() -> bool {
    path("deactivate_dgpu").is_file()
}

/// Fire the firmware "deactivate dGPU" hint. Doesn't force-power-off the
/// PCI device — it lets BIOS suspend the dGPU if no one is currently
/// using it. Idempotent write; `1` is the only accepted value.
fn ensure_deactivation_safe(mode: GpuMode) -> Result<()> {
    // This is a safety invariant, not a presentation rule. In dGPU-only
    // mode firmware may route the internal panel through the discrete card;
    // accepting a direct D-Bus/client call here could blank the session.
    // Refuse unknown state as well: callers must first obtain a trustworthy
    // firmware read-back instead of guessing from a UI default.
    if mode == GpuMode::DGpuOnly {
        let detail = "refusing dGPU deactivation while firmware is in dGPU-only mode";
        log::warn!("legionix-wmi-bridge: {detail}");
        return Err(Error::NotSupported(detail.into()));
    }
    Ok(())
}

pub fn deactivate_dgpu() -> Result<()> {
    if !crate::gpu::integrated_display_fallback_present() {
        return Err(Error::NotSupported(
            "refusing dGPU deactivation because no safe internal-display fallback was identified"
                .into(),
        ));
    }
    ensure_deactivation_safe(get_gpu_mode()?)?;
    log::info!("legionix-wmi-bridge: request dGPU deactivation");
    write_str(&path("deactivate_dgpu"), "1")?;
    log::info!(
        "legionix-wmi-bridge: dGPU deactivation WMI request delivered; firmware does not expose a synchronous completion result"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_deactivation_while_panel_may_use_dgpu() {
        assert!(ensure_deactivation_safe(GpuMode::DGpuOnly).is_err());
        assert!(ensure_deactivation_safe(GpuMode::Hybrid).is_ok());
        assert!(ensure_deactivation_safe(GpuMode::IGpuOnly).is_ok());
        assert!(ensure_deactivation_safe(GpuMode::Auto).is_ok());
    }

    #[test]
    fn working_mode_inventory_reflects_route_capability() {
        let path = Path::new("gpu_working_modes");
        assert_eq!(
            parse_supported_gpu_modes(path, "0 1 2\n").unwrap(),
            vec![GpuMode::Hybrid, GpuMode::IGpuOnly, GpuMode::Auto]
        );
        assert_eq!(
            parse_supported_gpu_modes(path, "0 1 2 3\n").unwrap(),
            vec![
                GpuMode::Hybrid,
                GpuMode::IGpuOnly,
                GpuMode::Auto,
                GpuMode::DGpuOnly
            ]
        );
        assert!(parse_supported_gpu_modes(path, "0 1 2 4\n").is_err());

        let bios_path = Path::new("bios_graphics_modes");
        assert_eq!(
            parse_supported_bios_graphics_modes(bios_path, "0 1\n").unwrap(),
            vec![BiosGraphicsMode::Switchable, BiosGraphicsMode::Discrete]
        );
        assert!(parse_supported_bios_graphics_modes(bios_path, "0 2\n").is_err());

        let wmi = vec![
            GpuMode::Hybrid,
            GpuMode::IGpuOnly,
            GpuMode::Auto,
            GpuMode::DGpuOnly,
        ];
        assert_eq!(
            compose_supported_gpu_modes(wmi.clone(), false, None),
            wmi,
            "machines without the BIOS provider retain their proven WMI route"
        );
        assert_eq!(
            compose_supported_gpu_modes(wmi.clone(), true, None),
            wmi,
            "a read-only BIOS diagnostic must not suppress a complete WMI route"
        );
        assert_eq!(
            compose_supported_gpu_modes(
                wmi.clone(),
                true,
                Some(&[BiosGraphicsMode::Switchable, BiosGraphicsMode::Discrete])
            ),
            wmi,
            "a complete WMI route remains authoritative over the BIOS fallback"
        );
        assert_eq!(
            compose_supported_gpu_modes(
                vec![GpuMode::Hybrid, GpuMode::IGpuOnly, GpuMode::Auto],
                true,
                Some(&[BiosGraphicsMode::Switchable, BiosGraphicsMode::Discrete])
            ),
            vec![
                GpuMode::Hybrid,
                GpuMode::IGpuOnly,
                GpuMode::Auto,
                GpuMode::DGpuOnly
            ],
            "a writable BIOS provider can supplement a policy-only WMI route"
        );
    }

    #[test]
    fn fan_table_line_parses_and_rejects() {
        let p = std::path::Path::new("fan_table");
        let good = "instance=2 mode=3 fan_id=0 sensor_id=1 speeds=0,1700 temps=60,80";
        let table = parse_fan_table_line(p, good).unwrap();
        assert_eq!(table.instance, 2);
        assert_eq!(table.mode, 3);
        assert_eq!(table.speeds_rpm, vec![0, 1700]);
        assert_eq!(table.temps_c, vec![60, 80]);
        // Truncated mid-population: speeds/temps length mismatch.
        let torn = "instance=0 mode=3 fan_id=0 sensor_id=1 speeds=0,1700 temps=60";
        assert!(parse_fan_table_line(p, torn).is_err());
        assert!(parse_fan_table_line(p, "garbage").is_err());
    }

    #[test]
    fn profile_tunable_line_is_strict() {
        let p = Path::new("profile_tunables");
        let record = parse_profile_tunable_line(p, "01010300 00000007 54 60 1 20 100").unwrap();
        assert_eq!(record.id, 0x0101_0300);
        assert_eq!(record.current, 54);
        assert!(parse_profile_tunable_line(p, "01010300 7 54 60 0 20 100").is_err());
        assert!(parse_profile_tunable_line(p, "01010300 7 101 60 1 20 100").is_err());
        assert!(parse_profile_tunable_line(p, "01010300 7 54 60 1 20").is_err());
    }
}

pub const FAN_CURVE_POINTS: usize = 10;
pub const FAN_CURVE_MIN_LEVEL: u8 = 1;
pub const FAN_CURVE_MAX_LEVEL: u8 = 10;
const FAN_CURVE_READBACK_ATTEMPTS: u8 = 8;
const FAN_CURVE_READBACK_DELAY: Duration = Duration::from_millis(125);

pub fn validate_fan_curve(levels: &[u8; FAN_CURVE_POINTS]) -> Result<()> {
    for (i, &value) in levels.iter().enumerate() {
        if !(FAN_CURVE_MIN_LEVEL..=FAN_CURVE_MAX_LEVEL).contains(&value) {
            return Err(Error::OutOfRange {
                name: format!("fan_curve[{i}]"),
                value: value as i64,
                min: FAN_CURVE_MIN_LEVEL as i64,
                max: FAN_CURVE_MAX_LEVEL as i64,
            });
        }
        if i > 0 && value < levels[i - 1] {
            return Err(Error::NotSupported(format!(
                "fan curve must be nondecreasing: point {i}={value} is below point {}={}",
                i - 1,
                levels[i - 1]
            )));
        }
    }
    Ok(())
}

/// One firmware-declared fan table. IDs are intentionally preserved as raw
/// firmware values: their meaning differs across generations, while the
/// speed/temperature arrays are the portable UI contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanTable {
    pub instance: u8,
    pub mode: u8,
    pub fan_id: u8,
    pub sensor_id: u8,
    pub speeds_rpm: Vec<u32>,
    pub temps_c: Vec<u32>,
}

/// One firmware-declared mode-specific capability record. The raw attribute
/// ID is preserved so unknown future tunables are not discarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capdata01 {
    pub instance: u8,
    pub id: u32,
    pub support: u32,
    pub default: u32,
    pub step: u32,
    pub min: u32,
    pub max: u32,
}

/// One mode-specific tunable that the bridge has allowlisted and confirmed as
/// readable+writable from a complete Capability Data 01 inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileTunable {
    pub id: u32,
    pub support: u32,
    pub current: u32,
    pub default: u32,
    pub step: u32,
    pub min: u32,
    pub max: u32,
}

fn parse_profile_tunable_line(p: &Path, line: &str) -> Result<ProfileTunable> {
    let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
    if fields.len() != 7 {
        return Err(Error::Parse {
            path: p.to_owned(),
            value: line.to_owned(),
        });
    }
    let hex = |index: usize| {
        u32::from_str_radix(fields[index], 16).map_err(|_| Error::Parse {
            path: p.to_owned(),
            value: line.to_owned(),
        })
    };
    let decimal = |index: usize| {
        fields[index].parse::<u32>().map_err(|_| Error::Parse {
            path: p.to_owned(),
            value: line.to_owned(),
        })
    };
    let record = ProfileTunable {
        id: hex(0)?,
        support: hex(1)?,
        current: decimal(2)?,
        default: decimal(3)?,
        step: decimal(4)?,
        min: decimal(5)?,
        max: decimal(6)?,
    };
    if record.step == 0
        || record.min > record.max
        || !(record.min..=record.max).contains(&record.current)
        || !(record.min..=record.max).contains(&record.default)
        || !(record.current - record.min).is_multiple_of(record.step)
        || !(record.default - record.min).is_multiple_of(record.step)
    {
        return Err(Error::Parse {
            path: p.to_owned(),
            value: line.to_owned(),
        });
    }
    Ok(record)
}

pub fn get_profile_tunables() -> Result<Vec<ProfileTunable>> {
    let p = path("profile_tunables");
    let raw = read_trimmed(&p)?;
    raw.lines()
        .map(|line| parse_profile_tunable_line(&p, line))
        .collect()
}

pub fn set_profile_tunable(id: u32, value: u32) -> Result<()> {
    let records = get_profile_tunables()?;
    let record = records
        .iter()
        .find(|record| record.id == id)
        .ok_or_else(|| Error::NotSupported(format!("profile tunable 0x{id:08x} is unavailable")))?;
    if !(record.min..=record.max).contains(&value)
        || !(value - record.min).is_multiple_of(record.step)
    {
        return Err(Error::OutOfRange {
            name: format!("profile_tunable.0x{id:08x}"),
            value: value as i64,
            min: record.min as i64,
            max: record.max as i64,
        });
    }
    write_str(&path("profile_tunables"), &format!("{id:08x} {value}"))
}

/// Read the bridge's decoded, read-only Capability Data 01 inventory.
pub fn get_capdata01() -> Result<Vec<Capdata01>> {
    let p = path("capdata01");
    let raw = read_trimmed(&p)?;
    raw.lines()
        .map(|line| {
            let field = |name: &str| -> Result<&str> {
                line.split_ascii_whitespace()
                    .find_map(|part| part.strip_prefix(name))
                    .ok_or_else(|| Error::Parse {
                        path: p.clone(),
                        value: line.to_owned(),
                    })
            };
            let decimal = |name: &str| -> Result<u32> {
                field(name)?.parse().map_err(|_| Error::Parse {
                    path: p.clone(),
                    value: line.to_owned(),
                })
            };
            let hex = |name: &str| -> Result<u32> {
                u32::from_str_radix(field(name)?.trim_start_matches("0x"), 16).map_err(|_| {
                    Error::Parse {
                        path: p.clone(),
                        value: line.to_owned(),
                    }
                })
            };
            Ok(Capdata01 {
                instance: decimal("instance=")?.try_into().map_err(|_| Error::Parse {
                    path: p.clone(),
                    value: line.to_owned(),
                })?,
                id: hex("id=")?,
                support: hex("support=")?,
                default: decimal("default=")?,
                step: decimal("step=")?,
                min: decimal("min=")?,
                max: decimal("max=")?,
            })
        })
        .collect()
}

pub fn capabilities() -> Result<String> {
    read_trimmed(&path("capabilities"))
}

/// Read all validated fan tables from the firmware WMI data block.
///
/// A read can race the DKMS bridge still populating the node right after
/// module init, so a malformed line is skipped with a warning instead of
/// discarding the whole set; the read fails only when no line parses.
pub fn get_fan_tables() -> Result<Vec<FanTable>> {
    let p = path("fan_table");
    let raw = read_trimmed(&p)?;
    let mut tables = Vec::new();
    let mut first_err = None;
    for line in raw.lines() {
        match parse_fan_table_line(&p, line) {
            Ok(table) => tables.push(table),
            Err(err) => {
                log::warn!("wmi bridge: skipping malformed fan_table line: {line}");
                first_err.get_or_insert(err);
            }
        }
    }
    match (tables.is_empty(), first_err) {
        (true, Some(err)) => Err(err),
        _ => Ok(tables),
    }
}

fn parse_fan_table_line(p: &std::path::Path, line: &str) -> Result<FanTable> {
    let parse_err = || Error::Parse {
        path: p.to_path_buf(),
        value: line.to_owned(),
    };
    let field = |name: &str| -> Result<&str> {
        line.split_ascii_whitespace()
            .find_map(|part| part.strip_prefix(name))
            .ok_or_else(parse_err)
    };
    let byte = |name: &str| -> Result<u8> { field(name)?.parse().map_err(|_| parse_err()) };
    let values = |name: &str| -> Result<Vec<u32>> {
        field(name)?
            .split(',')
            .map(|value| value.parse().map_err(|_| parse_err()))
            .collect()
    };
    let table = FanTable {
        instance: field("instance=")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0),
        mode: byte("mode=")?,
        fan_id: byte("fan_id=")?,
        sensor_id: byte("sensor_id=")?,
        speeds_rpm: values("speeds=")?,
        temps_c: values("temps=")?,
    };
    if table.speeds_rpm.len() != table.temps_c.len() || table.speeds_rpm.is_empty() {
        return Err(parse_err());
    }
    Ok(table)
}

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

/// Firmware-declared cross-record fan RPM ceiling derived from every
/// `LENOVO_FAN_TABLE_DATA` instance. The raw `Fan_Id` tuple is deliberately
/// not mapped onto hwmon channels because that convention varies by firmware.
/// An empty result means no trustworthy ceiling was discovered.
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
    validate_fan_curve(levels)?;
    let before = get_fan_curve()?;
    // A rollback is only safe when the prior state itself satisfies the ABI
    // contract accepted by both old and new bridge versions.
    validate_fan_curve(&before)?;

    let requested = levels
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    log::info!("legionix-wmi-bridge: set fan curve={requested}; before={before:?}");
    if let Err(write_error) = write_str(&path("fan_curve"), &requested) {
        let observed = get_fan_curve();
        if observed.as_ref().is_ok_and(|current| current == &before) {
            return Err(write_error);
        }
        let rollback = restore_fan_curve(&before);
        let detail = format!(
            "fan curve sysfs write failed after a possible firmware mutation: requested={levels:?}; before={before:?}; observed={observed:?}; rollback={rollback:?}; write_error={write_error}"
        );
        log::warn!("legionix-wmi-bridge: {detail}");
        return Err(Error::NotApplied(detail));
    }

    let mut read_back = get_fan_curve();
    for attempt in 1..=FAN_CURVE_READBACK_ATTEMPTS {
        if read_back.as_ref().is_ok_and(|got| got == levels) {
            log::info!(
                "legionix-wmi-bridge: fan curve verified after write; attempt={attempt}/{FAN_CURVE_READBACK_ATTEMPTS}"
            );
            return Ok(());
        }
        if attempt < FAN_CURVE_READBACK_ATTEMPTS {
            log::debug!(
                "legionix-wmi-bridge: fan curve read-back pending; requested={levels:?}; attempt={attempt}/{FAN_CURVE_READBACK_ATTEMPTS}; observed={read_back:?}"
            );
            thread::sleep(FAN_CURVE_READBACK_DELAY);
            read_back = get_fan_curve();
        }
    }
    let rollback = restore_fan_curve(&before);
    let detail = format!(
        "fan curve read-back differs or failed: requested={levels:?}; before={before:?}; read_back={read_back:?}; attempts={FAN_CURVE_READBACK_ATTEMPTS}; rollback={rollback:?}"
    );
    log::warn!("legionix-wmi-bridge: {detail}");
    Err(Error::NotApplied(detail))
}

fn restore_fan_curve(levels: &[u8; FAN_CURVE_POINTS]) -> Result<()> {
    let encoded = levels
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    write_str(&path("fan_curve"), &encoded)?;
    let mut observed = get_fan_curve();
    for attempt in 1..=FAN_CURVE_READBACK_ATTEMPTS {
        if observed.as_ref().is_ok_and(|current| current == levels) {
            log::warn!(
                "legionix-wmi-bridge: prior fan curve restored and verified; attempt={attempt}/{FAN_CURVE_READBACK_ATTEMPTS}"
            );
            return Ok(());
        }
        if attempt < FAN_CURVE_READBACK_ATTEMPTS {
            thread::sleep(FAN_CURVE_READBACK_DELAY);
            observed = get_fan_curve();
        }
    }
    Err(Error::NotApplied(format!(
        "fan curve rollback did not verify: expected={levels:?}; observed={observed:?}"
    )))
}

#[cfg(test)]
mod fan_curve_tests {
    use super::validate_fan_curve;

    #[test]
    fn fan_curve_validation_rejects_decreasing_points() {
        assert!(validate_fan_curve(&[1, 2, 2, 4, 5, 5, 7, 8, 9, 10]).is_ok());
        assert!(validate_fan_curve(&[1, 2, 3, 4, 3, 6, 7, 8, 9, 10]).is_err());
        assert!(validate_fan_curve(&[0, 2, 3, 4, 5, 6, 7, 8, 9, 10]).is_err());
    }
}
