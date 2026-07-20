//! Business-logic helpers between the daemon/sysfs layer and the Slint window.
//! No callbacks live here — callback wiring is in `app.rs`.

use std::collections::BTreeMap;

use slint::{ModelRc, SharedString, VecModel};

use legionix_core::i18n::Lang;
use legionix_core::profile::ProfileInterface;
use legionix_core::{attributes, client, labels, preset, sensors, system, t};

use crate::{AppWindow, AttrRow, InfoRow};

fn fmt(v: Option<i64>) -> SharedString {
    v.map(|x| x.to_string())
        .unwrap_or_else(|| "—".into())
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
    if let Ok(iface) = ProfileInterface::discover() {
        if let Ok(current) = iface.current() {
            app.set_profile(current.into());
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
                t!("status.errors", detail = failed.join("; ")).into_owned()
            } else {
                t!("status.applied", total = total).into_owned()
            }
        }
        Err(e) => e.to_string(),
    }
}
