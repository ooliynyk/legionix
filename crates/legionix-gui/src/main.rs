//! legionix-gui — desktop app (Slint window + StatusNotifierItem tray).
//! Reads state directly from sysfs; all writes go through legionixd (polkit).

mod autostart;
mod gui_config;
mod segdigits;
mod single_instance;
mod strings;
mod tray;

use std::collections::BTreeMap;
use std::time::Duration;

use slint::{Model, ModelRc, SharedString, VecModel};

use legionix_core::{client, i18n, labels, preset, profile::ProfileInterface, sensors, system};

use gui_config::GuiConfig;

slint::include_modules!();

fn fmt(v: Option<i64>) -> SharedString {
    v.map(|x| x.to_string())
        .unwrap_or_else(|| "—".into())
        .into()
}

/// Language honoring the user's override, falling back to the system locale.
fn effective_lang() -> i18n::Lang {
    match GuiConfig::load().language.as_str() {
        "uk" => i18n::Lang::Uk,
        "en" => i18n::Lang::En,
        _ => i18n::detect(),
    }
}

fn refresh_text(app: &AppWindow) {
    app.set_t(strings::ui_text(effective_lang()));
}

/// Whether a StatusNotifierItem host is present (KDE natively; GNOME only with
/// the AppIndicator extension). When absent, closing the window must quit —
/// otherwise it would vanish with no tray icon to bring it back.
fn has_tray_host() -> bool {
    use zbus::blocking::{fdo::DBusProxy, Connection};
    (|| -> zbus::Result<bool> {
        let conn = Connection::session()?;
        let dbus = DBusProxy::new(&conn)?;
        Ok(dbus.name_has_owner("org.kde.StatusNotifierWatcher".try_into()?)?)
    })()
    .unwrap_or(false)
}

/// Snapshot preferring the daemon (root — reads true EC fan RPM), falling back
/// to a local read (fan speed limited by the yogafan floor).
pub fn snapshot() -> sensors::Snapshot {
    if let Some(proxy) = client::connect() {
        if let Ok(json) = proxy.status() {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) {
                if let Some(s) = v.get("sensors") {
                    if let Ok(snap) = serde_json::from_value(s.clone()) {
                        return snap;
                    }
                }
            }
        }
    }
    sensors::snapshot().unwrap_or_default()
}

fn refresh_sensors(app: &AppWindow) {
    {
        let snap = snapshot();
        app.set_cpu_temp(fmt(snap.cpu_temp_c));
        app.set_gpu_temp(fmt(snap.gpu_temp_c));
        app.set_nvme_temp(fmt(snap.nvme_temp_c));
        app.set_fan1(fmt(snap.fan1_rpm));
        app.set_fan2(fmt(snap.fan2_rpm));
        app.set_battery(fmt(snap.battery_percent));
        app.set_ac_state(match snap.ac_online {
            Some(true) => "AC".into(),
            Some(false) => "BAT".into(),
            None => "—".into(),
        });
        app.set_conservation(snap.battery_conservation.unwrap_or(false));
    }
    if let Ok(iface) = ProfileInterface::discover() {
        if let Ok(current) = iface.current() {
            app.set_profile(current.into());
        }
        let choices: Vec<SharedString> = iface.choices.iter().map(|c| c.as_str().into()).collect();
        app.set_choices(ModelRc::new(VecModel::from(choices)));
    }
}

fn load_attrs(app: &AppWindow) {
    let lang = effective_lang();
    let rows: Vec<AttrRow> = legionix_core::attributes::list()
        .unwrap_or_default()
        .into_iter()
        .map(|a| {
            let (title, desc, unit) = match labels::label(&a.name) {
                Some(l) => (
                    l.title(lang).to_string(),
                    l.desc(lang).to_string(),
                    l.unit.to_string(),
                ),
                None => (a.display_name.clone(), String::new(), String::new()),
            };
            // slider follows the firmware-declared range; if the live value sits
            // outside it (set from another OS beyond the declared min), widen to
            // include it so it renders honestly
            let min = a.min.min(a.current);
            let max = a.max.max(a.current);
            AttrRow {
                name: a.name.as_str().into(),
                title: title.into(),
                desc: desc.into(),
                unit: unit.into(),
                value: a.current as i32,
                min: min as i32,
                max: max as i32,
                dirty: false,
            }
        })
        .collect();
    let (gpu, cpu): (Vec<AttrRow>, Vec<AttrRow>) =
        rows.into_iter().partition(|r| r.name.starts_with("gpu"));
    app.set_cpu_attrs(ModelRc::new(VecModel::from(cpu)));
    app.set_gpu_attrs(ModelRc::new(VecModel::from(gpu)));
}

fn load_sysinfo(app: &AppWindow) {
    let lang = effective_lang();
    let rows: Vec<InfoRow> = system::collect()
        .into_iter()
        .map(|it| InfoRow {
            key: match lang {
                i18n::Lang::Uk => it.key_uk.into(),
                i18n::Lang::En => it.key_en.into(),
            },
            value: it.value.into(),
        })
        .collect();
    app.set_sysinfo(ModelRc::new(VecModel::from(rows)));
}

fn load_presets(app: &AppWindow) {
    let names: Vec<SharedString> = preset::Store::load()
        .map(|s| s.presets.iter().map(|p| p.name.as_str().into()).collect())
        .unwrap_or_default();
    app.set_presets(ModelRc::new(VecModel::from(names)));
}

fn status_line(app: &AppWindow, text: impl Into<SharedString>) {
    app.set_status_text(text.into());
}

/// Show and raise the main window from any thread, via the event loop.
///
/// Wayland compositors ignore a client trying to un-minimize itself, so a plain
/// `show()` won't restore a minimized window. Hiding then showing forces the
/// surface to be re-mapped, which reliably brings it up whether it was
/// minimized or hidden to the tray.
fn show_window(weak: &slint::Weak<AppWindow>) {
    let _ = weak.upgrade_in_event_loop(|app| {
        app.window().set_minimized(false);
        let _ = app.hide();
        let _ = app.show();
    });
}

fn main() -> Result<(), slint::PlatformError> {
    // one process only; a second launch just raises the running window
    let listener = single_instance::acquire();
    if listener.is_none() {
        return Ok(());
    }

    let app = AppWindow::new()?;

    refresh_text(&app);
    refresh_sensors(&app);
    load_attrs(&app);
    load_presets(&app);
    load_sysinfo(&app);

    // settings state
    {
        let cfg = GuiConfig::load();
        app.set_language_index(match cfg.language.as_str() {
            "en" => 1,
            "uk" => 2,
            _ => 0,
        });
        app.set_autostart(autostart::enabled());
    }

    // periodic sensor refresh
    let timer = slint::Timer::default();
    {
        let weak = app.as_weak();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(2),
            move || {
                if let Some(app) = weak.upgrade() {
                    refresh_sensors(&app);
                }
            },
        );
    }

    // callbacks -----------------------------------------------------------
    {
        let weak = app.as_weak();
        app.on_set_profile(move |profile| {
            let weak = weak.clone();
            let profile = profile.to_string();
            std::thread::spawn(move || {
                let result = match client::connect() {
                    Some(proxy) => proxy.set_profile(&profile).map_err(|e| e.to_string()),
                    None => Err("legionixd не запущений".into()),
                };
                let _ = weak.upgrade_in_event_loop(move |app| {
                    match result {
                        Ok(()) => {
                            app.set_profile(profile.as_str().into());
                            status_line(&app, format!("профіль: {profile}"));
                        }
                        Err(e) => status_line(&app, format!("помилка: {e}")),
                    }
                    refresh_sensors(&app);
                });
            });
        });
    }

    {
        let weak = app.as_weak();
        app.on_attr_edited(move |name, value| {
            if let Some(app) = weak.upgrade() {
                for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
                    for i in 0..model.row_count() {
                        if let Some(mut row) = model.row_data(i) {
                            if row.name == name && row.value != value {
                                row.value = value;
                                row.dirty = true;
                                model.set_row_data(i, row);
                            }
                        }
                    }
                }
            }
        });
    }

    {
        let weak = app.as_weak();
        app.on_apply_tunables(move || {
            let Some(app) = weak.upgrade() else { return };
            let changes: BTreeMap<String, i64> = app
                .get_cpu_attrs()
                .iter()
                .chain(app.get_gpu_attrs().iter())
                .filter(|r| r.dirty)
                .map(|r| (r.name.to_string(), r.value as i64))
                .collect();
            if changes.is_empty() {
                status_line(&app, "немає змін");
                return;
            }
            let weak = weak.clone();
            std::thread::spawn(move || {
                let result = apply_map(&changes);
                let _ = weak.upgrade_in_event_loop(move |app| {
                    status_line(&app, result);
                    load_attrs(&app);
                    refresh_sensors(&app);
                });
            });
        });
    }

    {
        let weak = app.as_weak();
        app.on_apply_preset(move |name| {
            let weak = weak.clone();
            let name = name.to_string();
            std::thread::spawn(move || {
                let result = match preset::Store::load() {
                    Ok(store) => match store.find(&name) {
                        Some(p) => apply_map(&p.attrs),
                        None => format!("немає пресету '{name}'"),
                    },
                    Err(e) => e.to_string(),
                };
                let _ = weak.upgrade_in_event_loop(move |app| {
                    status_line(&app, result);
                    load_attrs(&app);
                    refresh_sensors(&app);
                });
            });
        });
    }

    {
        let weak = app.as_weak();
        app.on_set_conservation(move |enabled| {
            let weak = weak.clone();
            std::thread::spawn(move || {
                let result = match client::connect() {
                    Some(proxy) => proxy
                        .set_battery_conservation(enabled)
                        .map_err(|e| e.to_string()),
                    None => Err("legionixd не запущений".into()),
                };
                let _ = weak.upgrade_in_event_loop(move |app| {
                    if let Err(e) = result {
                        status_line(&app, format!("помилка: {e}"));
                    }
                    refresh_sensors(&app);
                });
            });
        });
    }

    {
        let weak = app.as_weak();
        app.on_refresh_attrs(move || {
            if let Some(app) = weak.upgrade() {
                load_attrs(&app);
                load_presets(&app);
            }
        });
    }

    {
        let weak = app.as_weak();
        app.on_set_language(move |index| {
            let mut cfg = GuiConfig::load();
            cfg.language = match index {
                1 => "en",
                2 => "uk",
                _ => "auto",
            }
            .to_string();
            cfg.save();
            if let Some(app) = weak.upgrade() {
                // everything is Rust-driven, so the switch is live
                refresh_text(&app);
                load_attrs(&app);
                load_sysinfo(&app);
            }
        });
    }

    {
        app.on_set_autostart(autostart::set);
    }

    // tray ------------------------------------------------------------------
    {
        let weak = app.as_weak();
        let show = Box::new(move || show_window(&weak));
        let quit = Box::new(|| {
            let _ = slint::invoke_from_event_loop(|| {
                let _ = slint::quit_event_loop();
            });
        });
        tray::spawn(show, quit);
    }

    // second launches raise the running window
    if let Some(listener) = listener {
        let weak = app.as_weak();
        single_instance::serve(listener, move || show_window(&weak));
    }

    // with a tray, closing hides to it; without one (e.g. GNOME lacking the
    // AppIndicator extension) closing must quit so the window isn't lost
    let tray_host = has_tray_host();
    app.set_tray_available(tray_host);
    if !tray_host {
        let gnome = std::env::var("XDG_CURRENT_DESKTOP")
            .map(|d| d.to_uppercase().contains("GNOME"))
            .unwrap_or(false);
        app.set_tray_warning(strings::tray_warning(effective_lang(), gnome).into());
    }
    app.window().on_close_requested(move || {
        if tray_host {
            slint::CloseRequestResponse::HideWindow
        } else {
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::KeepWindowShown
        }
    });

    app.show()?;
    slint::run_event_loop_until_quit()
}

/// Apply a tunables map through the daemon and summarize the outcome.
fn apply_map(attrs: &BTreeMap<String, i64>) -> String {
    let Some(proxy) = client::connect() else {
        return "legionixd не запущений".into();
    };
    let payload = match serde_json::to_string(attrs) {
        Ok(p) => p,
        Err(e) => return e.to_string(),
    };
    match proxy.apply_tunables(&payload) {
        Ok(outcomes_json) => {
            let outcomes: Vec<serde_json::Value> =
                serde_json::from_str(&outcomes_json).unwrap_or_default();
            let total = outcomes.len();
            let clamped = outcomes.iter().filter(|o| o["status"] == "clamped").count();
            let failed: Vec<String> = outcomes
                .iter()
                .filter(|o| o["status"] == "failed")
                .map(|o| format!("{}: {}", o["attr"].as_str().unwrap_or("?"), o["detail"]))
                .collect();
            let uk = effective_lang() == i18n::Lang::Uk;
            if !failed.is_empty() {
                let head = if uk { "помилки" } else { "errors" };
                format!("{head}: {}", failed.join("; "))
            } else if clamped > 0 {
                if uk {
                    format!("застосовано ({total}), обмежено прошивкою: {clamped}")
                } else {
                    format!("applied ({total}), clamped by firmware: {clamped}")
                }
            } else if uk {
                format!("застосовано ({total})")
            } else {
                format!("applied ({total})")
            }
        }
        Err(e) => e.to_string(),
    }
}
