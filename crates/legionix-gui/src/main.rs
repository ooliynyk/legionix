//! legionix-gui — desktop app (Slint window + StatusNotifierItem tray).
//! Reads state directly from sysfs; all writes go through legionixd (polkit).

mod autostart;
mod gui_config;
mod segdigits;
mod single_instance;
mod tray;

use std::collections::BTreeMap;
use std::time::Duration;

use slint::{Model, ModelRc, SharedString, VecModel};

use legionix_core::{client, i18n, labels, preset, profile::ProfileInterface, sensors, system};

use gui_config::GuiConfig;

slint::include_modules!();

fn fmt(v: Option<i64>) -> SharedString {
    v.map(|x| x.to_string()).unwrap_or_else(|| "—".into()).into()
}

/// Language honoring the user's override, falling back to the system locale.
fn effective_lang() -> i18n::Lang {
    match GuiConfig::load().language.as_str() {
        "uk" => i18n::Lang::Uk,
        "en" => i18n::Lang::En,
        _ => i18n::detect(),
    }
}

/// Select the bundled translation for static UI strings. "auto" leaves Slint on
/// the system locale.
fn apply_language(lang: &str) {
    match lang {
        "en" => slint::select_bundled_translation("en").ok(),
        "uk" => slint::select_bundled_translation("uk").ok(),
        _ => None,
    };
}

fn refresh_sensors(app: &AppWindow) {
    if let Ok(snap) = sensors::snapshot() {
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
        let choices: Vec<SharedString> =
            iface.choices.iter().map(|c| c.as_str().into()).collect();
        app.set_choices(ModelRc::new(VecModel::from(choices)));
    }
}

fn load_attrs(app: &AppWindow) {
    let lang = effective_lang();
    let cfg = GuiConfig::load();
    app.set_offset_min(cfg.offset_min as i32);
    app.set_offset_max(cfg.offset_max as i32);

    let rows: Vec<AttrRow> = legionix_core::attributes::list()
        .unwrap_or_default()
        .into_iter()
        .map(|a| {
            let (title, desc, unit) = match labels::label(&a.name) {
                Some(l) => (l.title(lang).to_string(), l.desc(lang).to_string(), l.unit.to_string()),
                None => (a.display_name.clone(), String::new(), String::new()),
            };
            // widen bounds by the configured offsets, keeping min < max
            let min = (a.min + cfg.offset_min).min(a.max - 1);
            let max = a.max + cfg.offset_max;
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
    app.set_attrs(ModelRc::new(VecModel::from(rows)));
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

    apply_language(&GuiConfig::load().language);

    let app = AppWindow::new()?;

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
        app.on_attr_edited(move |index, value| {
            if let Some(app) = weak.upgrade() {
                let model = app.get_attrs();
                if let Some(mut row) = model.row_data(index as usize) {
                    if row.value != value {
                        row.value = value;
                        row.dirty = true;
                        model.set_row_data(index as usize, row);
                    }
                }
            }
        });
    }

    {
        let weak = app.as_weak();
        app.on_apply_tunables(move || {
            let Some(app) = weak.upgrade() else { return };
            let model = app.get_attrs();
            let changes: BTreeMap<String, i64> = model
                .iter()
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
        app.on_offsets_changed(move |min, max| {
            let mut cfg = GuiConfig::load();
            cfg.offset_min = min as i64;
            cfg.offset_max = max as i64;
            cfg.save();
            if let Some(app) = weak.upgrade() {
                load_attrs(&app);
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
            apply_language(&cfg.language);
            if let Some(app) = weak.upgrade() {
                // dynamic labels re-render immediately; static @tr strings pick
                // up the new bundle on next launch
                load_attrs(&app);
                load_sysinfo(&app);
                let msg = if cfg.language == "uk" {
                    "Мову змінено — перезапустіть для повного ефекту"
                } else {
                    "Language changed — restart for full effect"
                };
                status_line(&app, msg);
            }
        });
    }

    {
        app.on_set_autostart(move |enabled| autostart::set(enabled));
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

    // closing the window hides it to the tray; only tray "Quit" exits
    app.window().on_close_requested(|| slint::CloseRequestResponse::HideWindow);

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
            let failed: Vec<String> = outcomes
                .iter()
                .filter(|o| o["status"] == "failed")
                .map(|o| format!("{}: {}", o["attr"].as_str().unwrap_or("?"), o["detail"]))
                .collect();
            if failed.is_empty() {
                format!("застосовано ({total})")
            } else {
                format!("помилки: {}", failed.join("; "))
            }
        }
        Err(e) => e.to_string(),
    }
}
