//! Blocking transport adapter for the Legionix system daemon.
//!
//! This crate deliberately owns only the `dev.legionix.Manager1` D-Bus ABI.
//! It has no sysfs, hardware, policy, localization or UI knowledge; callers
//! decide how to present a typed domain result after decoding it.

use zbus::blocking::{Connection, fdo::DBusProxy};
use zbus::proxy;

#[proxy(
    interface = "dev.legionix.Manager1",
    default_service = "dev.legionix",
    default_path = "/dev/legionix"
)]
pub trait Manager {
    fn status(&self) -> zbus::Result<String>;
    fn telemetry(&self) -> zbus::Result<String>;
    fn set_profile(&self, profile: &str) -> zbus::Result<()>;
    fn apply_profile_state(
        &self,
        profile: &str,
        tunables_json: &str,
        fan_curve: Vec<u8>,
    ) -> zbus::Result<String>;
    fn profile_tunables(&self) -> zbus::Result<String>;
    fn apply_profile_tunables(&self, tunables_json: &str) -> zbus::Result<String>;
    fn set_attribute(&self, name: &str, value: i64) -> zbus::Result<()>;
    fn apply_tunables(&self, tunables_json: &str) -> zbus::Result<String>;
    fn set_battery_conservation(&self, enabled: bool) -> zbus::Result<()>;
    fn set_rapid_charge(&self, enabled: bool) -> zbus::Result<()>;
    fn set_fn_lock(&self, enabled: bool) -> zbus::Result<()>;
    fn set_camera_power(&self, enabled: bool) -> zbus::Result<()>;
    fn set_usb_charging(&self, enabled: bool) -> zbus::Result<()>;
    fn gpu_state(&self, scan_consumers: bool) -> zbus::Result<String>;
    fn detailed_dgpu_consumers(&self) -> zbus::Result<String>;
    fn terminate_dgpu_consumer(&self, identity_json: &str) -> zbus::Result<String>;
    fn terminate_dgpu_consumers(&self, identities_json: &str) -> zbus::Result<String>;
    fn request_gpu_mode(&self, mode: u32) -> zbus::Result<String>;
    fn enable_discrete_graphics(&self) -> zbus::Result<String>;
    fn reconcile_gpu(&self) -> zbus::Result<String>;
    fn reprobe_gpu_devices(&self) -> zbus::Result<String>;
    fn deactivate_dgpu(&self) -> zbus::Result<()>;
    fn unload_nvidia_modules(&self) -> zbus::Result<()>;
    fn load_nvidia_modules(&self) -> zbus::Result<()>;
    fn set_nvidia_boot_blacklisted(&self, enabled: bool) -> zbus::Result<()>;
    fn set_nvidia_framebuffer_boot_vga_only(&self, enabled: bool) -> zbus::Result<()>;
    fn set_fan_curve(&self, levels: Vec<u8>) -> zbus::Result<()>;
}

/// Connect if the daemon owns its well-known name.  This intentionally keeps
/// the legacy `None` contract while callers migrate; a typed transport error
/// surface follows as a separate behavior change.
pub fn connect() -> Option<ManagerProxyBlocking<'static>> {
    let conn = Connection::system().ok()?;
    // Do not probe `Status`: it builds a complete hardware snapshot and would
    // make every caller sample twice.  NameHasOwner is a lightweight bus-daemon
    // lookup.
    let dbus = DBusProxy::new(&conn).ok()?;
    if !dbus.name_has_owner("dev.legionix".try_into().ok()?).ok()? {
        return None;
    }
    ManagerProxyBlocking::new(&conn).ok()
}
