//! Desktop notifications via `notify-rust` (xdg spec, DE-agnostic).
//!
//! Wraps `org.freedesktop.Notifications` cleanly across GNOME/KDE/XFCE/etc.
//! Best-effort — failures are logged but never propagated so the sensor
//! loop that produced the notification never blocks.

use std::time::{Duration, Instant};

use legionix_core::i18n::Lang;
use notify_rust::Notification;

#[derive(Debug, PartialEq, Eq)]
struct ProfileNotice {
    profile: String,
    preset: String,
}

fn translated_profile(name: &str, lang: Lang) -> String {
    use legionix_core::t;
    let key = format!("profile.{name}");
    let translated = t!(&key, locale = lang.code());
    if translated == key {
        name.to_owned()
    } else {
        translated.into_owned()
    }
}

fn profile_notice(profile: String) -> ProfileNotice {
    let preset = if legionix_core::profile::allows_attribute_writes(&profile) {
        legionix_core::preset::Store::load()
            .ok()
            .and_then(|store| store.active().map(|preset| preset.name.clone()))
            .unwrap_or_default()
    } else {
        String::new()
    };
    ProfileNotice { profile, preset }
}

fn profile_notice_body(notice: &ProfileNotice, lang: Lang) -> String {
    use legionix_core::t;
    let profile = translated_profile(&notice.profile, lang);
    if notice.preset.is_empty() {
        t!(
            "notification.profile_changed",
            locale = lang.code(),
            name = profile
        )
        .into_owned()
    } else {
        t!(
            "notification.profile_preset_changed",
            locale = lang.code(),
            profile = profile,
            preset = notice.preset.as_str()
        )
        .into_owned()
    }
}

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

pub fn spawn_state_watcher(weak: slint::Weak<crate::AppWindow>) {
    std::thread::spawn(move || {
        let mut last_profile: Option<ProfileNotice> = None;
        let mut last_ac: Option<bool> = None;
        let mut last_low_batt_at: Option<Instant> = None;
        let mut preset_reconciliation_tick = 0u8;
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let snap = crate::service::snapshot();
            let lang = crate::i18n::effective_lang();

            if preset_reconciliation_tick == 0 {
                let weak = weak.clone();
                if weak
                    .upgrade_in_event_loop(|app| {
                        crate::service::refresh_effective_preset(&app);
                    })
                    .is_err()
                {
                    break;
                }
            }
            preset_reconciliation_tick = (preset_reconciliation_tick + 1) % 6;

            let profile = match legionix_core::profile::ProfileInterface::discover() {
                Ok(iface) => match iface.current() {
                    Ok(profile) => Some(profile_notice(profile)),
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
                if let Some(notice) = &profile {
                    notify("legionix", &profile_notice_body(notice, lang));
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
                    notify("legionix", &t!(key));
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
                notify("legionix", &t!("notification.battery_low", pct = pct));
                last_low_batt_at = Some(Instant::now());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{ProfileNotice, profile_notice_body};
    use legionix_core::i18n::Lang;

    #[test]
    fn profile_notifications_translate_profile_and_include_custom_preset() {
        let custom = ProfileNotice {
            profile: "custom".into(),
            preset: "Gaming".into(),
        };
        assert_eq!(
            profile_notice_body(&custom, Lang::En),
            "Profile: Custom\nPreset: Gaming"
        );
        assert_eq!(
            profile_notice_body(&custom, Lang::Uk),
            "Профіль: Користувацький\nПресет: Gaming"
        );

        let balanced = ProfileNotice {
            profile: "balanced".into(),
            preset: String::new(),
        };
        assert_eq!(
            profile_notice_body(&balanced, Lang::Uk),
            "Профіль: Збалансований"
        );
    }
}
