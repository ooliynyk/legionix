//! Display-class PCI functions: identity, driver binding and power state.
//!
//! Reads only what sysfs states. "Could not read" is an error, never a value:
//! the domain must be able to tell an absent driver from an unreadable one.

use std::path::Path;

const PCI_DEVICES: &str = "/sys/bus/pci/devices";

/// Vendor IDs whose display functions this product reasons about.
const VENDOR_NVIDIA: u32 = 0x10de;
const VENDOR_AMD: u32 = 0x1002;
const VENDOR_INTEL: u32 = 0x8086;

/// One display-class function on the bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayFunction {
    pub address: String,
    pub vendor_id: u32,
    /// Bound kernel driver. `Some(None)` is a proven absence of a driver;
    /// `None` means the binding could not be determined at all.
    pub driver: Option<Option<String>>,
    /// `power_state` attribute, for example `D0` or `D3cold`.
    pub power_state: Option<String>,
    /// `power/runtime_status`, for example `active` or `suspended`.
    pub runtime_status: Option<String>,
    /// Firmware selected this function as the boot display owner. Compositors
    /// natively derive their primary GPU from this.
    pub boot_vga: bool,
}

impl DisplayFunction {
    pub fn vendor_name(&self) -> &'static str {
        match self.vendor_id {
            VENDOR_NVIDIA => "NVIDIA",
            VENDOR_AMD => "AMD",
            VENDOR_INTEL => "Intel",
            _ => "Unknown",
        }
    }

    pub fn is_nvidia(&self) -> bool {
        self.vendor_id == VENDOR_NVIDIA
    }
}

/// VGA (`0x0300`) and 3D (`0x0302`) controllers only. This deliberately
/// excludes the audio function that shares an NVIDIA card's PCI slot.
fn is_display_class(class: u32) -> bool {
    matches!(class & 0xffff00, 0x030000 | 0x030200)
}

fn read_hex(path: &Path) -> std::io::Result<u32> {
    let raw = std::fs::read_to_string(path)?;
    let text = raw.trim();
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u32::from_str_radix(digits, 16)
        .map_err(|error| std::io::Error::other(format!("{}: {error}", path.display())))
}

fn read_optional(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(value) => Ok(Some(value.trim().to_string())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Bound driver of a device directory.
///
/// `Ok(None)` means the kernel reports no driver; an unreadable link is an
/// error, never "no driver". The domain must be able to tell those apart
/// before it removes anything.
pub fn driver_of(device: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_link(device.join("driver")) {
        Ok(path) => Ok(path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Every display-class function, ordered by PCI address for stable output.
pub fn display_functions() -> std::io::Result<Vec<DisplayFunction>> {
    let mut functions = Vec::new();
    for entry in std::fs::read_dir(PCI_DEVICES)? {
        let entry = entry?;
        let path = entry.path();
        let class = read_hex(&path.join("class"))?;
        if !is_display_class(class) {
            continue;
        }
        let vendor_id = read_hex(&path.join("vendor"))?;
        functions.push(DisplayFunction {
            address: entry.file_name().to_string_lossy().into_owned(),
            vendor_id,
            // Report an unreadable binding as unknown instead of failing the
            // whole enumeration: the rest of the evidence is still useful.
            driver: driver_of(&path)
                .inspect_err(|error| {
                    log::warn!(
                        "pci: driver binding unreadable for {}: {error}",
                        path.display()
                    )
                })
                .ok(),
            power_state: read_optional(&path.join("power_state"))?,
            runtime_status: read_optional(&path.join("power/runtime_status"))?,
            boot_vga: read_optional(&path.join("boot_vga"))?.as_deref() == Some("1"),
        });
    }
    functions.sort_by(|left, right| left.address.cmp(&right.address));
    Ok(functions)
}

/// Ask the kernel to rescan the bus and probe a driver for the discrete
/// display function when it has none.
///
/// Purely additive: it never unbinds anything, so it cannot take a working
/// display away. Firmware powers the discrete GPU back up when leaving
/// iGPU-only without triggering a re-probe, which is what this repairs. Only
/// NVIDIA functions are probed — another card left deliberately unbound (VFIO
/// passthrough, for instance) is not ours to touch, and its staying unbound
/// must not be reported as our failure.
pub fn reprobe() -> std::io::Result<String> {
    std::fs::write("/sys/bus/pci/rescan", "1")?;
    let unbound: Vec<String> = display_functions()?
        .into_iter()
        .filter(|function| function.is_nvidia() && function.driver == Some(None))
        .map(|function| function.address)
        .collect();
    if unbound.is_empty() {
        return Ok("the discrete GPU already has a driver".to_string());
    }
    let mut probed = Vec::new();
    for address in &unbound {
        std::fs::write("/sys/bus/pci/drivers_probe", address.as_bytes())?;
        probed.push(address.clone());
    }
    // Driver binding is asynchronous; report what the kernel settled on.
    for _ in 0..8 {
        std::thread::sleep(std::time::Duration::from_millis(125));
        let still_unbound: Vec<String> = display_functions()?
            .into_iter()
            .filter(|function| probed.contains(&function.address) && function.driver == Some(None))
            .map(|function| function.address)
            .collect();
        if still_unbound.is_empty() {
            return Ok(format!("probed {} and all bound", probed.join(", ")));
        }
    }
    Err(std::io::Error::other(format!(
        "probed {} but they remain driverless",
        probed.join(", ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_vga_and_3d_controllers_are_display_class() {
        assert!(is_display_class(0x030000));
        assert!(is_display_class(0x030200));
        // NVIDIA HDA audio function on the same card.
        assert!(!is_display_class(0x040300));
        assert!(!is_display_class(0x010802));
    }

    #[test]
    fn vendor_names_cover_the_switchable_families() {
        let function = |vendor_id| DisplayFunction {
            address: "0000:01:00.0".into(),
            vendor_id,
            driver: Some(None),
            power_state: None,
            runtime_status: None,
            boot_vga: false,
        };
        assert_eq!(function(VENDOR_NVIDIA).vendor_name(), "NVIDIA");
        assert_eq!(function(VENDOR_AMD).vendor_name(), "AMD");
        assert_eq!(function(VENDOR_INTEL).vendor_name(), "Intel");
        assert_eq!(function(0x1234).vendor_name(), "Unknown");
        assert!(function(VENDOR_NVIDIA).is_nvidia());
        assert!(!function(VENDOR_AMD).is_nvidia());
    }
}
