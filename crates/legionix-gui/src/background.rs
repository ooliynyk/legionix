//! xdg-desktop-portal Background integration via `ashpd`.
//!
//! On any DE with xdg-desktop-portal running (GNOME 44+ Quick Settings →
//! Background Apps, Plasma 6+, etc.) advertising a status registers us as
//! a background app so users can Quit us from the panel. Fully cross-DE —
//! `ashpd` returns Err on hosts without a portal, which we log and ignore.

use ashpd::desktop::background::{BackgroundProxy, SetStatusOptions};
use async_io::block_on;
use zbus::blocking::{Connection, fdo::DBusProxy};

const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";

/// True when the xdg-desktop-portal is reachable on the session bus.
/// Callers use this to decide whether closing the window should hide
/// (reachable from the panel) or quit.
pub fn available() -> bool {
    (|| -> zbus::Result<bool> {
        let conn = Connection::session()?;
        let dbus = DBusProxy::new(&conn)?;
        Ok(dbus.name_has_owner(PORTAL_BUS.try_into()?)?)
    })()
    .unwrap_or(false)
}

/// Fire-and-forget: register our background status via `ashpd`. The
/// portal correlates the caller to a `.desktop` entry via its app-id,
/// so the app appears in Quick Settings → Background Apps with our
/// icon + name + Quit action.
pub fn advertise(message: &str) {
    let owned = message.to_string();
    let result: ashpd::Result<()> = block_on(async move {
        let proxy = BackgroundProxy::new().await?;
        proxy
            .set_status(SetStatusOptions::default().set_message(&owned))
            .await?;
        Ok(())
    });
    match result {
        Ok(()) => log::info!("background portal: set_status ok"),
        Err(e) => log::debug!("background portal: set_status failed: {e}"),
    }
}
