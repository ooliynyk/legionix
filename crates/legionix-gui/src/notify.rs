//! Desktop notifications via `notify-rust` (xdg spec, DE-agnostic).
//!
//! Wraps `org.freedesktop.Notifications` cleanly across GNOME/KDE/XFCE/etc.
//! Best-effort — failures are logged but never propagated so the sensor
//! loop that produced the notification never blocks.

use std::time::{Duration, Instant};

use notify_rust::Notification;

pub fn notify(summary: &str, body: &str) {
    let result = Notification::new()
        .appname("legionix")
        .summary(summary)
        .body(body)
        .icon("legionix")
        .timeout(notify_rust::Timeout::Default)
        .show();
    if let Err(e) = result {
        log::warn!("notify {summary:?}: {e}");
    }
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
            use legionix_core::t;
            if profile.is_some() && profile != last_profile {
                if let Some(p) = &profile {
                    notify(
                        "legionix",
                        &t!("notification.profile_changed", name = p).into_owned(),
                    );
                }
                last_profile = profile;
            }
            if let Some(ac) = snap.ac_online
                && last_ac != Some(ac)
            {
                if last_ac.is_some() {
                    let key = if ac {
                        "notification.ac_connected"
                    } else {
                        "notification.ac_disconnected"
                    };
                    notify("legionix", &t!(key).into_owned());
                }
                last_ac = Some(ac);
            }
            if let Some(pct) = snap.battery_percent
                && snap.ac_online == Some(false)
                && pct <= 15
                && last_low_batt_at
                    .map(|t| t.elapsed() > Duration::from_secs(600))
                    .unwrap_or(true)
            {
                notify(
                    "legionix",
                    &t!("notification.battery_low", pct = pct).into_owned(),
                );
                last_low_batt_at = Some(Instant::now());
            }
        }
    });
}
