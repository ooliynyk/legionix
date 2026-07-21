//! AppState — holds the weak handle to AppWindow and wires all callbacks.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, Model, Weak};

static CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

use legionix_core::client;
use legionix_core::preset::Preset;

use crate::{autostart, i18n, service, AppWindow};
use service::Resolution;

// ── Import session ────────────────────────────────────────────────────────────

struct ImportSession {
    remaining: Vec<Preset>,
    accepted: Vec<Preset>,
    resolutions: BTreeMap<String, Resolution>,
}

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
    pending_import: Arc<Mutex<Option<ImportSession>>>,
}

impl AppState {
    pub fn new(weak: Weak<AppWindow>) -> Self {
        Self {
            weak,
            pending_import: Arc::new(Mutex::new(None)),
        }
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
        app.set_auto_update(cfg.auto_update_check);

        if cfg.auto_update_check {
            run_update_check(self.weak.clone(), false);
        }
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
            app.on_export_preset(move |name| {
                let weak = weak.clone();
                let name = name.to_string();
                std::thread::spawn(move || {
                    let default_file = format!("{}.json", name.replace(char::is_whitespace, "_"));
                    let path = rfd::FileDialog::new()
                        .add_filter("legionix preset", &["json"])
                        .set_file_name(&default_file)
                        .save_file();
                    if let Some(p) = path {
                        let result = service::export_preset(&name, &p);
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            use legionix_core::t;
                            let msg = match result {
                                Ok(()) => {
                                    t!("preset.export_success", path = p.display().to_string())
                                        .into_owned()
                                }
                                Err(e) => t!("status.error", detail = e).into_owned(),
                            };
                            service::status_line(&app, msg);
                        });
                    }
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_export_all_presets(move || {
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let path = rfd::FileDialog::new()
                        .add_filter("legionix presets", &["json"])
                        .set_file_name("legionix-presets.json")
                        .save_file();
                    if let Some(p) = path {
                        let result = service::export_all(&p);
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            use legionix_core::t;
                            let msg = match result {
                                Ok(()) => {
                                    t!("preset.export_success", path = p.display().to_string())
                                        .into_owned()
                                }
                                Err(e) => t!("status.error", detail = e).into_owned(),
                            };
                            service::status_line(&app, msg);
                        });
                    }
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_delete_preset(move |name| {
                let weak = weak.clone();
                let name = name.to_string();
                std::thread::spawn(move || {
                    let result = service::delete_preset(&name);
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        use legionix_core::t;
                        if let Err(e) = result {
                            service::status_line(&app, t!("status.error", detail = e).into_owned());
                        } else {
                            service::load_presets(&app);
                        }
                    });
                });
            });
        }
        // ── Import from file ──────────────────────────────────────────────────
        {
            let weak = self.weak.clone();
            let session = self.pending_import.clone();
            app.on_import_file(move || {
                let weak = weak.clone();
                let session = session.clone();
                std::thread::spawn(move || {
                    let picked = rfd::FileDialog::new()
                        .add_filter("legionix preset", &["json"])
                        .pick_file();
                    let Some(path) = picked else { return };
                    let parsed = service::parse_file(&path);
                    let _ = weak.upgrade_in_event_loop(move |app| match parsed {
                        Ok(vec) => {
                            *session.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(ImportSession {
                                    remaining: vec,
                                    accepted: vec![],
                                    resolutions: BTreeMap::new(),
                                });
                            advance_import(&app, &session);
                        }
                        Err(e) => {
                            use legionix_core::t;
                            service::status_line(&app, t!("status.error", detail = e).into_owned());
                        }
                    });
                });
            });
        }
        // ── Import from LLT backup ────────────────────────────────────────────
        {
            let weak = self.weak.clone();
            let session = self.pending_import.clone();
            app.on_import_llt(move || {
                let weak = weak.clone();
                let session = session.clone();
                std::thread::spawn(move || {
                    let picked = rfd::FileDialog::new()
                        .set_title("Select LLT backup directory")
                        .pick_folder();
                    let Some(dir) = picked else { return };
                    let imported = legionix_core::llt::import(&dir).map(|v| v.presets);
                    let _ = weak.upgrade_in_event_loop(move |app| match imported {
                        Ok(vec) => {
                            *session.lock().unwrap_or_else(|e| e.into_inner()) =
                                Some(ImportSession {
                                    remaining: vec,
                                    accepted: vec![],
                                    resolutions: BTreeMap::new(),
                                });
                            advance_import(&app, &session);
                        }
                        Err(e) => {
                            use legionix_core::t;
                            service::status_line(
                                &app,
                                t!("status.error", detail = e.to_string()).into_owned(),
                            );
                        }
                    });
                });
            });
        }
        // ── Conflict resolution callbacks ─────────────────────────────────────
        {
            let weak = self.weak.clone();
            let session = self.pending_import.clone();
            app.on_conflict_overwrite(move || {
                let Some(app) = weak.upgrade() else { return };
                {
                    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(s) = guard.as_mut() {
                        if let Some(p) = s.remaining.first() {
                            s.resolutions.insert(p.name.clone(), Resolution::Overwrite);
                        }
                    }
                }
                advance_import(&app, &session);
            });
        }
        {
            let weak = self.weak.clone();
            let session = self.pending_import.clone();
            app.on_conflict_rename(move || {
                let Some(app) = weak.upgrade() else { return };
                {
                    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(s) = guard.as_mut() {
                        if let Some(p) = s.remaining.first() {
                            let orig = p.name.clone();
                            let store = legionix_core::preset::Store::load().ok();
                            let candidate = if let Some(store) = store {
                                let mut n = 2u32;
                                let mut c = format!("{orig} ({n})");
                                while store.presets.iter().any(|q| q.name == c)
                                    || s.resolutions.values().any(
                                        |r| matches!(r, Resolution::Rename(name) if name == &c),
                                    )
                                {
                                    n += 1;
                                    c = format!("{orig} ({n})");
                                }
                                c
                            } else {
                                format!("{orig} (2)")
                            };
                            s.resolutions.insert(orig, Resolution::Rename(candidate));
                        }
                    }
                }
                advance_import(&app, &session);
            });
        }
        {
            let weak = self.weak.clone();
            let session = self.pending_import.clone();
            app.on_conflict_skip(move || {
                let Some(app) = weak.upgrade() else { return };
                {
                    let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(s) = guard.as_mut() {
                        if let Some(p) = s.remaining.first() {
                            s.resolutions.insert(p.name.clone(), Resolution::Skip);
                        }
                    }
                }
                advance_import(&app, &session);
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
        {
            let weak = self.weak.clone();
            app.on_set_auto_update(move |enabled| {
                let mut cfg = crate::gui_config::GuiConfig::load();
                cfg.auto_update_check = enabled;
                cfg.save();
                if let Some(app) = weak.upgrade() {
                    app.set_auto_update(enabled);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_check_updates(move || {
                run_update_check(weak.clone(), true);
            });
        }
        {
            let weak = self.weak.clone();
            app.on_apply_update(move || {
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let out = std::process::Command::new("pkexec")
                        .args(["/usr/local/bin/legionix-installer", "--update"])
                        .output();
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        use legionix_core::t;
                        match out {
                            Ok(o) if o.status.success() => {
                                service::status_line(
                                    &app,
                                    t!("settings.update_success").into_owned(),
                                );
                                run_update_check(app.as_weak(), false);
                            }
                            Ok(o) => {
                                let stderr = String::from_utf8_lossy(&o.stderr).into_owned();
                                service::status_line(
                                    &app,
                                    t!("status.error", detail = stderr).into_owned(),
                                );
                            }
                            Err(e) => {
                                service::status_line(
                                    &app,
                                    t!("status.error", detail = e.to_string()).into_owned(),
                                );
                            }
                        }
                    });
                });
            });
        }
        {
            app.on_open_tray_extension_page(|| {
                let url = "https://extensions.gnome.org/extension/615/appindicator-support/";
                let _ = std::process::Command::new("xdg-open").arg(url).status();
            });
        }
    }

    pub fn show_window_fn(&self) -> Box<dyn Fn() + Send> {
        let weak = self.weak.clone();
        Box::new(move || show_window(&weak))
    }
}

/// Walk the remaining import queue: if the front preset conflicts, show the
/// ConflictDialog; otherwise accept it immediately.  When all presets have
/// been handled, apply the import and reload the preset list.
fn advance_import(app: &AppWindow, session: &Arc<Mutex<Option<ImportSession>>>) {
    let store = legionix_core::preset::Store::load().unwrap_or_default();

    loop {
        let front_name = {
            let guard = session.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .as_ref()
                .and_then(|s| s.remaining.first().map(|p| p.name.clone()))
        };

        let Some(name) = front_name else {
            // Nothing left — apply.
            break;
        };

        let already_resolved = session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|s| s.resolutions.contains_key(&name))
            .unwrap_or(false);
        if already_resolved {
            // Pop the resolved head into accepted.
            let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = guard.as_mut() {
                let done = s.remaining.remove(0);
                s.accepted.push(done);
            }
            continue;
        }

        let conflict = store.presets.iter().any(|q| q.name == name);
        if conflict {
            // Show the dialog and return — user must act.
            use legionix_core::t;
            app.set_conflict_message(
                t!("preset.conflict_message", name = name)
                    .into_owned()
                    .into(),
            );
            app.set_conflict_shown(true);
            return;
        } else {
            // No conflict — accept immediately.
            let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(s) = guard.as_mut() {
                let done = s.remaining.remove(0);
                s.accepted.push(done);
            }
        }
    }

    // All presets walked — hide dialog and apply.
    app.set_conflict_shown(false);

    let (accepted, resolutions) = {
        let mut guard = session.lock().unwrap_or_else(|e| e.into_inner());
        match guard.take() {
            Some(s) => (s.accepted, s.resolutions),
            None => return,
        }
    };

    use legionix_core::t;
    let msg = match service::apply_import(accepted, &resolutions) {
        Ok(n) => t!("preset.imported", count = n).into_owned(),
        Err(e) => t!("status.error", detail = e).into_owned(),
    };
    service::status_line(app, msg);
    service::load_presets(app);
}

/// Check for a newer rolling-release build in a background thread.
/// `manual` — if true, also show a "up to date" message when no update is found.
/// Guards against concurrent checks with `CHECK_IN_FLIGHT`.
pub(crate) fn run_update_check(weak: slint::Weak<AppWindow>, manual: bool) {
    if CHECK_IN_FLIGHT.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let result = crate::update::check_latest();
        CHECK_IN_FLIGHT.store(false, Ordering::SeqCst);
        let _ = weak.upgrade_in_event_loop(move |app| {
            use legionix_core::t;
            match result {
                Some(info) => {
                    let has_update = crate::update::compare(&info);
                    app.set_update_available(has_update);
                    if has_update {
                        let date = info
                            .published_at
                            .split('T')
                            .next()
                            .unwrap_or("")
                            .to_string();
                        let text = t!("settings.update_available", tag = info.tag, date = date)
                            .into_owned();
                        app.set_update_info_text(text.into());
                    } else if manual {
                        app.set_update_info_text(t!("settings.update_none").into_owned().into());
                    } else {
                        app.set_update_info_text("".into());
                    }
                }
                None if manual => {
                    app.set_update_info_text(
                        t!("status.error", detail = "no network")
                            .into_owned()
                            .into(),
                    );
                }
                _ => {}
            }
        });
    });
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
