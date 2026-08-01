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
    /// Exact kernel driver override. `Some("")` means no override; `None`
    /// means unreadable and is never eligible for recovery probing.
    pub driver_override: Option<String>,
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

    /// Kernel represents no override as either empty or `(null)` depending on
    /// version. Any real non-NVIDIA value is foreign intent.
    pub fn allows_nvidia_probe(&self) -> bool {
        self.driver_override
            .as_deref()
            .is_some_and(|value| matches!(value, "" | "(null)" | "nvidia"))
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
            driver_override: read_optional(&path.join("driver_override"))?,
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
    let nvidia: Vec<_> = display_functions()?
        .into_iter()
        .filter(DisplayFunction::is_nvidia)
        .collect();
    let [function] = nvidia.as_slice() else {
        return Err(std::io::Error::other(
            "exactly one enumerated NVIDIA display function is required",
        ));
    };
    match function.driver.as_ref() {
        Some(Some(driver)) if driver == "nvidia" => {
            return Ok("the discrete GPU is already bound to nvidia".into());
        }
        Some(Some(_)) => {
            return Err(std::io::Error::other(
                "the discrete GPU has a foreign driver binding",
            ));
        }
        None => {
            return Err(std::io::Error::other(
                "the discrete GPU binding is unreadable",
            ));
        }
        Some(None) => {}
    }
    probe_nvidia(&function.address)?;
    Ok(format!(
        "probed {} and bound it to nvidia",
        function.address
    ))
}

/// Probe one exact, already enumerated NVIDIA display function. Foreign
/// bindings and driver overrides are immutable administrator intent.
pub fn probe_nvidia(address: &str) -> std::io::Result<()> {
    let before: Vec<_> = display_functions()?
        .into_iter()
        .filter(|function| function.is_nvidia() && function.address == address)
        .collect();
    let [function] = before.as_slice() else {
        return Err(std::io::Error::other(
            "exactly one matching NVIDIA display function is required",
        ));
    };
    if function.driver != Some(None) {
        return Err(std::io::Error::other(
            "NVIDIA display function is not proved unbound",
        ));
    }
    if !function.allows_nvidia_probe() {
        return Err(std::io::Error::other(
            "NVIDIA display function has a foreign or unreadable driver override",
        ));
    }
    // Bind through NVIDIA's exact driver endpoint. Generic `drivers_probe`
    // may select a foreign registered driver (for example vfio-pci dynamic
    // IDs) before userspace can verify the result.
    std::fs::write("/sys/bus/pci/drivers/nvidia/bind", address.as_bytes())?;
    for _ in 0..8 {
        std::thread::sleep(std::time::Duration::from_millis(125));
        let after = display_functions()?
            .into_iter()
            .find(|candidate| candidate.is_nvidia() && candidate.address == address);
        match after
            .as_ref()
            .and_then(|candidate| candidate.driver.as_ref())
        {
            Some(Some(driver)) if driver == "nvidia" => return Ok(()),
            Some(Some(_)) => {
                return Err(std::io::Error::other(
                    "NVIDIA display function bound to a foreign driver",
                ));
            }
            _ => {}
        }
    }
    Err(std::io::Error::other(
        "NVIDIA display function did not bind to nvidia",
    ))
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
            driver_override: Some(String::new()),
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

    #[test]
    fn only_no_override_or_nvidia_is_probe_eligible() {
        let function = |driver_override: Option<&str>| DisplayFunction {
            address: "0000:01:00.0".into(),
            vendor_id: VENDOR_NVIDIA,
            driver: Some(None),
            driver_override: driver_override.map(str::to_string),
            power_state: None,
            runtime_status: None,
            boot_vga: false,
        };
        assert!(function(Some("")).allows_nvidia_probe());
        assert!(function(Some("(null)")).allows_nvidia_probe());
        assert!(function(Some("nvidia")).allows_nvidia_probe());
        assert!(!function(Some("vfio-pci")).allows_nvidia_probe());
        assert!(!function(None).allows_nvidia_probe());
    }
}
