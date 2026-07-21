//! GNOME "Background Apps" integration via `org.freedesktop.portal.Background`.
//!
//! On GNOME 44+ apps that register a background status appear under
//! Quick Settings → Background Apps — the native replacement for the
//! traditional system tray. Setting a status advertises us as an active
//! background app; the portal correlates the calling process to a
//! `.desktop` entry via its app-id so users can Quit us from the panel.

use std::collections::HashMap;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::Value;

/// Advertise a background status to the desktop portal. `message` is a
/// short user-facing string ("Monitoring firmware", "Custom profile
/// active", …). Best-effort: returns Err if the portal isn't reachable,
/// which is normal on KDE or minimal DEs.
pub fn set_status(message: &str) -> zbus::Result<()> {
    let conn = Connection::session()?;
    let proxy = Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Background",
    )?;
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
