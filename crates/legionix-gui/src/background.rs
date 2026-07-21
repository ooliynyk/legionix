//! GNOME "Background Apps" integration via `org.freedesktop.portal.Background`.
//!
//! On GNOME 44+ apps that register a background status appear under
//! Quick Settings → Background Apps — the native replacement for the
//! traditional system tray. Setting a status advertises us as an active
//! background app; the portal correlates the calling process to a
//! `.desktop` entry via its app-id so users can Quit us from the panel.

use std::collections::HashMap;

use zbus::blocking::{Connection, Proxy, fdo::DBusProxy};
use zbus::zvariant::Value;

const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const BACKGROUND_IFACE: &str = "org.freedesktop.portal.Background";

/// True when the xdg background portal is reachable on the session bus.
/// Present on GNOME 44+ and KDE Plasma 6+, absent on minimal WMs and older
/// DEs. Callers use this to decide whether closing the window should hide
/// (reachable from the panel) or quit (no way back).
pub fn available() -> bool {
    (|| -> zbus::Result<bool> {
        let conn = Connection::session()?;
        let dbus = DBusProxy::new(&conn)?;
        Ok(dbus.name_has_owner(PORTAL_BUS.try_into()?)?)
    })()
    .unwrap_or(false)
}

/// Advertise a background status to the desktop portal. `message` is a
/// short user-facing string ("Monitoring firmware", "Custom profile
/// active", …). Best-effort: returns Err if the portal isn't reachable.
pub fn set_status(message: &str) -> zbus::Result<()> {
    let conn = Connection::session()?;
    let proxy = Proxy::new(&conn, PORTAL_BUS, PORTAL_PATH, BACKGROUND_IFACE)?;
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("message", Value::from(message));
    proxy.call::<_, _, ()>("SetStatus", &(options,))
}

/// Fire-and-forget wrapper: log the outcome but don't propagate.
pub fn advertise(message: &str) {
    match set_status(message) {
        Ok(()) => log::info!("background portal: SetStatus({message:?}) ok"),
        Err(e) => log::debug!("background portal: SetStatus failed: {e}"),
    }
}
