//! Desktop notifications via `notify-rust` (xdg spec, DE-agnostic).
//!
//! Wraps `org.freedesktop.Notifications` cleanly across GNOME/KDE/XFCE/etc.
//! Best-effort — failures are logged but never propagated so the sensor
//! loop that produced the notification never blocks.

use std::os::fd::AsRawFd;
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
    let store = legionix_core::preset::Store::load().ok();
    profile_notice_from_store(profile, store.as_ref())
}

fn profile_notice_from_store(
    profile: String,
    store: Option<&legionix_core::preset::Store>,
) -> ProfileNotice {
    let preset = if legionix_core::profile::allows_attribute_writes(&profile) {
        store
            // `Store::active()` is the firmware-reconciled preset, not the
            // user's configured/desired selection.  Notifications must not
            // turn a matching AC/battery automation target into a claim that
            // the preset was actually applied.
            .and_then(|store| store.active().map(|preset| preset.name.clone()))
            .filter(|name| !name.is_empty())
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
        let monitor = udev::MonitorBuilder::new()
            .and_then(|monitor| monitor.match_subsystem("power_supply"))
            .and_then(|monitor| monitor.match_subsystem("platform-profile"))
            .and_then(udev::MonitorBuilder::listen);
        let Ok(monitor) = monitor else {
            log::warn!("state watcher: could not subscribe to kernel power events");
            return;
        };
        let monitor_fd = monitor.as_raw_fd();
        let mut first_sample = true;
        let mut last_profile: Option<ProfileNotice> = None;
        let mut last_ac: Option<bool> = None;
        let mut last_low_batt_at: Option<Instant> = None;
        let mut pending_preset_reconciliation: Option<Instant> = None;
        loop {
            let timeout_ms = if first_sample {
                0
            } else {
                pending_preset_reconciliation
                    .map(|deadline| {
                        deadline
                            .saturating_duration_since(Instant::now())
                            .as_millis()
                            .min(i32::MAX as u128) as i32
                    })
                    .unwrap_or(-1)
            };
            let mut pollfd = libc::pollfd {
                fd: monitor_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let poll_result = unsafe { libc::poll(&mut pollfd, 1, timeout_ms) };
            if poll_result < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                log::warn!("state watcher: kernel event wait failed");
                break;
            }
            if poll_result > 0 {
                // Drain all coalesced power/profile events before one state read.
                monitor.iter().for_each(|_| {});
            } else if !first_sample {
                // A timeout is only used for the one scheduled firmware retry.
                if pending_preset_reconciliation.is_none() {
                    continue;
                }
            }
            let initial_sample = first_sample;
            first_sample = false;
            let snap = crate::service::snapshot();
            let lang = crate::i18n::effective_lang();

            let profile = match crate::service::platform_profile_snapshot() {
                Ok(profile_state) => {
                    let profile = profile_state.active;
                    Some(profile_notice(profile))
                }
                Err(error) => {
                    log::debug!(
                        "state watcher: typed platform-profile state unavailable; preserving prior state: {error}"
                    );
                    None
                }
            };
            use legionix_core::t;
            let profile_changed = profile.is_some() && profile != last_profile;
            let ac_changed = snap.ac_online.is_some() && snap.ac_online != last_ac;
            if profile_changed || (ac_changed && last_ac.is_some()) {
                // One immediate read updates the UI; one retry below catches
                // firmware that finishes applying the profile asynchronously.
                if weak
                    .upgrade_in_event_loop(|app| {
                        crate::service::refresh_effective_preset(&app);
                    })
                    .is_err()
                {
                    break;
                }
                pending_preset_reconciliation = Some(Instant::now() + Duration::from_secs(30));
            }
            if pending_preset_reconciliation.is_some_and(|deadline| Instant::now() >= deadline) {
                if weak
                    .upgrade_in_event_loop(|app| {
                        crate::service::refresh_effective_preset(&app);
                    })
                    .is_err()
                {
                    break;
                }
                pending_preset_reconciliation = None;
            }

            if profile_changed {
                // The first read establishes the baseline; reporting it as a
                // change made every GUI launch flash a notification even
                // though no profile transition happened.
                if !initial_sample && let Some(notice) = &profile {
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
                    notify("legionix", &t!(key, locale = lang.code()));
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
                    &t!("notification.battery_low", locale = lang.code(), pct = pct),
                );
                last_low_batt_at = Some(Instant::now());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{ProfileNotice, profile_notice_body, profile_notice_from_store};
    use legionix_core::i18n::Lang;
    use legionix_core::preset::{Preset, Store};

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

    #[test]
    fn profile_notice_never_labels_a_configured_but_unverified_preset_as_active() {
        let gaming = Preset {
            name: "Gaming".into(),
            attrs: BTreeMap::new(),
            fan_table: None,
            fan_full_speed: None,
            tray_color: None,
        };
        let desired_but_unverified = Store {
            active: Some("Gaming".into()),
            effective_active: None,
            presets: vec![gaming.clone()],
        };
        assert_eq!(
            profile_notice_from_store("custom".into(), Some(&desired_but_unverified)),
            ProfileNotice {
                profile: "custom".into(),
                preset: String::new(),
            }
        );

        let verified = Store {
            effective_active: Some("Gaming".into()),
            ..desired_but_unverified
        };
        assert_eq!(
            profile_notice_from_store("custom".into(), Some(&verified)),
            ProfileNotice {
                profile: "custom".into(),
                preset: "Gaming".into(),
            }
        );
    }
}
