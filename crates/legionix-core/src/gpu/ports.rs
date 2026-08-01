//! Ports the domain depends on. Adapters in `legionix-hal` implement them;
//! tests implement them in memory.
//!
//! Every fallible read returns the adapter's own error text. A port never
//! converts "could not read" into a value, so the domain can distinguish
//! absence from ignorance.

use super::mode::GpuMode;
use super::model::{
    ConsumerFactScan, DiscreteDriverBinding, DisplayOutput, GpuConsumer, GpuDevice, ModeExpectation,
};

pub type PortResult<T> = Result<T, String>;

/// Firmware working-mode policy.
pub trait FirmwareModePort {
    /// False when the platform bridge is absent; the rest of the port must
    /// then not be called.
    fn available(&self) -> bool;
    fn supported_modes(&self) -> PortResult<Vec<GpuMode>>;
    fn active_mode(&self) -> PortResult<GpuMode>;
    /// Write and verify. Firmware owns acceptance: an error here is the
    /// firmware's verdict and is reported verbatim.
    fn write_mode(&self, mode: GpuMode) -> PortResult<()>;
    /// Whether the capability-gated dGPU deactivation hint is exposed.
    fn deactivation_supported(&self) -> bool;
    /// Ask firmware to power the discrete GPU down when nothing uses it.
    fn deactivate_discrete(&self) -> PortResult<()>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscreteRecoveryDevice {
    pub address: String,
    pub binding: DiscreteDriverBinding,
    pub nvidia_drm_available: bool,
    pub probe_eligible: bool,
}

/// Display-class PCI functions.
pub trait DevicePort {
    fn devices(&self) -> PortResult<Vec<GpuDevice>>;
    /// Exactly one NVIDIA display function coupled to its DRM card. Multiple
    /// functions are ambiguous and return an error.
    fn discrete_recovery_device(&self) -> PortResult<Option<DiscreteRecoveryDevice>>;
    /// Probe only this already-observed eligible NVIDIA BDF.
    fn probe_discrete(&self, address: &str) -> PortResult<()>;
    /// Ask the kernel to re-probe the bus so a powered-up function can bind
    /// its driver again. Additive only: never unbinds anything.
    fn reprobe(&self) -> PortResult<String>;
}

/// DRM connectors and their owning GPU.
pub trait DisplayPort {
    fn outputs(&self) -> PortResult<Vec<DisplayOutput>>;
}

/// Vendor kernel modules for the discrete GPU.
pub trait DriverPort {
    fn loaded_modules(&self) -> PortResult<Vec<String>>;
    fn blocked_at_boot(&self) -> PortResult<bool>;
    fn managed_blocked_at_boot(&self) -> PortResult<bool>;
    fn foreign_blocked_at_boot(&self) -> PortResult<bool>;
    fn load(&self) -> PortResult<()>;
    fn unload(&self) -> PortResult<()>;
    fn set_blocked_at_boot(&self, blocked: bool) -> PortResult<()>;
    /// Whether the product-owned NVIDIA framebuffer override is installed.
    fn nvidia_framebuffer_disabled(&self) -> PortResult<bool> {
        Ok(false)
    }
    /// Install/remove the product-owned override and prepare the next initramfs.
    fn set_nvidia_framebuffer_disabled(&self, _disabled: bool) -> PortResult<()> {
        Err("NVIDIA framebuffer policy is unavailable".into())
    }
}

/// Processes holding the discrete GPU open.
///
/// Read-only mechanical inventory. Any process-control layer must perform a
/// fresh scan and independently authorize and verify the stable identity.
pub trait ConsumerPort {
    fn consumers(&self) -> PortResult<Vec<GpuConsumer>>;

    fn consumer_facts(&self) -> PortResult<ConsumerFactScan> {
        Err("detailed dGPU consumer inventory is unavailable".into())
    }
}

/// Removal of display-routing files earlier versions of this product
/// installed. It never touches configuration written by anyone else.
pub trait HygienePort {
    /// Returns one description per performed removal, plus the first failure
    /// if some target could not be removed.
    fn purge_managed_files(&self) -> (Vec<String>, Option<String>);
}

/// The requested-mode record that survives a restart.
pub trait ExpectationStore {
    fn load(&self) -> PortResult<Option<ModeExpectation>>;
    fn save(&self, expectation: &ModeExpectation) -> PortResult<()>;
    fn clear(&self) -> PortResult<()>;
    /// Identifier of the running boot, used to tell "restart happened" from
    /// "still the same session".
    fn current_boot_id(&self) -> PortResult<String>;
}
