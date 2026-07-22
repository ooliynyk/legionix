//! Blocking client for the legionixd system service. Callers prefer the daemon
//! for writes (polkit authorizes an active session without passwords) and fall
//! back to direct sysfs access when it is not running.

use zbus::blocking::Connection;
use zbus::proxy;

#[proxy(
    interface = "dev.legionix.Manager1",
    default_service = "dev.legionix",
    default_path = "/dev/legionix"
)]
pub trait Manager {
    fn status(&self) -> zbus::Result<String>;
    fn set_profile(&self, profile: &str) -> zbus::Result<()>;
    fn set_attribute(&self, name: &str, value: i64) -> zbus::Result<()>;
    fn apply_tunables(&self, tunables_json: &str) -> zbus::Result<String>;
    fn set_battery_conservation(&self, enabled: bool) -> zbus::Result<()>;
    fn set_rapid_charge(&self, enabled: bool) -> zbus::Result<()>;
    fn set_fn_lock(&self, enabled: bool) -> zbus::Result<()>;
    fn set_camera_power(&self, enabled: bool) -> zbus::Result<()>;
    fn set_gpu_mode(&self, mode: u32) -> zbus::Result<()>;
    fn deactivate_dgpu(&self) -> zbus::Result<()>;
    fn set_xorg_igpu_primary(&self, enabled: bool) -> zbus::Result<()>;
    fn kill_dgpu_consumers(&self) -> zbus::Result<Vec<u32>>;
    fn restart_dgpu_consumers_on_igpu(&self) -> zbus::Result<Vec<u32>>;
    fn unload_nvidia_modules(&self) -> zbus::Result<()>;
    fn load_nvidia_modules(&self) -> zbus::Result<()>;
    fn set_nvidia_boot_blacklisted(&self, enabled: bool) -> zbus::Result<()>;
    fn set_fan_curve(&self, levels: Vec<u8>) -> zbus::Result<()>;
}

/// Connect to legionixd if it is up; `None` means "fall back to sysfs".
pub fn connect() -> Option<ManagerProxyBlocking<'static>> {
    let conn = Connection::system().ok()?;
    let proxy = ManagerProxyBlocking::new(&conn).ok()?;
    // Cheap liveness probe: a read call that the daemon always answers.
    proxy.status().ok()?;
    Some(proxy)
}
