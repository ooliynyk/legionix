//! Desktop notifications via org.freedesktop.Notifications.
//!
//! Best-effort; failure to reach the notification daemon is not fatal.

use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy};

pub fn notify(summary: &str, body: &str) {
    if let Err(e) = try_notify(summary, body) {
        log::warn!("notify {summary:?}: {e}");
    }
}

fn try_notify(summary: &str, body: &str) -> zbus::Result<()> {
    let conn = Connection::session()?;
    let proxy = Proxy::new(
        &conn,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )?;
    let empty_hints: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
        Default::default();
    let empty_actions: Vec<&str> = Vec::new();
    let _reply: u32 = proxy.call(
        "Notify",
        &(
            "legionix",
            0u32,
            "preferences-system-power",
            summary,
            body,
            empty_actions,
            empty_hints,
            -1i32,
        ),
    )?;
    Ok(())
}

pub fn spawn_state_watcher(_weak: slint::Weak<crate::AppWindow>) {
    std::thread::spawn(move || {
        let mut last_profile: Option<String> = None;
        let mut last_ac: Option<bool> = None;
        let mut last_low_batt_at: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let snap = crate::service::snapshot();

            let profile = match legionix_core::profile::ProfileInterface::discover() {
                Ok(iface) => match iface.current() {
                    Ok(p) => Some(p),
                    Err(e) => {
                        log::debug!("state watcher: read profile failed: {e}");
                        None
                    }
                },
                Err(e) => {
                    log::debug!("state watcher: discover profile iface failed: {e}");
                    None
                }
            };
            if profile.is_some() && profile != last_profile {
                if let Some(p) = &profile {
                    notify("legionix", &format!("Profile: {p}"));
                }
                last_profile = profile;
            }
            if let Some(ac) = snap.ac_online
                && last_ac != Some(ac)
            {
                if ac {
                    notify("legionix", "AC connected");
                } else {
                    notify("legionix", "On battery");
                }
                last_ac = Some(ac);
            }
            if let (Some(batt), Some(false)) = (snap.battery_percent, snap.ac_online) {
                let recent = last_low_batt_at
                    .map(|t| t.elapsed() < Duration::from_secs(300))
                    .unwrap_or(false);
                if batt <= 15 && !recent {
                    notify("legionix", &format!("Battery low: {batt}%"));
                    last_low_batt_at = Some(Instant::now());
                }
            }
        }
    });
}
