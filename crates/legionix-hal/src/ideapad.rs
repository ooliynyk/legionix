//! Toggles exposed by the `ideapad_laptop` platform driver: rapid-charge,
//! Fn-lock, camera-power, and battery conservation mode. All probe at runtime
//! and return `None` (or `Error::NotFound`) when the corresponding sysfs node
//! is absent — Legion generations vary in which knobs land.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{LazyLock, Mutex},
    thread,
    time::Duration,
};

use crate::error::{Error, Result, read_i64, read_trimmed, write_str};

const PLATFORM_DEVICES: &str = "/sys/bus/platform/devices";
const POWER_SUPPLIES: &str = "/sys/class/power_supply";
static MUTATION_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

fn vpc_dir_in(root: &Path) -> Result<Option<PathBuf>> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Ok(None);
    };
    let mut candidates = entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("VPC2004:"))
        .map(|entry| entry.path())
        .filter(|path| {
            [
                "rapid_charge",
                "fn_lock",
                "camera_power",
                "conservation_mode",
            ]
            .iter()
            .any(|name| path.join(name).exists())
        })
        .collect::<Vec<_>>();
    candidates.sort();
    match candidates.as_slice() {
        [] => Ok(None),
        [path] => Ok(Some(path.clone())),
        _ => Err(Error::NotSupported(format!(
            "ambiguous ideapad_laptop instances: {}",
            candidates
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

pub fn vpc_dir() -> Result<Option<PathBuf>> {
    vpc_dir_in(Path::new(PLATFORM_DEVICES))
}

fn node(name: &str) -> Result<Option<PathBuf>> {
    let Some(dir) = vpc_dir()? else {
        return Ok(None);
    };
    let path = dir.join(name);
    Ok(path.exists().then_some(path))
}

/// Newer Legion firmware exposes the physical camera switch through the
/// Lenovo WMI camera input driver. Some distributions ship that driver but
/// do not autoload it because the WMI device has no modalias match. Loading
/// it from the privileged daemon makes the hardware event path available
/// without asking users to run modprobe manually. A missing/blocked module is
/// logged and the legacy VPC endpoint remains usable as a fallback.
fn ensure_camera_wmi_driver() {
    if Path::new("/sys/module/lenovo_wmi_camera").exists() {
        return;
    }
    match Command::new("modprobe").arg("lenovo_wmi_camera").output() {
        Ok(output) if output.status.success() => {
            log::info!("lenovo_wmi_camera loaded for physical camera privacy events");
        }
        Ok(output) => log::warn!(
            "lenovo_wmi_camera unavailable; modprobe failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => log::warn!("lenovo_wmi_camera probe failed: {error}"),
    }
}

/// Write a boolean VPC setting and require the EC to expose the requested
/// value back. Lenovo firmware often accepts a sysfs write before applying it
/// (or silently ignores it), so a successful `write(2)` is not a success
/// verdict for user-facing controls.
fn set_bool_verified(name: &'static str, path: &Path, enabled: bool) -> Result<()> {
    let want = i64::from(enabled);
    log::info!(
        "ideapad_laptop: set {name}={enabled}; path={}",
        path.display()
    );
    write_str(path, if enabled { "1" } else { "0" })?;

    const READBACK_ATTEMPTS: u8 = 8;
    const READBACK_DELAY: Duration = Duration::from_millis(125);
    let mut observed = read_i64(path);
    for attempt in 1..=READBACK_ATTEMPTS {
        if observed.as_ref().is_ok_and(|got| *got == want) {
            log::info!(
                "ideapad_laptop: {name} verified={enabled}; attempt={attempt}/{READBACK_ATTEMPTS}"
            );
            return Ok(());
        }
        if attempt < READBACK_ATTEMPTS {
            log::debug!(
                "ideapad_laptop: {name} read-back pending; requested={want}; attempt={attempt}/{READBACK_ATTEMPTS}; observed={observed:?}"
            );
            thread::sleep(READBACK_DELAY);
            observed = read_i64(path);
        }
    }
    let detail =
        format!("{name} requested={want}; read_back={observed:?}; attempts={READBACK_ATTEMPTS}");
    log::warn!("ideapad_laptop: firmware did not apply write; {detail}");
    Err(Error::NotApplied(detail))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChargeMode {
    Fast,
    Standard,
    LongLife,
}

impl ChargeMode {
    fn token(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Standard => "Standard",
            Self::LongLife => "Long_Life",
        }
    }

    fn parse(token: &str) -> Option<Self> {
        match token {
            "Fast" => Some(Self::Fast),
            "Standard" => Some(Self::Standard),
            "Long_Life" => Some(Self::LongLife),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ChargeTypes {
    available: Vec<ChargeMode>,
    current: ChargeMode,
}

fn parse_charge_types(raw: &str) -> Result<ChargeTypes> {
    let mut available = Vec::new();
    let mut current = None;
    for raw_token in raw.split_ascii_whitespace() {
        let selected = raw_token.starts_with('[') && raw_token.ends_with(']');
        let token = raw_token.trim_start_matches('[').trim_end_matches(']');
        let Some(mode) = ChargeMode::parse(token) else {
            continue;
        };
        if !available.contains(&mode) {
            available.push(mode);
        }
        if selected
            && current.replace(mode).is_some() {
                return Err(Error::NotSupported(format!(
                    "multiple active battery charge types in {raw:?}"
                )));
            }
    }
    let current = current.ok_or_else(|| {
        Error::NotSupported(format!(
            "no supported active battery charge type in {raw:?}"
        ))
    })?;
    Ok(ChargeTypes { available, current })
}

fn charge_types_path_in(root: &Path) -> Result<Option<PathBuf>> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(Error::Read {
                path: root.to_path_buf(),
                source,
            });
        }
    };
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|source| Error::Read {
            path: root.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let charge_types = path.join("charge_types");
        if !charge_types.exists() {
            continue;
        }
        if read_trimmed(&path.join("type"))? != "Battery" {
            continue;
        }
        let state = read_charge_types(&charge_types)?;
        if state.available.contains(&ChargeMode::Standard)
            && state.available.contains(&ChargeMode::LongLife)
        {
            candidates.push(charge_types);
        }
    }
    candidates.sort();
    match candidates.as_slice() {
        [] => Ok(None),
        [path] => Ok(Some(path.clone())),
        _ => Err(Error::NotSupported(format!(
            "multiple batteries expose charge_types: {}",
            candidates
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn charge_types_path() -> Result<Option<PathBuf>> {
    charge_types_path_in(Path::new(POWER_SUPPLIES))
}

fn read_charge_types(path: &Path) -> Result<ChargeTypes> {
    parse_charge_types(&read_trimmed(path)?)
}

fn set_charge_mode_verified(path: &Path, target: ChargeMode) -> Result<()> {
    let before = read_charge_types(path)?;
    if !before.available.contains(&target) {
        return Err(Error::NotSupported(format!(
            "battery does not advertise charge type {}",
            target.token()
        )));
    }
    if before.current == target {
        return Ok(());
    }
    write_str(path, target.token())?;
    const READBACK_ATTEMPTS: u8 = 8;
    const READBACK_DELAY: Duration = Duration::from_millis(125);
    let mut observed = read_charge_types(path);
    for attempt in 1..=READBACK_ATTEMPTS {
        if observed.as_ref().is_ok_and(|state| state.current == target) {
            log::info!(
                "battery charge type verified: {}; attempt={attempt}/{READBACK_ATTEMPTS}",
                target.token()
            );
            return Ok(());
        }
        if attempt < READBACK_ATTEMPTS {
            thread::sleep(READBACK_DELAY);
            observed = read_charge_types(path);
        }
    }
    let rollback = write_str(path, before.current.token()).and_then(|()| {
        thread::sleep(READBACK_DELAY);
        let mut restored = read_charge_types(path);
        let mut stable_reads = 0u8;
        for attempt in 1..=READBACK_ATTEMPTS {
            if restored
                .as_ref()
                .is_ok_and(|state| state.current == before.current)
            {
                stable_reads += 1;
                if stable_reads >= 2 {
                    return Ok(());
                }
            } else {
                stable_reads = 0;
            }
            if attempt < READBACK_ATTEMPTS {
                thread::sleep(READBACK_DELAY);
                restored = read_charge_types(path);
            }
        }
        Err(Error::NotApplied(format!(
            "charge_type rollback requested={}; read_back={restored:?}; attempts={READBACK_ATTEMPTS}",
            before.current.token()
        )))
    });
    Err(Error::NotApplied(format!(
        "charge_type requested={}; read_back={observed:?}; attempts={READBACK_ATTEMPTS}; rollback={rollback:?}",
        target.token()
    )))
}

// ── rapid_charge ──────────────────────────────────────────────────────────

pub fn rapid_charge() -> Result<Option<bool>> {
    if let Some(path) = charge_types_path()? {
        let state = read_charge_types(&path)?;
        return Ok(state
            .available
            .contains(&ChargeMode::Fast)
            .then_some(state.current == ChargeMode::Fast));
    }
    let Some(p) = node("rapid_charge")? else {
        return Ok(None);
    };
    Ok(Some(read_i64(&p)? == 1))
}

pub fn set_rapid_charge(enabled: bool) -> Result<()> {
    let _guard = MUTATION_LOCK
        .lock()
        .map_err(|_| Error::NotSupported("battery mutation lock poisoned".into()))?;
    if let Some(path) = charge_types_path()? {
        let state = read_charge_types(&path)?;
        let target = if enabled {
            ChargeMode::Fast
        } else if state.current == ChargeMode::Fast {
            ChargeMode::Standard
        } else {
            return Ok(());
        };
        return set_charge_mode_verified(&path, target);
    }
    let p = node("rapid_charge")?.ok_or(Error::NotFound("rapid_charge"))?;
    if enabled
        && let Some(peer) = node("conservation_mode")?
        && read_i64(&peer)? == 1
    {
        set_bool_verified("conservation_mode", &peer, false)?;
        if let Err(error) = set_bool_verified("rapid_charge", &p, true) {
            let rollback = set_bool_verified("rapid_charge", &p, false)
                .and_then(|()| set_bool_verified("conservation_mode", &peer, true));
            return Err(Error::NotApplied(format!(
                "rapid_charge failed: {error}; conservation rollback={rollback:?}"
            )));
        }
        return Ok(());
    }
    set_bool_verified("rapid_charge", &p, enabled)
}

// ── fn_lock ───────────────────────────────────────────────────────────────

pub fn fn_lock() -> Result<Option<bool>> {
    let Some(p) = node("fn_lock")? else {
        return Ok(None);
    };
    Ok(Some(read_i64(&p)? == 1))
}

pub fn set_fn_lock(enabled: bool) -> Result<()> {
    let _guard = MUTATION_LOCK
        .lock()
        .map_err(|_| Error::NotSupported("ideapad mutation lock poisoned".into()))?;
    let p = node("fn_lock")?.ok_or(Error::NotFound("fn_lock"))?;
    set_bool_verified("fn_lock", &p, enabled)
}

// ── usb_charging ──────────────────────────────────────────────────────────
// Always-on USB: keep the powered USB port charging phones while the
// laptop sleeps or is off. Plain VPC boolean, same shape as fn_lock.

pub fn usb_charging() -> Result<Option<bool>> {
    let Some(p) = node("usb_charging")? else {
        return Ok(None);
    };
    Ok(Some(read_i64(&p)? == 1))
}

pub fn set_usb_charging(enabled: bool) -> Result<()> {
    let _guard = MUTATION_LOCK
        .lock()
        .map_err(|_| Error::NotSupported("ideapad mutation lock poisoned".into()))?;
    let p = node("usb_charging")?.ok_or(Error::NotFound("usb_charging"))?;
    set_bool_verified("usb_charging", &p, enabled)
}

// ── camera_power ──────────────────────────────────────────────────────────
//
// Two backends. Preferred: the VPC `camera_power` node. Newer firmware/
// kernels drop it (CFG bit 19 unset on 2023+ AMD Legions), yet the machine
// still ships a fixed UVC webcam — for those the kernel-standard software
// kill is the per-device USB `authorized` flag: 0 detaches the camera,
// 1 re-probes it, and a reboot always restores the default (authorized).

const USB_DEVICES: &str = "/sys/bus/usb/devices";

/// The built-in webcam's device directory, if any. Only devices that are
/// both fixed (`removable == "fixed"`) and video-class qualify — external
/// webcams are never touched. A deauthorized camera loses its interface
/// subdirs, so a fixed device with `authorized == 0` and a camera-ish
/// product string still counts (otherwise the toggle would vanish the
/// moment it is switched off).
fn usb_camera_dir_in(root: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.join("idVendor").exists() && path.join("authorized").exists())
        .filter(|path| {
            read_trimmed(&path.join("removable")).is_ok_and(|removable| removable == "fixed")
        })
        .filter(|path| {
            has_video_interface(path)
                || (read_i64(&path.join("authorized")).is_ok_and(|a| a == 0)
                    && read_trimmed(&path.join("product"))
                        .is_ok_and(|product| product.to_lowercase().contains("cam")))
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

fn usb_camera_dir() -> Option<PathBuf> {
    usb_camera_dir_in(Path::new(USB_DEVICES))
}

fn has_video_interface(device: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(device) else {
        return false;
    };
    entries.flatten().map(|entry| entry.path()).any(|iface| {
        read_trimmed(&iface.join("bInterfaceClass")).is_ok_and(|class| class == "0e")
    })
}

pub fn camera_power() -> Result<Option<bool>> {
    if let Some(p) = node("camera_power")? {
        return Ok(Some(read_i64(&p)? == 1));
    }
    let Some(dir) = usb_camera_dir() else {
        return Ok(None);
    };
    Ok(Some(read_i64(&dir.join("authorized"))? == 1))
}

pub fn set_camera_power(enabled: bool) -> Result<()> {
    let _guard = MUTATION_LOCK
        .lock()
        .map_err(|_| Error::NotSupported("ideapad mutation lock poisoned".into()))?;
    ensure_camera_wmi_driver();
    if let Some(p) = node("camera_power")? {
        return set_bool_verified("camera_power", &p, enabled);
    }
    let dir = usb_camera_dir().ok_or(Error::NotFound("camera_power"))?;
    let path = dir.join("authorized");
    write_str(&path, if enabled { "1" } else { "0" })?;
    let read_back = read_i64(&path)? == 1;
    if read_back != enabled {
        return Err(Error::NotSupported(format!(
            "usb camera authorized read-back mismatch: wanted {enabled}, got {read_back}"
        )));
    }
    log::info!(
        "camera_power via usb fallback: {} authorized={}",
        dir.display(),
        enabled as u8
    );
    Ok(())
}

// ── conservation_mode ─────────────────────────────────────────────────────

fn conservation_node() -> Result<PathBuf> {
    node("conservation_mode")?.ok_or(Error::NotFound("conservation_mode (ideapad_laptop)"))
}

pub fn conservation() -> Result<bool> {
    if let Some(path) = charge_types_path()? {
        let state = read_charge_types(&path)?;
        if !state.available.contains(&ChargeMode::LongLife) {
            return Err(Error::NotSupported(
                "battery does not advertise Long_Life charge type".into(),
            ));
        }
        return Ok(state.current == ChargeMode::LongLife);
    }
    Ok(read_i64(&conservation_node()?)? == 1)
}

/// Requires root.
pub fn set_conservation(enabled: bool) -> Result<()> {
    let _guard = MUTATION_LOCK
        .lock()
        .map_err(|_| Error::NotSupported("battery mutation lock poisoned".into()))?;
    if let Some(path) = charge_types_path()? {
        let state = read_charge_types(&path)?;
        let target = if enabled {
            ChargeMode::LongLife
        } else if state.current == ChargeMode::LongLife {
            ChargeMode::Standard
        } else {
            return Ok(());
        };
        return set_charge_mode_verified(&path, target);
    }
    let path = conservation_node()?;
    if enabled
        && let Some(peer) = node("rapid_charge")?
        && read_i64(&peer)? == 1
    {
        set_bool_verified("rapid_charge", &peer, false)?;
        if let Err(error) = set_bool_verified("conservation_mode", &path, true) {
            let rollback = set_bool_verified("conservation_mode", &path, false)
                .and_then(|()| set_bool_verified("rapid_charge", &peer, true));
            return Err(Error::NotApplied(format!(
                "conservation_mode failed: {error}; rapid_charge rollback={rollback:?}"
            )));
        }
        return Ok(());
    }
    set_bool_verified("conservation_mode", &path, enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture(name: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "legionix-ideapad-{name}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn usb_camera_fallback_selects_only_fixed_video_devices() {
        let root = fixture("usbcam");
        let write = |dir: &Path, name: &str, value: &str| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(name), value).unwrap();
        };

        // External webcam: video class but removable — must never match.
        let external = root.join("2-1");
        write(&external, "idVendor", "046d");
        write(&external, "authorized", "1");
        write(&external, "removable", "removable");
        write(&external.join("2-1:1.0"), "bInterfaceClass", "0e");

        // Fixed non-video device (HID hub) — must never match.
        let hid = root.join("1-4");
        write(&hid, "idVendor", "048d");
        write(&hid, "authorized", "1");
        write(&hid, "removable", "fixed");
        write(&hid.join("1-4:1.0"), "bInterfaceClass", "03");

        // The built-in camera: fixed + UVC interface.
        let cam = root.join("1-3");
        write(&cam, "idVendor", "30c9");
        write(&cam, "authorized", "1");
        write(&cam, "removable", "fixed");
        write(&cam, "product", "Integrated Camera");
        write(&cam.join("1-3:1.0"), "bInterfaceClass", "0e");

        assert_eq!(usb_camera_dir_in(&root), Some(cam.clone()));

        // Deauthorized: interfaces vanish, but the fixed camera-ish product
        // keeps the device discoverable so the toggle can switch it back on.
        std::fs::remove_dir_all(cam.join("1-3:1.0")).unwrap();
        std::fs::write(cam.join("authorized"), "0").unwrap();
        assert_eq!(usb_camera_dir_in(&root), Some(cam));
    }

    #[test]
    fn parses_standard_charge_types() {
        let state = parse_charge_types("Fast Standard [Long_Life]\n").unwrap();
        assert_eq!(state.current, ChargeMode::LongLife);
        assert_eq!(
            state.available,
            vec![ChargeMode::Fast, ChargeMode::Standard, ChargeMode::LongLife]
        );
    }

    #[test]
    fn discovers_numbered_vpc_instance() {
        let root = fixture("vpc");
        let vpc = root.join("VPC2004:07");
        std::fs::create_dir_all(&vpc).unwrap();
        std::fs::write(vpc.join("fn_lock"), "1").unwrap();
        assert_eq!(vpc_dir_in(&root).unwrap(), Some(vpc));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovers_battery_by_type_not_name() {
        let root = fixture("battery");
        let battery = root.join("CMB1");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("type"), "Battery\n").unwrap();
        std::fs::write(battery.join("charge_types"), "Fast [Standard] Long_Life\n").unwrap();
        assert_eq!(
            charge_types_path_in(&root).unwrap(),
            Some(battery.join("charge_types"))
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_standard_charge_types_fails_closed() {
        let root = fixture("malformed-battery");
        let battery = root.join("BAT7");
        std::fs::create_dir_all(&battery).unwrap();
        std::fs::write(battery.join("type"), "Battery\n").unwrap();
        std::fs::write(battery.join("charge_types"), "Fast Standard Long_Life\n").unwrap();
        assert!(charge_types_path_in(&root).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn power_supply_enumeration_errors_do_not_authorize_fallback() {
        let root = fixture("enumeration-error");
        let not_a_directory = root.join("power_supply");
        std::fs::write(&not_a_directory, "not a directory").unwrap();
        assert!(matches!(
            charge_types_path_in(&not_a_directory),
            Err(Error::Read { .. })
        ));
        std::fs::remove_dir_all(root).unwrap();
    }
}
