//! Thin blocking client for the legionixd system service. Write operations
//! prefer the daemon (polkit handles authorization — no sudo needed); callers
//! fall back to direct sysfs access when the daemon is not running.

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
}

/// Connect to legionixd if it is up; `None` means "fall back to sysfs".
pub fn connect() -> Option<ManagerProxyBlocking<'static>> {
    let conn = Connection::system().ok()?;
    let proxy = ManagerProxyBlocking::new(&conn).ok()?;
    // Cheap liveness probe: a read call that the daemon always answers.
    proxy.status().ok()?;
    Some(proxy)
}
