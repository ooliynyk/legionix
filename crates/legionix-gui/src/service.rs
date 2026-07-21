//! Business-logic helpers between the daemon/sysfs layer and the Slint window.
//! No callbacks live here — callback wiring is in `app.rs`.

use std::collections::BTreeMap;
use std::path::Path;

use slint::{ModelRc, SharedString, VecModel};

use legionix_core::i18n::Lang;
use legionix_core::profile::ProfileInterface;
use legionix_core::{attributes, client, labels, preset, sensors, system, t};

use crate::{AppWindow, AttrRow, InfoRow};

fn fmt(v: Option<i64>) -> SharedString {
    v.map(|x| x.to_string())
        .unwrap_or_else(|| "\u{2014}".into())
        .into()
}

fn fmt_f(v: Option<f32>) -> SharedString {
    v.map(|x| format!("{x:.1}"))
        .unwrap_or_else(|| "\u{2014}".into())
        .into()
}

fn translate_profile(name: &str, lang: Lang) -> String {
    let key = format!("profile.{name}");
    let translated = t!(&key, locale = lang.code());
    // t! returns the key itself when missing — use raw name in that case.
    if translated == key {
        name.to_string()
    } else {
        translated.into_owned()
    }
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

pub fn refresh_sensors(app: &AppWindow) {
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
    app.set_has_rapid_charge(snap.rapid_charge.is_some());
    app.set_rapid_charge(snap.rapid_charge.unwrap_or(false));
    app.set_has_fn_lock(snap.fn_lock.is_some());
    app.set_fn_lock(snap.fn_lock.unwrap_or(false));
    app.set_has_camera_privacy(snap.camera_power.is_some());
    // UI: "Camera Privacy" = camera OFF, so we invert the raw camera_power state.
    app.set_camera_privacy(snap.camera_power.map(|v| !v).unwrap_or(false));
    app.set_cpu_freq(fmt(snap.cpu_freq_mhz));
    app.set_cpu_util(fmt_f(snap.cpu_util_pct));
    app.set_cpu_power(fmt_f(snap.cpu_power_w));
    app.set_gpu_freq(fmt(snap.gpu_freq_mhz));
    app.set_gpu_util(fmt_f(snap.gpu_util_pct));
    app.set_gpu_power(fmt_f(snap.gpu_power_w));
    app.set_mem_used(fmt_f(snap.mem_used_gib));
    app.set_mem_total(fmt_f(snap.mem_total_gib));
    if let Ok(iface) = ProfileInterface::discover() {
        if let Ok(current) = iface.current() {
            let idx = iface
                .choices
                .iter()
                .position(|c| c == &current)
                .unwrap_or(0) as i32;
            app.set_profile(current.into());
            app.set_profile_index(idx);
        }
        let lang = crate::i18n::effective_lang();
        let choices: Vec<SharedString> = iface.choices.iter().map(|c| c.as_str().into()).collect();
        let choices_display: Vec<SharedString> = iface
            .choices
            .iter()
            .map(|c| translate_profile(c, lang).into())
            .collect();
        app.set_choices(ModelRc::new(VecModel::from(choices)));
        app.set_choices_display(ModelRc::new(VecModel::from(choices_display)));
    }
}

pub fn load_attrs(app: &AppWindow, lang: Lang) {
    let rows: Vec<AttrRow> = attributes::list()
        .unwrap_or_default()
        .into_iter()
        .map(|a| {
            let (title, desc, unit) = match labels::label(&a.name, lang) {
                Some(l) => (l.title, l.desc, l.unit.to_string()),
                None => (a.display_name.clone(), String::new(), String::new()),
            };
            let live = a.current as i32;
            let min_i = a.min as i32;
            let max_i = a.max as i32;
            let out_of_range = live < min_i || live > max_i;
            let display_min = min_i.min(live);
            let display_max = max_i.max(live);
            AttrRow {
                name: a.name.as_str().into(),
                title: title.into(),
                desc: desc.into(),
                unit: unit.into(),
                value: live,
                min: display_min,
                max: display_max,
                live,
                out_of_range,
                dirty: false,
            }
        })
        .collect();
    let (gpu, cpu): (Vec<AttrRow>, Vec<AttrRow>) =
        rows.into_iter().partition(|r| r.name.starts_with("gpu"));
    app.set_cpu_attrs(ModelRc::new(VecModel::from(cpu)));
    app.set_gpu_attrs(ModelRc::new(VecModel::from(gpu)));
}

pub fn load_sysinfo(app: &AppWindow, lang: Lang) {
    let rows: Vec<InfoRow> = system::collect(lang)
        .into_iter()
        .map(|it| InfoRow {
            key: t!(it.key, locale = lang.code()).as_ref().into(),
            value: it.value.into(),
        })
        .collect();
    app.set_sysinfo(ModelRc::new(VecModel::from(rows)));
}

pub fn load_presets(app: &AppWindow) {
    let store = preset::Store::load().unwrap_or_default();
    let names: Vec<SharedString> = store
        .presets
        .iter()
        .map(|p| p.name.as_str().into())
        .collect();
    let live: BTreeMap<String, i64> = attributes::list()
        .unwrap_or_default()
        .into_iter()
        .map(|a| (a.name, a.current))
        .collect();
    let active_idx = store
        .find_active(&live)
        .and_then(|active| store.presets.iter().position(|p| p.name == active.name));
    let active_name: SharedString = active_idx
        .and_then(|i| store.presets.get(i).map(|p| p.name.as_str().into()))
        .unwrap_or_default();
    app.set_presets(ModelRc::new(VecModel::from(names)));
    app.set_active_preset_index(active_idx.map(|i| i as i32).unwrap_or(-1));
    app.set_active_preset_name(active_name);
}

pub fn status_line(app: &AppWindow, text: impl Into<SharedString>) {
    app.set_status_text(text.into());
}

// ── Import helpers ────────────────────────────────────────────────────────────

/// How to handle a name collision during import.
pub enum Resolution {
    Skip,
    Overwrite,
    Rename(String),
}

/// Parse a legionix preset JSON file (array or single object) without touching
/// the store.
pub fn parse_file(path: &Path) -> Result<Vec<preset::Preset>, String> {
    let json = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    preset::Store::parse_presets(&json).map_err(|e| e.to_string())
}

/// Merge `imported` into the on-disk store using the provided `resolutions` map
/// (keyed by the preset name as it appeared in the imported file).  Presets
/// without a resolution entry are inserted as-is.  Returns the number of
/// presets actually written.
pub fn apply_import(
    imported: Vec<preset::Preset>,
    resolutions: &BTreeMap<String, Resolution>,
) -> Result<usize, String> {
    let mut store = preset::Store::load().map_err(|e| e.to_string())?;
    let mut added = 0usize;
    for mut p in imported {
        let orig_name = p.name.clone();
        if let Some(res) = resolutions.get(&orig_name) {
            match res {
                Resolution::Skip => continue,
                Resolution::Overwrite => {
                    store.presets.retain(|q| q.name != orig_name);
                }
                Resolution::Rename(new) => {
                    p.name = new.clone();
                }
            }
        }
        // Safety net: if a collision still exists append " (2)" iteratively.
        let base_name = p.name.clone();
        let mut n = 2u32;
        while store.presets.iter().any(|q| q.name == p.name) {
            p.name = format!("{} ({n})", base_name);
            n += 1;
        }
        store.presets.push(p);
        added += 1;
    }
    store.save().map_err(|e| e.to_string())?;
    Ok(added)
}

pub fn export_preset(name: &str, path: &Path) -> Result<(), String> {
    let store = preset::Store::load().map_err(|e| e.to_string())?;
    let Some(json) = store.export_one(name) else {
        return Err(format!("preset '{name}' not found"));
    };
    let json = json.map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

pub fn export_all(path: &Path) -> Result<(), String> {
    let store = preset::Store::load().map_err(|e| e.to_string())?;
    let json = store.export_all().map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

pub fn delete_preset(name: &str) -> Result<(), String> {
    let mut store = preset::Store::load().map_err(|e| e.to_string())?;
    let before = store.presets.len();
    store.presets.retain(|p| p.name != name);
    if store.presets.len() == before {
        return Err(format!("preset '{name}' not found"));
    }
    if store.active.as_deref() == Some(name) {
        store.active = None;
    }
    store.save().map_err(|e| e.to_string())?;
    Ok(())
}

/// Apply a tunables map through the daemon and summarize the outcome.
pub fn apply_map(attrs: &BTreeMap<String, i64>) -> String {
    let Some(proxy) = client::connect() else {
        return t!("status.daemon_not_running").into_owned();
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
            if !failed.is_empty() {
                let msg = t!("status.errors", detail = failed.join("; ")).into_owned();
                crate::notify::notify("legionix", &msg);
                msg
            } else {
                t!("status.applied", total = total).into_owned()
            }
        }
        Err(e) => e.to_string(),
    }
}
