//! Blocking client for the legionixd system service. Callers prefer the daemon
//! for writes (polkit authorizes an active session without passwords) and fall
//! back to direct sysfs access when it is not running.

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
    fn reconcile_gpu(&self) -> zbus::Result<String>;
    fn reprobe_gpu_devices(&self) -> zbus::Result<String>;
    fn deactivate_dgpu(&self) -> zbus::Result<()>;
    fn unload_nvidia_modules(&self) -> zbus::Result<()>;
    fn load_nvidia_modules(&self) -> zbus::Result<()>;
    fn set_nvidia_boot_blacklisted(&self, enabled: bool) -> zbus::Result<()>;
    fn set_nvidia_framebuffer_boot_vga_only(&self, enabled: bool) -> zbus::Result<()>;
    fn set_fan_curve(&self, levels: Vec<u8>) -> zbus::Result<()>;
}

/// Connect to legionixd if it is up; `None` means "fall back to sysfs".
pub fn connect() -> Option<ManagerProxyBlocking<'static>> {
    let conn = Connection::system().ok()?;
    // Preserve `None == service absent` without probing Manager.Status: Status
    // builds a complete hardware snapshot and made every GUI refresh sample
    // twice. NameHasOwner is a lightweight bus-daemon lookup.
    let dbus = DBusProxy::new(&conn).ok()?;
    if !dbus.name_has_owner("dev.legionix".try_into().ok()?).ok()? {
        return None;
    }
    ManagerProxyBlocking::new(&conn).ok()
}
