//! AppState — holds the weak handle to AppWindow and wires all callbacks.

use std::collections::BTreeMap;

use slint::{ComponentHandle, Model, Weak};

use legionix_core::client;

use crate::{autostart, i18n, service, AppWindow};

fn font_scale_from_index(i: i32) -> f32 {
    match i {
        0 => 0.9,
        2 => 1.15,
        3 => 1.3,
        _ => 1.0,
    }
}

fn font_scale_to_index(s: f32) -> i32 {
    if s < 0.95 {
        0
    } else if s < 1.075 {
        1
    } else if s < 1.22 {
        2
    } else {
        3
    }
}

pub struct AppState {
    weak: Weak<AppWindow>,
}

impl AppState {
    pub fn new(weak: Weak<AppWindow>) -> Self {
        Self { weak }
    }

    pub fn refresh_all(&self, app: &AppWindow) {
        let lang = i18n::effective_lang();
        i18n::refresh_text(app);
        service::refresh_sensors(app);
        service::load_attrs(app, lang);
        service::load_presets(app);
        service::load_sysinfo(app, lang);

        let cfg = crate::gui_config::GuiConfig::load();
        app.set_language_index(match cfg.language.as_str() {
            "en" => 1,
            "uk" => 2,
            _ => 0,
        });
        app.set_autostart(autostart::enabled());
        app.set_font_scale_index(font_scale_to_index(cfg.font_scale));
        app.set_text_scale(cfg.font_scale);
    }

    pub fn wire_callbacks(&self, app: &AppWindow) {
        {
            let weak = self.weak.clone();
            app.on_set_profile(move |profile| {
                let weak = weak.clone();
                let profile = profile.to_string();
                std::thread::spawn(move || {
                    use legionix_core::t;
                    let result = match client::connect() {
                        Some(proxy) => proxy.set_profile(&profile).map_err(|e| e.to_string()),
                        None => Err(t!("status.daemon_not_running").into_owned()),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        match result {
                            Ok(()) => {
                                app.set_profile(profile.as_str().into());
                                service::status_line(
                                    &app,
                                    t!("status.profile", name = profile).into_owned(),
                                );
                            }
                            Err(e) => service::status_line(
                                &app,
                                t!("status.error", detail = e).into_owned(),
                            ),
                        }
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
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
            let weak = self.weak.clone();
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
                    use legionix_core::t;
                    service::status_line(&app, t!("status.no_changes").into_owned());
                    return;
                }
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = service::apply_map(&changes);
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        service::status_line(&app, result);
                        let lang = i18n::effective_lang();
                        service::load_attrs(&app, lang);
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_apply_preset(move |name| {
                use legionix_core::{preset, t};
                let weak = weak.clone();
                let name = name.to_string();
                std::thread::spawn(move || {
                    let result = match preset::Store::load() {
                        Ok(store) => match store.find(&name) {
                            Some(p) => service::apply_map(&p.attrs),
                            None => t!("status.no_preset", name = name).into_owned(),
                        },
                        Err(e) => e.to_string(),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        service::status_line(&app, result);
                        let lang = i18n::effective_lang();
                        service::load_attrs(&app, lang);
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_conservation(move |enabled| {
                use legionix_core::t;
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = match client::connect() {
                        Some(proxy) => proxy
                            .set_battery_conservation(enabled)
                            .map_err(|e| e.to_string()),
                        None => Err(t!("status.daemon_not_running").into_owned()),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        if let Err(e) = result {
                            service::status_line(&app, t!("status.error", detail = e).into_owned());
                        }
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_rapid_charge(move |enabled| {
                use legionix_core::t;
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = match client::connect() {
                        Some(proxy) => proxy.set_rapid_charge(enabled).map_err(|e| e.to_string()),
                        None => Err(t!("status.daemon_not_running").into_owned()),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        if let Err(e) = result {
                            service::status_line(&app, t!("status.error", detail = e).into_owned());
                        }
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_fn_lock(move |enabled| {
                use legionix_core::t;
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = match client::connect() {
                        Some(proxy) => proxy.set_fn_lock(enabled).map_err(|e| e.to_string()),
                        None => Err(t!("status.daemon_not_running").into_owned()),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        if let Err(e) = result {
                            service::status_line(&app, t!("status.error", detail = e).into_owned());
                        }
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_camera_privacy(move |enabled| {
                use legionix_core::t;
                let weak = weak.clone();
                std::thread::spawn(move || {
                    // UI: "Camera Privacy" = camera OFF, so we invert the raw camera_power state.
                    let result = match client::connect() {
                        Some(proxy) => proxy.set_camera_power(!enabled).map_err(|e| e.to_string()),
                        None => Err(t!("status.daemon_not_running").into_owned()),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        if let Err(e) = result {
                            service::status_line(&app, t!("status.error", detail = e).into_owned());
                        }
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_refresh_attrs(move || {
                if let Some(app) = weak.upgrade() {
                    let lang = i18n::effective_lang();
                    service::load_attrs(&app, lang);
                    service::load_presets(&app);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_language(move |index| {
                let mut cfg = crate::gui_config::GuiConfig::load();
                cfg.language = match index {
                    1 => "en",
                    2 => "uk",
                    _ => "auto",
                }
                .to_string();
                cfg.save();
                if let Some(app) = weak.upgrade() {
                    let lang = i18n::effective_lang();
                    i18n::refresh_text(&app);
                    service::load_attrs(&app, lang);
                    service::load_sysinfo(&app, lang);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_font_scale(move |index| {
                let scale = font_scale_from_index(index);
                let mut cfg = crate::gui_config::GuiConfig::load();
                cfg.font_scale = scale;
                cfg.save();
                if let Some(app) = weak.upgrade() {
                    app.set_text_scale(scale);
                    app.set_font_scale_index(index);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_autostart(move |enabled| {
                let ok = autostart::set(enabled);
                if !ok {
                    if let Some(app) = weak.upgrade() {
                        app.set_autostart(autostart::enabled());
                    }
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_theme(move |index| {
                let pref = match index {
                    1 => "dark",
                    2 => "light",
                    _ => "auto",
                };
                if let Some(app) = weak.upgrade() {
                    crate::theme::apply_preference(&app, pref);
                    app.set_theme_index(index);
                }
            });
        }
    }

    pub fn show_window_fn(&self) -> Box<dyn Fn() + Send> {
        let weak = self.weak.clone();
        Box::new(move || show_window(&weak))
    }
}

/// Show and raise the main window from any thread, via the event loop.
///
/// Wayland compositors ignore a client trying to un-minimize itself, so a plain
/// `show()` won't restore a minimized window. Hiding then showing forces the
/// surface to be re-mapped, which reliably brings it up whether it was
/// minimized or hidden to the tray.
pub fn show_window(weak: &Weak<AppWindow>) {
    let _ = weak.upgrade_in_event_loop(|app| {
        app.window().set_minimized(false);
        let _ = app.hide();
        let _ = app.show();
    });
}
