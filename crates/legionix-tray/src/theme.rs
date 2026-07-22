//! Query current desktop color scheme via xdg-desktop-portal so the tray
//! icon adapts (dark strokes on light panels, light strokes on dark panels).
//! Best-effort — returns 0 (dark) when the portal is absent.

use std::sync::mpsc;
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};

const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

/// 0 = dark, 1 = light. Blocks up to 500ms to keep tray startup snappy.
pub fn current_scheme() -> i32 {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(portal_scheme());
    });
    rx.recv_timeout(Duration::from_millis(500))
        .ok()
        .flatten()
        .unwrap_or(0)
}

fn portal_scheme() -> Option<i32> {
    let conn = Connection::session().ok()?;
    let proxy = Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .ok()?;
    let variant: zbus::zvariant::OwnedValue = proxy.call("Read", &(NAMESPACE, KEY)).ok()?;
    let inner: zbus::zvariant::Value = variant.try_clone().ok()?.into();
    let raw = match inner {
        zbus::zvariant::Value::Value(boxed) => *boxed,
        other => other,
    };
    let n: u32 = raw.try_into().ok()?;
    Some(match n {
        2 => 1, // prefer-light
        _ => 0, // prefer-dark or no-preference
    })
}
