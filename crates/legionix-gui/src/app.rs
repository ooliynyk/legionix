//! AppState — holds the weak handle to AppWindow and wires all callbacks.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, Model, Timer, Weak};

static CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
/// True after an available update has been announced once this session.
/// Automatic checks stay quiet after the first toast; a manual check always
/// reports its result.
static UPDATE_TOAST_SHOWN: AtomicBool = AtomicBool::new(false);

use legionix_client as client;
use legionix_core::preset::Preset;
use legionix_core::{baseline, t};

use crate::gpu_view;
use crate::{AppWindow, autostart, i18n, service};
use service::Resolution;

const TRAY_CONTROL_PATH: &str = "/dev/legionix/Tray";
const TRAY_CONTROL_INTERFACE: &str = "dev.legionix.Tray1";
const TRAY_BUS_NAME: &str = "dev.legionix.Tray";

fn request_tray_icon_style_refresh() -> Result<String, String> {
    let connection = zbus::blocking::Connection::session().map_err(|error| error.to_string())?;
    let proxy = zbus::blocking::Proxy::new(
        &connection,
        TRAY_BUS_NAME,
        TRAY_CONTROL_PATH,
        TRAY_CONTROL_INTERFACE,
    )
    .map_err(|error| error.to_string())?;
    proxy
        .call("RefreshIconStyle", &())
        .map_err(|error| error.to_string())
}

/// Map a power-source-automation ComboBox index back to the raw profile
/// name; index 0 is the "don't switch" option and clears the setting.
fn profile_choice_at(app: &AppWindow, index: i32) -> String {
    if index <= 0 {
        return String::new();
    }
    app.get_choices()
        .row_data(index as usize - 1)
        .map(|choice| choice.to_string())
        .unwrap_or_default()
}

fn automation_preset_at(app: &AppWindow, index: i32) -> String {
    if index <= 0 {
        return String::new();
    }
    app.get_automation_preset_options()
        .row_data(index as usize)
        .map(|preset| preset.to_string())
        .unwrap_or_default()
}

fn sysinfo_clipboard_text(rows: impl IntoIterator<Item = (String, String)>) -> String {
    rows.into_iter()
        .map(|(key, value)| format!("{key}: {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn set_clipboard_text(context: &str, text: String) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    let text_len = text.len();
    match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text.clone())) {
        Ok(()) => {
            log::debug!("copied {context} to clipboard ({text_len} chars)");
            Ok(())
        }
        Err(error) => {
            log::warn!("{context} clipboard write failed: {error}");
            Err(error.to_string())
        }
    }
}

fn update_automation_preset_references(
    old_name: &str,
    replacement: Option<&str>,
) -> Result<(), String> {
    legionix_core::GuiConfig::update(|config| match replacement {
        Some(new_name) => {
            if config.preset_on_ac == old_name {
                config.preset_on_ac = new_name.to_owned();
            }
            if config.preset_on_battery == old_name {
                config.preset_on_battery = new_name.to_owned();
            }
            for rule in &mut config.app_profile_rules {
                if rule.preset == old_name {
                    rule.preset = new_name.to_owned();
                }
            }
        }
        None => {
            if config.preset_on_ac == old_name {
                config.profile_on_ac.clear();
                config.preset_on_ac.clear();
            }
            if config.preset_on_battery == old_name {
                config.profile_on_battery.clear();
                config.preset_on_battery.clear();
            }
            config
                .app_profile_rules
                .retain(|rule| rule.preset != old_name);
        }
    })
    .map(|_| ())
}

fn automation_preset_index_at(app: &AppWindow, value: &str) -> i32 {
    if value.is_empty() {
        return 0;
    }
    (0..app.get_automation_preset_options().row_count())
        .find_map(|index| {
            app.get_automation_preset_options()
                .row_data(index as usize)
                .filter(|preset| preset.as_str() == value)
                .map(|_| index as i32)
        })
        .unwrap_or(0)
}

fn preset_source_key_at(app: &AppWindow, index: i32) -> String {
    if index < 0 {
        return String::new();
    }
    app.get_preset_source_keys()
        .row_data(index as usize)
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn clear_preset_baseline_source(app: &AppWindow) {
    app.set_preset_baseline_source("".into());
    app.set_preset_baseline_target("".into());
}

/// Reconcile GPU configuration once at startup, then show the snapshot.
///
/// The report is only surfaced when it has something to say: a mode request
/// from an earlier boot that firmware honoured, or one it did not.
fn reconcile_gpu_at_startup(weak: slint::Weak<AppWindow>) {
    std::thread::spawn(move || match gpu_view::reconcile() {
        Ok(report) => {
            for action in &report.actions {
                log::info!("GPU reconciliation: {}", action.detail);
            }
            for warning in &report.warnings {
                log::warn!("GPU reconciliation degraded: {warning}");
            }
            let lang = crate::i18n::effective_lang();
            let summary = gpu_view::reconcile_text(&report, lang);
            let _ = weak.upgrade_in_event_loop(move |app| {
                if let Some(summary) = summary {
                    app.set_gpu_mode_detail(summary.into());
                    app.set_gpu_mode_detail_error(false);
                }
                gpu_view::refresh(app.as_weak(), true);
            });
        }
        Err(error) => {
            log::warn!("GPU reconciliation unavailable: {error}");
            let _ = weak.upgrade_in_event_loop(|app| gpu_view::refresh(app.as_weak(), true));
        }
    });
}

/// Ask the daemon for a GPU mode and report exactly what it answered.
///
/// The GUI adds no lifecycle reasoning of its own: `ModeRequest` already says
/// whether the transition took effect now or needs a restart, and every other
/// statement about graphics comes from the domain advisories.
fn submit_gpu_mode(weak: slint::Weak<AppWindow>, raw: i32) {
    use legionix_core::t;
    let Some(mode) = legionix_core::gpu::GpuMode::from_raw(raw as u32) else {
        log::warn!("UI RequestGpuMode ignored: unknown raw mode {raw}");
        return;
    };
    std::thread::spawn(move || {
        log::info!("UI RequestGpuMode request: {mode:?}");
        let result = gpu_view::request_mode(mode);
        let _ = weak.upgrade_in_event_loop(move |app| {
            app.set_gpu_mode_switching(false);
            let lang = crate::i18n::effective_lang();
            match result {
                Ok(outcome) => {
                    log::info!("UI RequestGpuMode result: {outcome:?}");
                    app.set_gpu_mode_detail(gpu_view::outcome_text(&outcome, lang).into());
                    app.set_gpu_mode_detail_error(false);
                    app.set_gpu_reboot_pending(gpu_view::outcome_offers_reboot(&outcome));
                }
                Err(error) => {
                    log::warn!("UI RequestGpuMode failed: {error}");
                    service::status_line(
                        &app,
                        t!("status.error", detail = error.clone()).into_owned(),
                    );
                    app.set_gpu_mode_detail(error.into());
                    app.set_gpu_mode_detail_error(true);
                }
            }
            // Firmware read-back is the authority for what the selector shows.
            gpu_view::refresh(app.as_weak(), false);
        });
    });
}

/// Load the authenticated detailed dGPU inventory for the modal. The public
/// snapshot intentionally carries only short names, so command lines never
/// leak through a routine telemetry refresh.
fn refresh_dgpu_consumers_dialog(weak: slint::Weak<AppWindow>) {
    std::thread::spawn(move || {
        let result = gpu_view::detailed_consumers();
        let _ = weak.upgrade_in_event_loop(move |app| {
            app.set_dgpu_consumers_dialog_loading(false);
            match result {
                Ok(inventory) => {
                    gpu_view::apply_detailed_consumers(
                        &app,
                        &inventory,
                        crate::i18n::effective_lang(),
                    );
                }
                Err(error) => {
                    log::warn!("UI detailed dGPU holder inventory failed: {error}");
                    service::status_error(&app, t!("status.error", detail = error).into_owned());
                }
            }
        });
    });
}

enum DgpuTerminationRequest {
    One(String),
    All(String),
}

/// Request graceful closure through legionixd, then replace the modal model
/// with a fresh authoritative scan. The GUI never signals a PID itself.
fn submit_dgpu_termination(weak: slint::Weak<AppWindow>, request: DgpuTerminationRequest) {
    std::thread::spawn(move || {
        let result = match request {
            DgpuTerminationRequest::One(identity) => gpu_view::terminate_consumer(&identity),
            DgpuTerminationRequest::All(identities) => gpu_view::terminate_consumers(&identities),
        };
        let inventory = if result.is_ok() {
            gpu_view::detailed_consumers().ok()
        } else {
            None
        };
        let _ = weak.upgrade_in_event_loop(move |app| {
            app.set_dgpu_consumers_action_running(false);
            app.set_dgpu_pending_close_token("".into());
            app.set_dgpu_close_all_confirming(false);
            app.set_dgpu_consumers_dialog_loading(false);
            match result {
                Ok(true) => {
                    service::status_success(&app, t!("system.dgpu_close_requested").into_owned())
                }
                Ok(false) => {
                    service::status_error(&app, t!("system.dgpu_close_not_requested").into_owned())
                }
                Err(error) => {
                    log::warn!("UI dGPU application close request failed: {error}");
                    service::status_error(&app, t!("status.error", detail = error).into_owned());
                }
            }
            if let Some(inventory) = inventory {
                gpu_view::apply_detailed_consumers(&app, &inventory, crate::i18n::effective_lang());
            }
            // Also refresh the low-detail Graphics-card summary and domain
            // gates. This scan is explicit user action, never periodic work.
            gpu_view::refresh(app.as_weak(), true);
        });
    });
}

fn camera_error_is_stable_unsupported(error: &str) -> bool {
    error.contains("firmware did not apply requested operation")
        || error.contains("operation is not supported by this firmware")
}

fn normalized_fan_curve_edit(current: &[i32], index: usize, level: i32) -> Option<Vec<i32>> {
    if current.len() != 10 || index >= current.len() {
        return None;
    }
    let level = level.clamp(1, 10);
    let mut curve = current.to_vec();
    curve[index] = level;
    // Match LLT's usable curve invariant: earlier stages may not exceed an
    // edited point, and later stages may not fall below it.
    for point in &mut curve[..index] {
        *point = (*point).min(level);
    }
    for point in &mut curve[index + 1..] {
        *point = (*point).max(level);
    }
    Some(curve)
}

fn fan_curve_levels(app: &AppWindow) -> Vec<i32> {
    app.get_fan_curve_points()
        .iter()
        .map(|point| point.level)
        .collect()
}

fn set_fan_curve_levels(app: &AppWindow, levels: &[i32]) -> bool {
    let points = app.get_fan_curve_points();
    if levels.len() != 10 || points.row_count() != levels.len() {
        return false;
    }
    for (index, level) in levels.iter().copied().enumerate() {
        let Some(mut point) = points.row_data(index) else {
            return false;
        };
        point.level = level.clamp(1, 10);
        points.set_row_data(index, point);
    }
    true
}

fn preset_preview_fan_curve(
    stored: Option<&[u8]>,
    verified_fallback: Option<[u8; 10]>,
) -> Option<[u8; 10]> {
    stored
        .and_then(legionix_core::gui_config::valid_custom_fan_curve)
        .or(verified_fallback)
}

// ── Import session ────────────────────────────────────────────────────────────

struct ImportSession {
    remaining: Vec<Preset>,
    accepted: Vec<Preset>,
    resolutions: BTreeMap<String, Resolution>,
}

#[derive(Debug)]
struct PendingPresetApply {
    name: String,
    attrs: BTreeMap<String, i64>,
}

fn take_pending_preset_apply(
    pending: &Mutex<Option<PendingPresetApply>>,
    editor_name: &str,
) -> Option<Result<PendingPresetApply, String>> {
    let request = pending
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()?;
    if request.name == editor_name {
        Some(Ok(request))
    } else {
        Some(Err(request.name))
    }
}

fn preset_editor_value(attrs: &BTreeMap<String, i64>, name: &str, live: i32) -> i32 {
    attrs
        .get(name)
        .copied()
        .unwrap_or(i64::from(live))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn normalized_row_value(row: &crate::AttrRow) -> i64 {
    let value = row.value.clamp(row.fw_min, row.fw_max);
    let increment = row.step.max(1);
    let offset = value - row.fw_min;
    let max_steps = (row.fw_max - row.fw_min) / increment;
    let steps = ((offset + increment / 2) / increment).clamp(0, max_steps);
    i64::from(row.fw_min + steps * increment)
}

fn preset_attrs_from_ui(app: &AppWindow) -> BTreeMap<String, i64> {
    app.get_cpu_attrs()
        .iter()
        .chain(app.get_gpu_attrs().iter())
        .map(|row| (row.name.to_string(), normalized_row_value(&row)))
        .collect()
}

fn stored_preset_attrs_for_ui(
    app: &AppWindow,
    name: &str,
) -> Result<BTreeMap<String, i64>, String> {
    let store = legionix_core::preset::Store::load().map_err(|error| error.to_string())?;
    let preset = store
        .find(name)
        .ok_or_else(|| format!("preset {name:?} no longer exists"))?;
    let attrs = app
        .get_cpu_attrs()
        .iter()
        .chain(app.get_gpu_attrs().iter())
        .filter_map(|mut row| {
            preset.attrs.get(row.name.as_str())?;
            row.value = preset_editor_value(&preset.attrs, row.name.as_str(), row.live);
            Some((row.name.to_string(), normalized_row_value(&row)))
        })
        .collect();
    Ok(attrs)
}

fn stored_preset_curve(name: &str) -> Result<Option<[u8; 10]>, String> {
    let store = legionix_core::preset::Store::load().map_err(|error| error.to_string())?;
    let preset = store
        .find(name)
        .ok_or_else(|| format!("preset {name:?} no longer exists"))?;
    preset
        .fan_table
        .as_deref()
        .map(|levels| {
            legionix_core::gui_config::valid_custom_fan_curve(levels)
                .ok_or_else(|| format!("preset {name:?} has an invalid fan curve"))
        })
        .transpose()
}

fn promote_normalized_values(app: &AppWindow, applied: &BTreeMap<String, i64>) {
    for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
        for index in 0..model.row_count() {
            if let Some(mut row) = model.row_data(index)
                && let Some(value) = applied.get(row.name.as_str())
            {
                row.value = *value as i32;
                row.min = row.min.min(row.value);
                row.max = row.max.max(row.value);
                row.dirty = row.value != row.reference;
                model.set_row_data(index, row);
            }
        }
    }
}

/// Apply the complete visible editor state as one coherent Custom profile
/// transaction. The named preset becomes active only after strict daemon
/// confirmation and successful persistence of that active marker.
fn do_apply_preset(
    weak: Weak<AppWindow>,
    name: String,
    attrs: BTreeMap<String, i64>,
    save_after: bool,
) {
    let Some(app) = weak.upgrade() else { return };
    if name.is_empty() {
        use legionix_core::t;
        service::status_line(&app, t!("status.no_changes").into_owned());
        return;
    }
    let verified_curve = match stored_preset_curve(&name) {
        Ok(Some(curve)) => Some(curve),
        Ok(None) => legionix_core::GuiConfig::load().verified_custom_fan_curve(),
        Err(error) => {
            use legionix_core::t;
            service::status_line(&app, t!("status.error", detail = error).into_owned());
            return;
        }
    };
    app.set_preset_applying(true);
    let weak_after = weak.clone();
    std::thread::spawn(move || {
        let result = service::apply_preset_state(&attrs, verified_curve).and_then(|message| {
            legionix_core::preset::Store::mark_applied_persisted(&name)
                .map_err(|error| error.to_string())?;
            legionix_core::gui_config::persist_manual_profile_target(
                &legionix_core::gui_config::ProfileTarget::new("custom", name.clone()),
            )?;
            Ok(message)
        });
        let _ = weak_after.upgrade_in_event_loop(move |app| {
            app.set_preset_applying(false);
            app.set_fan_curve_previewing(false);
            let lang = i18n::effective_lang();
            service::refresh_live(&app, lang);
            service::refresh_sensors(&app);
            if result.is_ok() {
                app.set_profile("custom".into());
                // Reflect the exact normalized payload that the daemon
                // accepted. If Apply-only clamped a value, it remains dirty
                // against the stored preset and the Save action is surfaced.
                promote_normalized_values(&app, &attrs);
                if save_after {
                    save_preset_from_ui(&app, &name);
                }
            }
            service::load_presets(&app);
            recompute_state(&app);
            match result {
                Ok(_) if !save_after => service::status_success(
                    &app,
                    t!("preset.applied_verified", name = name).into_owned(),
                ),
                Ok(_) => {}
                Err(error) => {
                    use legionix_core::t;
                    service::status_line(&app, t!("status.error", detail = error).into_owned());
                }
            }
        });
    });
}

/// Write the current slider setpoints into an existing preset by name.
/// Used both by the direct Save icon and by the clamp-dialog's
/// "Apply and update" path.
fn save_preset_from_ui(app: &AppWindow, name: &str) {
    use legionix_core::{preset, t};
    if name.is_empty() {
        return;
    }
    if app.get_editor_preset_name().as_str() != name {
        log::warn!(
            "preset save refused: target={name:?}; loaded_editor={:?}",
            app.get_editor_preset_name()
        );
        service::status_warning(app, t!("preset.editor_not_ready", name = name).into_owned());
        return;
    }
    let mut store = match preset::Store::load() {
        Ok(s) => s,
        Err(e) => {
            service::status_line(app, t!("status.error", detail = e.to_string()).into_owned());
            return;
        }
    };
    // A stock source can include valid attributes that are currently hidden
    // because the dGPU or its firmware node is asleep. Merge the full source
    // first; visible slider values below intentionally win over it.
    let pending_source = app.get_preset_baseline_source().to_string();
    let pending_target = app.get_preset_baseline_target().to_string();
    let source_key = if pending_source.is_empty() || pending_target == name {
        pending_source
    } else {
        // Slint clears this synchronously on selection changes; keep a final
        // guard here so no event-order race can merge A's hidden attrs into B.
        log::warn!(
            "preset save: discarded stale stock source {pending_source:?} for target {pending_target:?}; saving visible values to {name:?}"
        );
        clear_preset_baseline_source(app);
        String::new()
    };
    // When the active preset is known to differ from firmware only because a
    // prior Apply was normalized/clamped, Save means "adopt live". There are
    // no user edits in this branch, so copying row.live cannot discard work.
    let save_live_values = source_key.is_empty()
        && app.get_preset_live_dirty()
        && app.get_active_preset_name().as_str() == name
        && !app.get_has_dirty();
    let mut new_attrs: BTreeMap<String, i64> = if source_key.is_empty() {
        BTreeMap::new()
    } else {
        match service::baseline_defaults(&source_key) {
            Ok(source) => source.attrs,
            Err(error) => {
                log::warn!(
                    "preset save: stock baseline {source_key:?} is no longer available: {error}"
                );
                let profile_key = format!("profile.{source_key}");
                let profile = t!(&profile_key).into_owned();
                service::status_warning(
                    app,
                    t!("preset.baseline_missing", profile = profile).into_owned(),
                );
                return;
            }
        }
    };
    for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
        for i in 0..model.row_count() {
            if let Some(row) = model.row_data(i) {
                let value = if save_live_values {
                    row.live
                } else {
                    row.value
                };
                new_attrs.insert(row.name.to_string(), value as i64);
            }
        }
    }
    let Some(target) = store.presets.iter_mut().find(|p| p.name == name) else {
        service::status_warning(app, t!("status.no_preset", name = name).into_owned());
        return;
    };
    for (k, v) in &new_attrs {
        target.attrs.insert(k.clone(), *v);
    }
    if let Err(e) = store.save() {
        service::status_line(app, t!("status.error", detail = e.to_string()).into_owned());
        return;
    }
    // Any subsequent slider drag should compare against the just-saved
    // values, so promote each row's current value to its reference.
    for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
        for i in 0..model.row_count() {
            if let Some(mut row) = model.row_data(i) {
                if save_live_values {
                    row.value = row.live;
                    row.min = row.min.min(row.value);
                    row.max = row.max.max(row.value);
                }
                row.reference = row.value;
                row.dirty = false;
                model.set_row_data(i, row);
            }
        }
    }
    recompute_state(app);
    clear_preset_baseline_source(app);
    service::load_presets(app);
    service::status_success(app, t!("preset.saved", name = name).into_owned());
}

fn preview_performance_defaults(app: &AppWindow, source: &baseline::PerformanceDefaults) {
    let lang = i18n::effective_lang();
    for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
        for index in 0..model.row_count() {
            if let Some(mut row) = model.row_data(index)
                && let Some(value) = source.attrs.get(row.name.as_str())
            {
                let value = *value as i32;
                row.min = row.min.min(value);
                row.max = row.max.max(value);
                row.value = value;
                row.dirty = row.value != row.reference;
                let (out_of_range, warning) =
                    service::warning_for(value, row.fw_min, row.fw_max, row.unit.as_str(), lang);
                row.out_of_range = out_of_range;
                row.warning = warning.into();
                model.set_row_data(index, row);
            }
        }
    }
    recompute_state(app);
}

fn active_preset_attrs(name: &str) -> Result<BTreeMap<String, i64>, String> {
    if name.is_empty() {
        return Ok(BTreeMap::new());
    }
    let store = legionix_core::preset::Store::load().map_err(|error| error.to_string())?;
    let preset = store
        .find(name)
        .ok_or_else(|| format!("active preset {name:?} no longer exists"))?;
    Ok(preset.attrs.clone())
}

fn selected_preset_name() -> String {
    legionix_core::preset::Store::load()
        .ok()
        .and_then(|store| store.selected().map(|preset| preset.name.clone()))
        .unwrap_or_default()
}

fn selected_custom_preset(store: &legionix_core::preset::Store) -> Option<Preset> {
    store.selected().or_else(|| store.presets.first()).cloned()
}

/// Validate the complete daemon transaction rather than treating a successful
/// D-Bus transport as proof that firmware accepted the requested curve.
#[derive(Debug, PartialEq, Eq)]
struct FanCurveApplySuccess {
    profile_changed: bool,
    observed_profile: String,
}

#[derive(Debug, PartialEq, Eq)]
struct FanCurveApplyFailure {
    observed_profile: Option<String>,
    left_in_custom: bool,
    detail: String,
}

fn parse_fan_curve_apply_response(
    response: &str,
    requested_attrs: &BTreeMap<String, i64>,
) -> Result<FanCurveApplySuccess, FanCurveApplyFailure> {
    let early_failure = |detail| FanCurveApplyFailure {
        observed_profile: None,
        left_in_custom: false,
        detail,
    };
    let value: serde_json::Value = serde_json::from_str(response)
        .map_err(|error| early_failure(format!("malformed response: {error}")))?;
    let object = value
        .as_object()
        .ok_or_else(|| early_failure("response is not an object".to_owned()))?;
    let profile_changed = object
        .get("profile_changed")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| early_failure("response has no profile transition verdict".to_owned()))?;
    let observed_profile = object
        .get("observed_profile")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let observed_custom = observed_profile.as_deref() == Some("custom");
    let left_in_custom = profile_changed && observed_custom;
    let fail = |detail: String| {
        Err(FanCurveApplyFailure {
            observed_profile: observed_profile.clone(),
            left_in_custom,
            detail,
        })
    };

    if object.get("applied").and_then(serde_json::Value::as_bool) != Some(true) {
        let detail = object
            .get("error")
            .and_then(serde_json::Value::as_str)
            .filter(|detail| !detail.is_empty())
            .unwrap_or("daemon did not apply the complete profile state");
        return fail(detail.to_owned());
    }
    match object.get("error") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::String(error)) if error.is_empty() => {}
        Some(serde_json::Value::String(error)) => {
            return fail(format!(
                "daemon reported applied=true with an error: {error}"
            ));
        }
        Some(_) => return fail("daemon returned a malformed error field".into()),
    }
    if object.get("profile").and_then(serde_json::Value::as_str) != Some("custom")
        || !observed_custom
    {
        return fail("daemon did not confirm the custom profile".into());
    }
    if object.get("fan_curve").and_then(serde_json::Value::as_str) != Some("applied") {
        return fail("daemon did not confirm the requested fan curve".into());
    }
    let rollback = object
        .get("rollback")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| FanCurveApplyFailure {
            observed_profile: observed_profile.clone(),
            left_in_custom,
            detail: "response has no rollback verdict".to_owned(),
        })?;
    if !rollback.is_empty() {
        return fail("daemon reported rollback after applied=true".into());
    }
    let outcomes = object
        .get("tunables")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| FanCurveApplyFailure {
            observed_profile: observed_profile.clone(),
            left_in_custom,
            detail: "response has no tunables array".to_owned(),
        })?;
    if outcomes.len() != requested_attrs.len() {
        return fail(format!(
            "response has {} tunable outcomes for {} requests",
            outcomes.len(),
            requested_attrs.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for outcome in outcomes {
        let Some(name) = outcome.get("attr").and_then(serde_json::Value::as_str) else {
            return fail("tunable outcome has no attribute name".into());
        };
        if !seen.insert(name.to_owned()) {
            return fail(format!("duplicate tunable outcome for {name:?}"));
        }
        let Some(requested) = requested_attrs.get(name) else {
            return fail(format!("unexpected tunable outcome for {name:?}"));
        };
        if outcome.get("value").and_then(serde_json::Value::as_i64) != Some(*requested)
            || outcome.get("status").and_then(serde_json::Value::as_str) != Some("applied")
        {
            return fail(format!("tunable {name:?} was not fully applied"));
        }
    }
    Ok(FanCurveApplySuccess {
        profile_changed,
        observed_profile: observed_profile.expect("observed Custom was checked above"),
    })
}

fn effective_active_preset_attrs(attrs: BTreeMap<String, i64>) -> BTreeMap<String, i64> {
    // Preserve the current preset-apply behavior while the daemon API still
    // accepts caller-selected attribute maps: NVIDIA controls disappear from
    // inventory while the dGPU is powered down and must not block the usable
    // part of a Custom transaction.
    match legionix_core::attributes::list() {
        Ok(live) => attrs
            .into_iter()
            .filter(|(name, _)| {
                live.iter()
                    .any(|candidate| candidate.name.as_str() == name.as_str())
                    || !name.starts_with("gpu_nv_")
            })
            .collect(),
        Err(_) => attrs,
    }
}

fn persist_verified_fan_curve(levels: &[u8], active_preset: &str) -> bool {
    let stored = match legionix_core::GuiConfig::update(|config| {
        config.remember_verified_custom_fan_curve(levels);
    }) {
        Ok(config) => config
            .verified_custom_fan_curve()
            .is_some_and(|curve| curve.as_slice() == levels),
        Err(error) => {
            log::warn!("fan curve: verified curve persistence failed: {error}");
            false
        }
    };
    if !stored {
        return false;
    }

    log::info!(
        "fan curve: stored verified user curve for future custom profile transitions; levels={levels:?}"
    );
    if active_preset.is_empty() {
        return true;
    }
    let preset_result = (|| -> Result<(), String> {
        let mut store = legionix_core::preset::Store::load().map_err(|error| error.to_string())?;
        let preset = store
            .presets
            .iter_mut()
            .find(|preset| preset.name == active_preset)
            .ok_or_else(|| format!("active preset {active_preset:?} no longer exists"))?;
        preset.fan_table = Some(levels.to_vec());
        store.save().map_err(|error| error.to_string())
    })();
    match preset_result {
        Ok(()) => {
            log::info!("fan curve: attached verified curve to preset {active_preset:?}")
        }
        Err(error) => {
            log::warn!("fan curve: could not attach curve to preset {active_preset:?}: {error}")
        }
    }
    true
}

/// Recompute the editor aggregate state flags:
///   • `has-dirty`  — any row has been changed by the user (`value != reference`).
///     Drives the Reset button and the yellow "dirty" tinting.
///   • `has-writes` — any row's setpoint differs from live (`value != live`).
///     Keeps the editor/live comparison available for diagnostics. Explicit
///     preset Apply deliberately remains available even when this is false.
fn recompute_state(app: &AppWindow) {
    let rows = app
        .get_cpu_attrs()
        .iter()
        .chain(app.get_gpu_attrs().iter())
        .collect::<Vec<_>>();
    let has_dirty = rows.iter().any(|r| r.dirty);
    let has_writes = rows.iter().any(|r| r.value != r.live);
    app.set_has_dirty(has_dirty);
    app.set_has_writes(has_writes);
}

fn font_scale_from_index(i: i32) -> f32 {
    match i {
        0 => 0.7,
        1 => 0.85,
        3 => 1.2,
        4 => 1.4,
        _ => 1.0,
    }
}

fn font_scale_to_index(s: f32) -> i32 {
    if s < 0.775 {
        0
    } else if s < 0.925 {
        1
    } else if s < 1.1 {
        2
    } else if s < 1.3 {
        3
    } else {
        4
    }
}

pub struct AppState {
    weak: Weak<AppWindow>,
    pending_import: Arc<Mutex<Option<ImportSession>>>,
    pending_preset_apply: Arc<Mutex<Option<PendingPresetApply>>>,
}

fn schedule_startup_hardware_sync(weak: Weak<AppWindow>, stage: u8) {
    let delay = if stage == 4 { 700 } else { 20 };
    Timer::single_shot(std::time::Duration::from_millis(delay), move || {
        let Some(app) = weak.upgrade() else { return };
        let lang = i18n::effective_lang();
        match stage {
            0 => {
                app.set_hardware_sync_progress(0.1);
                app.set_hardware_sync_detail(t!("status.hardware_sync_probe").into_owned().into());
            }
            1 => {
                service::refresh_models(&app);
                service::refresh_sensors(&app);
                app.set_hardware_sync_progress(0.45);
                app.set_hardware_sync_detail(t!("status.hardware_sync_tuning").into_owned().into());
            }
            2 => {
                service::load_attrs(&app, lang);
                service::load_profile_tunables(&app, lang);
                app.set_hardware_sync_progress(0.7);
                app.set_hardware_sync_detail(
                    t!("status.hardware_sync_presets").into_owned().into(),
                );
            }
            3 => {
                service::load_presets(&app);
                let selected = app.get_selected_preset_name().to_string();
                if !selected.is_empty() {
                    app.invoke_preview_preset(selected.into());
                }
                service::load_sysinfo(&app, lang);
                app.set_hardware_sync_progress(1.0);
                app.set_hardware_sync_detail(
                    t!("status.hardware_sync_complete").into_owned().into(),
                );
            }
            4 => {
                app.set_hardware_sync_visible(false);
                return;
            }
            _ => return,
        }
        schedule_startup_hardware_sync(weak, stage + 1);
    });
}

impl AppState {
    pub fn new(weak: Weak<AppWindow>) -> Self {
        Self {
            weak,
            pending_import: Arc::new(Mutex::new(None)),
            pending_preset_apply: Arc::new(Mutex::new(None)),
        }
    }

    pub fn refresh_all(&self, app: &AppWindow) {
        // Header shows version + short SHA — separate builds under the
        // same workspace version bump are distinguishable at a glance.
        let sha = env!("GIT_SHA");
        let short = &sha[..sha.len().min(7)];
        app.set_app_version(format!("v{} · {short}", legionix_core::BUILD_VERSION).into());
        i18n::refresh_text(app);

        let cfg = legionix_core::GuiConfig::load();
        app.set_language_index(match cfg.language.as_str() {
            "en" => 1,
            "uk" => 2,
            _ => 0,
        });
        app.set_autostart(autostart::enabled());
        app.set_font_scale_index(font_scale_to_index(cfg.font_scale));
        app.set_text_scale(cfg.font_scale);
        app.set_auto_update(cfg.auto_update_check);
        let camera_privacy_enabled = cfg.learned_capability("camera_power_write") != Some(false);
        app.set_camera_privacy_enabled(camera_privacy_enabled);
        if !camera_privacy_enabled {
            app.set_camera_privacy(false);
        }
        // Reconcile once at startup so leftovers from earlier versions are
        // gone and an earlier mode request gets its verdict; then show the
        // domain snapshot.
        reconcile_gpu_at_startup(self.weak.clone());

        if cfg.auto_update_check {
            run_update_check(self.weak.clone(), false);
        }

        // Startup is read-back only. Firmware is authoritative after reboot;
        // the staged event-loop turns make that reconciliation visible while
        // keeping the window responsive between the heavier probes.
        app.set_hardware_sync_title(t!("status.hardware_sync_title").into_owned().into());
        app.set_hardware_sync_detail(t!("status.hardware_sync_probe").into_owned().into());
        app.set_hardware_sync_progress(0.0);
        app.set_hardware_sync_visible(true);
        schedule_startup_hardware_sync(self.weak.clone(), 0);
    }

    pub fn wire_callbacks(&self, app: &AppWindow) {
        {
            let weak = self.weak.clone();
            app.on_set_profile(move |profile| {
                let weak = weak.clone();
                let profile = profile.to_string();
                let selected_preset = (profile == "custom").then(|| {
                    legionix_core::preset::Store::load()
                        .map_err(|error| error.to_string())
                        .and_then(|store| {
                            selected_custom_preset(&store)
                                .ok_or_else(|| "no preset is available for Custom".to_owned())
                        })
                });
                std::thread::spawn(move || {
                    use legionix_core::t;
                    let custom_profile = profile == "custom";
                    // Custom is a container for the selected preset, not an
                    // independently meaningful end state. Restore profile,
                    // tunables and that preset's curve in one daemon
                    // transaction so read-back can never expose a bare
                    // "Custom" after a successful user action.
                    let result = if let Some(target) = selected_preset {
                        target.and_then(|target| {
                            let curve = preset_preview_fan_curve(
                                target.fan_table.as_deref(),
                                legionix_core::GuiConfig::load().verified_custom_fan_curve(),
                            );
                            service::apply_preset_state(&target.attrs, curve)?;
                            legionix_core::preset::Store::mark_applied_persisted(&target.name)
                                .map_err(|error| error.to_string())?;
                            legionix_core::gui_config::persist_manual_profile_target(
                                &legionix_core::gui_config::ProfileTarget::new(
                                    "custom",
                                    target.name.clone(),
                                ),
                            )?;
                            Ok(Some(target.name))
                        })
                    } else {
                        match client::connect() {
                            Some(proxy) => proxy
                                .set_profile(&profile)
                                .map_err(|error| error.to_string())
                                .and_then(|()| {
                                    legionix_core::gui_config::persist_manual_profile_target(
                                        &legionix_core::gui_config::ProfileTarget::new(
                                            profile.clone(),
                                            "",
                                        ),
                                    )
                                })
                                .map(|()| None),
                            None => Err(t!("status.daemon_not_running").into_owned()),
                        }
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        match result {
                            Ok(restored_preset) => {
                                app.set_profile(profile.as_str().into());
                                if let Some(name) = restored_preset {
                                    log::info!(
                                        "profile switch: complete selected preset restored after strict read-back; preset={name:?}"
                                    );
                                    service::status_success(
                                        &app,
                                        t!("preset.applied_verified", name = name).into_owned(),
                                    );
                                } else {
                                    service::status_success(
                                        &app,
                                        t!("status.profile", name = profile.clone()).into_owned(),
                                    );
                                }
                            }
                            Err(error) => {
                                log::warn!(
                                    "profile switch failed before a complete state was confirmed: profile={profile}; error={error}"
                                );
                                service::status_error(
                                    &app,
                                    t!("status.error", detail = error).into_owned(),
                                );
                            }
                        }
                        if custom_profile {
                            let lang = i18n::effective_lang();
                            app.set_fan_curve_previewing(false);
                            service::refresh_live(&app, lang);
                            service::load_presets(&app);
                            recompute_state(&app);
                        }
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_attr_edited(move |name, value| {
                let Some(app) = weak.upgrade() else { return };
                let lang = i18n::effective_lang();
                for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
                    for i in 0..model.row_count() {
                        if let Some(mut row) = model.row_data(i)
                            && row.name == name
                            && row.value != value
                        {
                            row.value = value;
                            // Dirty tracks divergence from the row's
                            // reference (last-loaded preset value or
                            // load-time live) so scrolling back to the
                            // original position cleanly clears dirty.
                            row.dirty = value != row.reference;
                            let (oor, warn) = service::warning_for(
                                value,
                                row.fw_min,
                                row.fw_max,
                                row.unit.as_str(),
                                lang,
                            );
                            row.out_of_range = oor;
                            row.warning = warn.into();
                            model.set_row_data(i, row);
                        }
                    }
                }
                recompute_state(&app);
            });
        }
        {
            let weak = self.weak.clone();
            app.on_firmware_profile_attr_edited(move |name, value| {
                let Some(app) = weak.upgrade() else { return };
                let model = app.get_firmware_profile_attrs();
                for i in 0..model.row_count() {
                    if let Some(mut row) = model.row_data(i)
                        && row.name == name
                    {
                        row.value = value;
                        row.dirty = value != row.live;
                        model.set_row_data(i, row);
                        app.set_firmware_profile_has_dirty(
                            model.iter().any(|candidate| candidate.dirty),
                        );
                        break;
                    }
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_apply_firmware_profile_attrs(move || {
                let Some(app) = weak.upgrade() else { return };
                if app.get_firmware_profile_applying() {
                    return;
                }
                let requested = app
                    .get_firmware_profile_attrs()
                    .iter()
                    .filter(|row| row.dirty)
                    .map(|row| {
                        u32::from_str_radix(row.name.as_str(), 16).map(|id| (id, row.value as u32))
                    })
                    .collect::<Result<BTreeMap<_, _>, _>>();
                let Ok(requested) = requested else {
                    use legionix_core::t;
                    service::status_warning(
                        &app,
                        t!("perf.firmware_profiles_invalid").into_owned(),
                    );
                    return;
                };
                if requested.is_empty() {
                    return;
                }
                app.set_firmware_profile_applying(true);
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = (|| {
                        let proxy =
                            client::connect().ok_or("legionixd is not running".to_string())?;
                        let payload =
                            serde_json::to_string(&requested).map_err(|error| error.to_string())?;
                        let json = proxy
                            .apply_profile_tunables(&payload)
                            .map_err(|error| error.to_string())?;
                        serde_json::from_str::<Vec<legionix_core::profile_tuning::ProfileTunable>>(
                            &json,
                        )
                        .map_err(|error| error.to_string())
                    })();
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        use legionix_core::t;
                        app.set_firmware_profile_applying(false);
                        match result {
                            Ok(records) => {
                                let total = requested.len();
                                service::set_profile_tunables(
                                    &app,
                                    records,
                                    i18n::effective_lang(),
                                );
                                service::status_success(
                                    &app,
                                    t!("status.applied", total = total).into_owned(),
                                );
                            }
                            Err(error) => service::status_line(
                                &app,
                                t!("status.error", detail = error).into_owned(),
                            ),
                        }
                    });
                });
            });
        }
        {
            // Discard unsaved slider changes — reset each row's value to
            // the live firmware value and clear the dirty/warning flags.
            let weak = self.weak.clone();
            app.on_reset_changes(move || {
                let Some(app) = weak.upgrade() else { return };
                if app.get_preset_applying() {
                    return;
                }
                let lang = i18n::effective_lang();
                for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
                    for i in 0..model.row_count() {
                        if let Some(mut row) = model.row_data(i) {
                            row.value = row.reference;
                            row.dirty = false;
                            let (oor, warn) = service::warning_for(
                                row.value,
                                row.fw_min,
                                row.fw_max,
                                row.unit.as_str(),
                                lang,
                            );
                            row.out_of_range = oor;
                            row.warning = warn.into();
                            model.set_row_data(i, row);
                        }
                    }
                }
                clear_preset_baseline_source(&app);
                recompute_state(&app);
                service::load_presets(&app);
            });
        }
        {
            // Applying is explicit and transactional: selecting a preset only
            // previews it. The active marker moves after daemon confirmation.
            // Out-of-range editor values still require an explicit clamp
            // choice before the transaction starts.
            let weak = self.weak.clone();
            let pending = Arc::clone(&self.pending_preset_apply);
            app.on_apply_preset(move |name| {
                let Some(app) = weak.upgrade() else { return };
                let name = name.to_string();
                if app.get_preset_applying() {
                    return;
                }
                if name.is_empty() || app.get_editor_preset_name().as_str() != name {
                    use legionix_core::t;
                    service::status_warning(
                        &app,
                        t!("preset.editor_not_ready", name = name).into_owned(),
                    );
                    return;
                }
                let any_oor = app
                    .get_cpu_attrs()
                    .iter()
                    .chain(app.get_gpu_attrs().iter())
                    .any(|row| row.out_of_range);
                let attrs = preset_attrs_from_ui(&app);
                if any_oor {
                    *pending.lock().unwrap_or_else(|error| error.into_inner()) =
                        Some(PendingPresetApply {
                            name: name.clone(),
                            attrs,
                        });
                    app.set_clamp_preset_name(name.into());
                    app.set_clamp_shown(true);
                } else {
                    pending
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .take();
                    do_apply_preset(weak.clone(), name, attrs, false);
                }
            });
        }
        {
            // Navigation guard's one-step action. It uses the same
            // transactional apply and clamp confirmation as the normal Apply
            // button, but persists the normalized values after verification.
            let weak = self.weak.clone();
            let pending = Arc::clone(&self.pending_preset_apply);
            app.on_apply_save_preset(move |name| {
                let Some(app) = weak.upgrade() else { return };
                let name = name.to_string();
                if app.get_preset_applying() {
                    return;
                }
                if name.is_empty() || app.get_editor_preset_name().as_str() != name {
                    use legionix_core::t;
                    service::status_warning(
                        &app,
                        t!("preset.editor_not_ready", name = name).into_owned(),
                    );
                    return;
                }
                let any_oor = app
                    .get_cpu_attrs()
                    .iter()
                    .chain(app.get_gpu_attrs().iter())
                    .any(|row| row.out_of_range);
                let attrs = preset_attrs_from_ui(&app);
                if any_oor {
                    *pending.lock().unwrap_or_else(|error| error.into_inner()) =
                        Some(PendingPresetApply {
                            name: name.clone(),
                            attrs,
                        });
                    app.set_clamp_preset_name(name.into());
                    app.set_clamp_shown(true);
                } else {
                    pending
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .take();
                    do_apply_preset(weak.clone(), name, attrs, true);
                }
            });
        }
        {
            // Dashboard quick switch applies the persisted payload rather than
            // whatever another page currently has in its editor.
            let weak = self.weak.clone();
            app.on_apply_stored_preset(move |name| {
                use legionix_core::t;
                let Some(app) = weak.upgrade() else { return };
                let name = name.to_string();
                if app.get_preset_applying() {
                    return;
                }
                match stored_preset_attrs_for_ui(&app, &name) {
                    Ok(attrs) => do_apply_preset(weak.clone(), name, attrs, false),
                    Err(error) => {
                        service::status_line(&app, t!("status.error", detail = error).into_owned())
                    }
                }
            });
        }
        {
            // Clamp dialog: user chose "Apply only" — write with clamping.
            let weak = self.weak.clone();
            let pending = Arc::clone(&self.pending_preset_apply);
            app.on_clamp_apply(move || {
                let Some(app) = weak.upgrade() else { return };
                app.set_clamp_shown(false);
                app.set_clamp_preset_name("".into());
                let Some(request) =
                    take_pending_preset_apply(&pending, app.get_editor_preset_name().as_str())
                else {
                    return;
                };
                let request = match request {
                    Ok(request) => request,
                    Err(name) => {
                        use legionix_core::t;
                        service::status_warning(
                            &app,
                            t!("preset.editor_not_ready", name = name).into_owned(),
                        );
                        return;
                    }
                };
                do_apply_preset(weak.clone(), request.name, request.attrs, false);
            });
        }
        {
            // Clamp dialog: user chose "Apply and update preset" — write
            // with clamping, then persist the clamped live values back into
            // the named preset.
            let weak = self.weak.clone();
            let pending = Arc::clone(&self.pending_preset_apply);
            app.on_clamp_apply_save(move |_name| {
                let Some(app) = weak.upgrade() else { return };
                app.set_clamp_shown(false);
                app.set_clamp_preset_name("".into());
                let Some(request) =
                    take_pending_preset_apply(&pending, app.get_editor_preset_name().as_str())
                else {
                    return;
                };
                let request = match request {
                    Ok(request) => request,
                    Err(name) => {
                        use legionix_core::t;
                        service::status_warning(
                            &app,
                            t!("preset.editor_not_ready", name = name).into_owned(),
                        );
                        return;
                    }
                };
                do_apply_preset(weak.clone(), request.name, request.attrs, true);
            });
        }
        {
            let weak = self.weak.clone();
            let pending = Arc::clone(&self.pending_preset_apply);
            app.on_clamp_cancel(move || {
                let Some(app) = weak.upgrade() else { return };
                app.set_clamp_shown(false);
                app.set_clamp_preset_name("".into());
                pending
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
            });
        }
        {
            // Combo selection is a PREVIEW only. It updates the editor owner
            // and rows but never the persisted active marker or hardware.
            let weak = self.weak.clone();
            app.on_preview_preset(move |name| {
                use legionix_core::{preset, t};
                let Some(app) = weak.upgrade() else { return };
                if app.get_preset_applying() {
                    return;
                }
                let name = name.to_string();
                let store = match preset::Store::load() {
                    Ok(s) => s,
                    Err(e) => {
                        service::status_line(
                            &app,
                            t!("status.error", detail = e.to_string()).into_owned(),
                        );
                        return;
                    }
                };
                let Some(target) = store.presets.iter().find(|p| p.name == name).cloned() else {
                    service::status_warning(&app, t!("status.no_preset", name = name).into_owned());
                    return;
                };
                clear_preset_baseline_source(&app);
                app.set_editor_preset_name(name.clone().into());
                service::set_selected_preset_tray_color(&app, Some(&target));
                let lang = i18n::effective_lang();
                for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
                    for i in 0..model.row_count() {
                        if let Some(mut row) = model.row_data(i) {
                            // Partial presets must not inherit values from the
                            // previously previewed preset. Missing attributes
                            // start from live, so the editor and complete
                            // visible Apply payload are deterministic.
                            let v = preset_editor_value(&target.attrs, row.name.as_str(), row.live);
                            row.min = row.fw_min;
                            row.max = row.fw_max;
                            // Widen the on-screen track so the handle stays
                            // visible even if the preset value sits outside
                            // the firmware [min..max]. Applying will clamp.
                            if v < row.min {
                                row.min = v;
                            }
                            if v > row.max {
                                row.max = v;
                            }
                            row.value = v;
                            row.reference = v;
                            row.dirty = false;
                            let (oor, warn) = service::warning_for(
                                v,
                                row.fw_min,
                                row.fw_max,
                                row.unit.as_str(),
                                lang,
                            );
                            row.out_of_range = oor;
                            row.warning = warn.into();
                            model.set_row_data(i, row);
                        }
                    }
                }
                // A preset preview is one coherent editor snapshot. Mirror its
                // persisted curve (or the same verified fallback Apply would
                // use) into the graph without touching firmware. Preserve an
                // in-progress manual curve edit instead of silently replacing
                // unsaved work.
                if !app.get_fan_curve_dirty() {
                    app.set_fan_curve_previewing(false);
                    if let Some(curve) = preset_preview_fan_curve(
                        target.fan_table.as_deref(),
                        legionix_core::GuiConfig::load().verified_custom_fan_curve(),
                    ) {
                        let levels = curve.map(i32::from);
                        if set_fan_curve_levels(&app, &levels) {
                            app.set_fan_curve_editing(false);
                            app.set_fan_curve_previewing(true);
                        }
                    }
                }
                recompute_state(&app);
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
            app.on_set_usb_charging(move |enabled| {
                use legionix_core::t;
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = match client::connect() {
                        Some(proxy) => proxy.set_usb_charging(enabled).map_err(|e| e.to_string()),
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
            app.on_set_gpu_mode(move |mode| {
                let weak = weak.clone();
                if let Some(app) = weak.upgrade() {
                    // Do not let a second selection race the daemon; the
                    // selector returns to the firmware read-back afterwards.
                    app.set_gpu_mode_switching(true);
                    app.set_gpu_mode_detail("".into());
                    app.set_gpu_mode_detail_error(false);
                }
                submit_gpu_mode(weak, mode);
            });
        }
        {
            let weak = self.weak.clone();
            app.on_enable_discrete_graphics(move || {
                let Some(app) = weak.upgrade() else { return };
                if app.get_discrete_graphics_enabling() {
                    return;
                }
                app.set_discrete_graphics_enabling(true);
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = gpu_view::enable_discrete_graphics();
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        use legionix_core::gpu::DiscreteRecoveryOutcome;

                        app.set_discrete_graphics_enabling(false);
                        let lang = i18n::effective_lang();
                        match result {
                            Ok(result) => {
                                let message =
                                    gpu_view::discrete_recovery_outcome_text(&result, lang);
                                log::info!(
                                    "UI EnableDiscreteGraphics result: outcome={:?}; actions={:?}",
                                    result.outcome,
                                    result.actions
                                );
                                match result.outcome {
                                    DiscreteRecoveryOutcome::EnabledNow => {
                                        service::status_success(&app, message)
                                    }
                                    DiscreteRecoveryOutcome::RebootRequired
                                    | DiscreteRecoveryOutcome::Partial => {
                                        service::status_warning(&app, message)
                                    }
                                }
                            }
                            Err(error) => {
                                log::warn!("UI EnableDiscreteGraphics failed: {error}");
                                service::status_error(
                                    &app,
                                    gpu_view::discrete_recovery_error_text(lang),
                                );
                            }
                        }
                        gpu_view::refresh(app.as_weak(), false);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_reboot_system(move || {
                use legionix_core::t;
                log::info!("UI system reboot requested for a pending GPU mode");
                if let Err(error) = perform_system_reboot()
                    && let Some(app) = weak.upgrade()
                {
                    log::warn!("UI system reboot failed: {error}");
                    service::status_line(&app, t!("status.error", detail = error).into_owned());
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_deactivate_dgpu(move || {
                use legionix_core::t;
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = match client::connect() {
                        Some(proxy) => proxy.deactivate_dgpu().map_err(|e| e.to_string()),
                        None => Err(t!("status.daemon_not_running").into_owned()),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        match result {
                            Ok(()) => {
                                // Firmware exposes no completion event for this request. Do
                                // not promise that the PCI device is already off: refresh the
                                // authoritative runtime state and explain the distinction.
                                log::info!(
                                    "UI DeactivateDgpu result: firmware request delivered; refreshing runtime state"
                                );
                                app.set_gpu_mode_detail(
                                    t!("system.dgpu_deactivation_requested").into_owned().into(),
                                );
                                app.set_gpu_mode_detail_error(false);
                            }
                            Err(e) => {
                                log::warn!("UI DeactivateDgpu result: failed: {e}");
                                service::status_line(
                                    &app,
                                    t!("status.error", detail = e.clone()).into_owned(),
                                );
                                app.set_gpu_mode_detail(e.into());
                                app.set_gpu_mode_detail_error(true);
                            }
                        }
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_open_dgpu_consumers_dialog(move || {
                refresh_dgpu_consumers_dialog(weak.clone());
            });
        }
        {
            let weak = self.weak.clone();
            app.on_refresh_dgpu_consumers_dialog(move || {
                refresh_dgpu_consumers_dialog(weak.clone());
            });
        }
        {
            let weak = self.weak.clone();
            app.on_confirm_close_dgpu_consumer(move |identity| {
                let Some(app) = weak.upgrade() else { return };
                if app.get_dgpu_consumers_action_running() {
                    return;
                }
                app.set_dgpu_consumers_action_running(true);
                app.set_dgpu_consumers_dialog_loading(true);
                submit_dgpu_termination(
                    weak.clone(),
                    DgpuTerminationRequest::One(identity.to_string()),
                );
            });
        }
        {
            let weak = self.weak.clone();
            app.on_confirm_close_all_dgpu_consumers(move || {
                let Some(app) = weak.upgrade() else { return };
                if app.get_dgpu_consumers_action_running() {
                    return;
                }
                let identities = match gpu_view::closeable_identity_batch(&app) {
                    Ok(identities) if identities != "[]" => identities,
                    Ok(_) => {
                        app.set_dgpu_close_all_confirming(false);
                        service::status_error(
                            &app,
                            t!("system.dgpu_close_not_requested").into_owned(),
                        );
                        return;
                    }
                    Err(error) => {
                        app.set_dgpu_close_all_confirming(false);
                        service::status_error(
                            &app,
                            t!("status.error", detail = error).into_owned(),
                        );
                        return;
                    }
                };
                app.set_dgpu_consumers_action_running(true);
                app.set_dgpu_consumers_dialog_loading(true);
                submit_dgpu_termination(weak.clone(), DgpuTerminationRequest::All(identities));
            });
        }
        {
            let weak = self.weak.clone();
            app.on_copy_dgpu_consumer_command(move |command| {
                let Some(app) = weak.upgrade() else { return };
                match set_clipboard_text("dGPU application command", command.to_string()) {
                    Ok(()) => {
                        service::status_success(&app, t!("system.dgpu_command_copied").into_owned())
                    }
                    Err(error) => {
                        service::status_error(&app, t!("status.error", detail = error).into_owned())
                    }
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_edit_fan_curve_point(move |index, level| {
                let Some(app) = weak.upgrade() else { return };
                let current = fan_curve_levels(&app);
                let Some(curve) = normalized_fan_curve_edit(&current, index as usize, level) else {
                    log::warn!(
                        "fan curve: ignored invalid point edit index={index}; curve={current:?}"
                    );
                    return;
                };
                if !set_fan_curve_levels(&app, &curve) {
                    log::warn!("fan curve: failed to update ten-point presentation model");
                    return;
                }
                app.set_fan_curve_dirty(true);
            });
        }
        {
            let weak = self.weak.clone();
            app.on_reset_fan_curve(move || {
                let Some(app) = weak.upgrade() else { return };
                let levels = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
                if set_fan_curve_levels(&app, &levels) {
                    app.set_fan_curve_dirty(true);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_fan_curve(move || {
                use legionix_core::t;
                let weak = weak.clone();
                let (levels_vec, current_profile, custom_available, active_preset) =
                    if let Some(app) = weak.upgrade() {
                        let levels_vec = fan_curve_levels(&app)
                            .into_iter()
                            .map(|value| value as u8)
                            .collect::<Vec<_>>();
                        let current_profile = app.get_profile().to_string();
                        let active_preset =
                            if legionix_core::profile::allows_attribute_writes(&current_profile) {
                                app.get_active_preset_name().to_string()
                            } else {
                                selected_preset_name()
                            };
                        // A verified WMI write may take a moment. Lock this one
                        // action until read-back/refresh completes so repeated
                        // clicks cannot submit duplicate firmware writes.
                        app.set_fan_curve_applying(true);
                        log::info!("UI SetFanCurve request: levels={levels_vec:?}");
                        (
                            levels_vec,
                            current_profile,
                            app.get_custom_profile_available(),
                            active_preset,
                        )
                    } else {
                        return;
                    };
                std::thread::spawn(move || {
                    let needs_custom = current_profile != "custom";
                    let (requested_attrs, preset_restore_warning) = if needs_custom {
                        match active_preset_attrs(&active_preset) {
                            Ok(attrs) => (effective_active_preset_attrs(attrs), None),
                            Err(error) => {
                                // The curve remains a valid standalone Custom
                                // intent. Preserve the prior warning semantics
                                // while sending an explicit empty attrs map.
                                (BTreeMap::new(), Some(error))
                            }
                        }
                    } else {
                        // A fan-only Apply while already in Custom must not
                        // rewrite a preset's tunables or erase live drift.
                        (BTreeMap::new(), None)
                    };
                    let attrs_json = if requested_attrs.is_empty() {
                        String::new()
                    } else {
                        match serde_json::to_string(&requested_attrs) {
                            Ok(json) => json,
                            Err(error) => {
                                log::warn!("fan curve: active preset serialization failed: {error}");
                                String::new()
                            }
                        }
                    };
                    let result = match client::connect() {
                        Some(_proxy) if needs_custom && !custom_available => {
                            Err(FanCurveApplyFailure {
                                observed_profile: None,
                                left_in_custom: false,
                                detail: t!("perf.fan_curve_custom_unavailable").into_owned(),
                            })
                        }
                        Some(proxy) => proxy
                            .apply_profile_state("custom", &attrs_json, levels_vec.clone())
                            .map_err(|error| FanCurveApplyFailure {
                                observed_profile: None,
                                left_in_custom: false,
                                detail: error.to_string(),
                            })
                            .and_then(|response| {
                                parse_fan_curve_apply_response(&response, &requested_attrs)
                            }),
                        None => Err(FanCurveApplyFailure {
                            observed_profile: None,
                            left_in_custom: false,
                            detail: t!("status.daemon_not_running").into_owned(),
                        }),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        app.set_fan_curve_applying(false);
                        if let Some(detail) = preset_restore_warning.as_deref() {
                            log::warn!(
                                "fan curve: active preset {active_preset:?} could not be included in the complete Custom transaction: {detail}"
                            );
                        }
                        let switched = match result {
                            Err(failure) => {
                                if let Some(profile) = failure.observed_profile.as_deref() {
                                    app.set_profile(profile.into());
                                }
                                log::warn!("UI SetFanCurve result: failed: {}", failure.detail);
                                let message = if failure.left_in_custom {
                                    t!(
                                        "status.fan_curve_switched_failed",
                                        detail = failure.detail
                                    )
                                        .into_owned()
                                } else {
                                    t!("status.error", detail = failure.detail).into_owned()
                                };
                                service::status_error(&app, message);
                                failure.left_in_custom
                            }
                            Ok(outcome) => {
                                app.set_profile(outcome.observed_profile.into());
                                log::info!(
                                    "UI SetFanCurve result: firmware read-back confirmed; levels={levels_vec:?}"
                                );
                                persist_verified_fan_curve(&levels_vec, &active_preset);
                                app.set_fan_curve_dirty(false);
                                if outcome.profile_changed
                                    && let Some(detail) = preset_restore_warning
                                {
                                    service::status_warning(
                                        &app,
                                        t!(
                                            "status.fan_curve_switched_applied_preset_warning",
                                            detail = detail
                                        )
                                        .into_owned(),
                                    );
                                } else {
                                    service::status_success(
                                        &app,
                                        if outcome.profile_changed {
                                            t!("status.fan_curve_switched_applied").into_owned()
                                        } else {
                                            t!("status.fan_curve_applied").into_owned()
                                        },
                                    );
                                }
                                outcome.profile_changed
                            }
                        };
                        if switched {
                            let lang = i18n::effective_lang();
                            service::refresh_live(&app, lang);
                            service::load_presets(&app);
                            recompute_state(&app);
                        }
                        app.set_fan_curve_previewing(false);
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
                        match result {
                            Ok(()) => {
                                app.set_camera_privacy_enabled(true);
                                if let Err(error) = legionix_core::GuiConfig::update(|config| {
                                    config.remember_capability("camera_power_write", true);
                                }) {
                                    log::warn!(
                                        "camera capability persistence failed after verified write: {error}"
                                    );
                                }
                                log::info!(
                                    "UI camera privacy result: requested={enabled}; VPC read-back confirmed"
                                );
                            }
                            Err(e) => {
                                let stable_unsupported = camera_error_is_stable_unsupported(&e);
                                if stable_unsupported {
                                    app.set_camera_privacy_enabled(false);
                                    app.set_camera_privacy(false);
                                    if let Err(error) =
                                        legionix_core::GuiConfig::update(|config| {
                                            config.remember_capability(
                                                "camera_power_write",
                                                false,
                                            );
                                        })
                                    {
                                        log::warn!(
                                            "camera capability persistence failed after firmware rejection: {error}"
                                        );
                                    }
                                }
                                let msg = t!("status.error", detail = e.clone()).into_owned();
                                service::status_line(&app, msg);
                                log::warn!("camera_privacy: requested={enabled}; failed: {e}");
                            }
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
                            match result {
                                Ok(()) => service::status_success(
                                    &app,
                                    t!("preset.export_success", path = p.display().to_string())
                                        .into_owned(),
                                ),
                                Err(e) => service::status_error(
                                    &app,
                                    t!("status.error", detail = e).into_owned(),
                                ),
                            }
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
                            match result {
                                Ok(()) => service::status_success(
                                    &app,
                                    t!("preset.export_success", path = p.display().to_string())
                                        .into_owned(),
                                ),
                                Err(e) => service::status_error(
                                    &app,
                                    t!("status.error", detail = e).into_owned(),
                                ),
                            }
                        });
                    }
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_delete_preset(move |name| {
                use legionix_core::t;
                let Some(app) = weak.upgrade() else { return };
                if app.get_preset_applying() {
                    return;
                }
                let name = name.to_string();
                if let Err(error) = service::delete_preset(&name) {
                    service::status_line(&app, t!("status.error", detail = error).into_owned());
                    return;
                }
                if let Err(error) = update_automation_preset_references(&name, None) {
                    log::warn!("preset automation reference cleanup failed: {error}");
                    service::status_line(&app, t!("status.error", detail = error).into_owned());
                }
                clear_preset_baseline_source(&app);
                service::load_presets(&app);
                service::refresh_sensors(&app);
                let selected = app.get_selected_preset_name().to_string();
                if !selected.is_empty() {
                    app.invoke_preview_preset(selected.into());
                }
            });
        }
        {
            // Save current slider values into the selected preset. Writes to
            // the on-disk store; does NOT touch firmware. Users still need
            // to Apply to push changes to hardware.
            let weak = self.weak.clone();
            app.on_save_preset(move |name| {
                let Some(app) = weak.upgrade() else { return };
                if app.get_preset_applying() {
                    return;
                }
                save_preset_from_ui(&app, name.as_str());
            });
        }
        {
            // Tray colour is presentation-only preset metadata. Persist it
            // immediately so the independently running tray can pick it up on
            // its next refresh; no profile or firmware action is involved.
            let weak = self.weak.clone();
            app.on_set_preset_tray_color(move |name, value| {
                use legionix_core::{preset, t};
                let Some(app) = weak.upgrade() else { return };
                if app.get_preset_applying() {
                    return;
                }
                let name = name.to_string();
                let value = value.to_string();
                let color = if value.trim().is_empty() {
                    None
                } else {
                    let Some(normalized) = preset::normalize_tray_color(&value) else {
                        service::status_warning(&app, t!("preset.tray_color_invalid").into_owned());
                        return;
                    };
                    Some(normalized)
                };
                let mut store = match preset::Store::load() {
                    Ok(store) => store,
                    Err(error) => {
                        service::status_line(
                            &app,
                            t!("status.error", detail = error.to_string()).into_owned(),
                        );
                        return;
                    }
                };
                let Some(selected) = store.presets.iter_mut().find(|item| item.name == name) else {
                    service::status_warning(&app, t!("status.no_preset", name = name).into_owned());
                    return;
                };
                selected.tray_color = color;
                if let Err(error) = store.save() {
                    service::status_line(
                        &app,
                        t!("status.error", detail = error.to_string()).into_owned(),
                    );
                    return;
                }
                service::load_presets(&app);
                service::status_success(
                    &app,
                    t!("preset.tray_color_saved", name = name).into_owned(),
                );
            });
        }
        {
            // Preview immutable firmware-declared defaults in the sliders.
            // This is config/UI state only; Save/Create and Apply remain
            // separate explicit actions.
            let weak = self.weak.clone();
            app.on_load_preset_source(move |source_index| {
                use legionix_core::t;
                let Some(app) = weak.upgrade() else { return };
                if app.get_preset_applying() {
                    return;
                }
                let key = preset_source_key_at(&app, source_index);
                if key.is_empty() {
                    clear_preset_baseline_source(&app);
                    return;
                }
                let target = app.get_selected_preset_name().to_string();
                if target.is_empty() {
                    clear_preset_baseline_source(&app);
                    service::status_warning(
                        &app,
                        t!("status.no_preset", name = target).into_owned(),
                    );
                    return;
                }
                if app.get_editor_preset_name().as_str() != target {
                    clear_preset_baseline_source(&app);
                    service::status_warning(
                        &app,
                        t!("preset.editor_not_ready", name = target).into_owned(),
                    );
                    return;
                }
                match service::baseline_defaults(&key) {
                    Ok(source) => {
                        preview_performance_defaults(&app, &source);
                        app.set_preset_baseline_source(key.clone().into());
                        app.set_preset_baseline_target(target.into());
                        let profile_key = format!("profile.{key}");
                        let profile = t!(&profile_key).into_owned();
                        service::status_line(
                            &app,
                            t!("preset.baseline_loaded", profile = profile).into_owned(),
                        );
                    }
                    Err(error) => {
                        clear_preset_baseline_source(&app);
                        log::warn!("preset baseline preview failed for {key:?}: {error}");
                        let profile_key = format!("profile.{key}");
                        let profile = t!(&profile_key).into_owned();
                        service::status_warning(
                            &app,
                            t!("preset.baseline_missing", profile = profile).into_owned(),
                        )
                    }
                }
            });
        }
        {
            // Clone the exact persisted preset payload. Dirty sliders are not
            // involved and no hardware is touched. Select the clone for
            // immediate review/apply, but do not mark it active.
            let weak = self.weak.clone();
            app.on_clone_preset(move |source, name| {
                use legionix_core::{preset, t};
                let Some(app) = weak.upgrade() else { return };
                if app.get_preset_applying() {
                    return;
                }
                let source = source.to_string();
                let name = name.trim().to_string();
                let mut store = match preset::Store::load() {
                    Ok(store) => store,
                    Err(error) => {
                        service::status_line(
                            &app,
                            t!("status.error", detail = error.to_string()).into_owned(),
                        );
                        return;
                    }
                };
                if store.find(&name).is_some() {
                    service::status_warning(&app, t!("preset.exists", name = name).into_owned());
                    return;
                }
                if let Err(error) = store
                    .clone_preset(&source, &name)
                    .and_then(|()| store.save())
                {
                    service::status_line(
                        &app,
                        t!("status.error", detail = error.to_string()).into_owned(),
                    );
                    return;
                }
                app.set_selected_preset_name(name.clone().into());
                service::load_presets(&app);
                app.invoke_preview_preset(name.clone().into());
                service::status_success(
                    &app,
                    t!("preset.cloned", source = source, name = name).into_owned(),
                );
            });
        }
        {
            // Rename is config-only. Persisted active intent follows the new
            // name, while the current editor and pending baseline target stay
            // attached to the same preset payload.
            let weak = self.weak.clone();
            app.on_rename_preset(move |old_name, new_name| {
                use legionix_core::{preset, t};
                let Some(app) = weak.upgrade() else { return };
                if app.get_preset_applying() {
                    return;
                }
                let old_name = old_name.to_string();
                let new_name = new_name.trim().to_string();
                let mut store = match preset::Store::load() {
                    Ok(store) => store,
                    Err(error) => {
                        service::status_line(
                            &app,
                            t!("status.error", detail = error.to_string()).into_owned(),
                        );
                        return;
                    }
                };
                if let Err(error) = store
                    .rename_preset(&old_name, &new_name)
                    .and_then(|()| store.save())
                {
                    service::status_line(
                        &app,
                        t!("status.error", detail = error.to_string()).into_owned(),
                    );
                    return;
                }
                if let Err(error) = update_automation_preset_references(&old_name, Some(&new_name))
                {
                    log::warn!("preset automation reference rename failed: {error}");
                    service::status_line(&app, t!("status.error", detail = error).into_owned());
                    return;
                }
                if app.get_selected_preset_name().as_str() == old_name {
                    app.set_selected_preset_name(new_name.clone().into());
                }
                if app.get_editor_preset_name().as_str() == old_name {
                    app.set_editor_preset_name(new_name.clone().into());
                }
                if app.get_preset_baseline_target().as_str() == old_name {
                    app.set_preset_baseline_target(new_name.clone().into());
                }
                service::load_presets(&app);
                service::refresh_sensors(&app);
                app.invoke_preview_preset(new_name.clone().into());
                service::status_success(
                    &app,
                    t!("preset.renamed", old = old_name, name = new_name).into_owned(),
                );
            });
        }
        {
            // Create a new preset from either the current slider values or a
            // selected immutable firmware-profile baseline. Refuses to
            // overwrite; Save is the update path for existing entries.
            let weak = self.weak.clone();
            app.on_create_preset(move |name, source_index| {
                use legionix_core::{preset, t};
                let Some(app) = weak.upgrade() else { return };
                if app.get_preset_applying() {
                    return;
                }
                let name = name.trim().to_string();
                if name.is_empty() {
                    return;
                }
                let mut store = match preset::Store::load() {
                    Ok(s) => s,
                    Err(e) => {
                        service::status_line(
                            &app,
                            t!("status.error", detail = e.to_string()).into_owned(),
                        );
                        return;
                    }
                };
                if store.presets.iter().any(|p| p.name == name) {
                    service::status_warning(&app, t!("preset.exists", name = name).into_owned());
                    return;
                }
                let source_key = preset_source_key_at(&app, source_index);
                let created = if source_key.is_empty() {
                    let mut attrs = std::collections::BTreeMap::new();
                    for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
                        for i in 0..model.row_count() {
                            if let Some(row) = model.row_data(i) {
                                attrs.insert(row.name.to_string(), row.value as i64);
                            }
                        }
                    }
                    preset::Preset {
                        name: name.clone(),
                        attrs,
                        fan_table: None,
                        fan_full_speed: None,
                        tray_color: None,
                    }
                } else {
                    let source = match service::baseline_defaults(&source_key) {
                        Ok(source) => source,
                        Err(error) => {
                            log::warn!(
                                "preset create: stock baseline {source_key:?} is no longer available: {error}"
                            );
                            let profile_key = format!("profile.{source_key}");
                            let profile = t!(&profile_key).into_owned();
                            service::status_warning(
                                &app,
                                t!("preset.baseline_missing", profile = profile).into_owned(),
                            );
                            return;
                        }
                    };
                    match preset::from_performance_defaults(&name, &source) {
                        Ok(preset) => preset,
                        Err(error) => {
                            service::status_line(
                                &app,
                                t!("status.error", detail = error.to_string()).into_owned(),
                            );
                            return;
                        }
                    }
                };
                store.presets.push(created);
                if let Err(e) = store.save() {
                    service::status_line(
                        &app,
                        t!("status.error", detail = e.to_string()).into_owned(),
                    );
                    return;
                }
                // Creation is config-only, but the new preset becomes the
                // editor selection so it can be reviewed and explicitly
                // applied immediately. It does not become active yet.
                app.set_selected_preset_name(name.clone().into());
                service::load_presets(&app);
                app.invoke_preview_preset(name.clone().into());
                service::status_success(&app, t!("preset.created", name = name).into_owned());
            });
        }
        // ── Import from file ──────────────────────────────────────────────────
        {
            let weak = self.weak.clone();
            let session = self.pending_import.clone();
            app.on_import_file(move || {
                if weak.upgrade().is_none_or(|app| app.get_preset_applying()) {
                    return;
                }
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
                if weak.upgrade().is_none_or(|app| app.get_preset_applying()) {
                    return;
                }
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
                    if let Some(s) = guard.as_mut()
                        && let Some(p) = s.remaining.first()
                    {
                        s.resolutions.insert(p.name.clone(), Resolution::Overwrite);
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
                    if let Some(s) = guard.as_mut()
                        && let Some(p) = s.remaining.first()
                    {
                        let orig = p.name.clone();
                        let store = legionix_core::preset::Store::load().ok();
                        let candidate = if let Some(store) = store {
                            let mut n = 2u32;
                            let mut c = format!("{orig} ({n})");
                            while store.presets.iter().any(|q| q.name == c)
                                || s.resolutions
                                    .values()
                                    .any(|r| matches!(r, Resolution::Rename(name) if name == &c))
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
                    if let Some(s) = guard.as_mut()
                        && let Some(p) = s.remaining.first()
                    {
                        s.resolutions.insert(p.name.clone(), Resolution::Skip);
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
                let result = legionix_core::GuiConfig::update(|cfg| {
                    cfg.language = match index {
                        1 => "en",
                        2 => "uk",
                        _ => "auto",
                    }
                    .to_string();
                });
                match result {
                    Ok(_) => {
                        if let Some(app) = weak.upgrade() {
                            app.set_language_index(index);
                            let lang = i18n::effective_lang();
                            i18n::refresh_text(&app);
                            // Snapshot-backed selector and rule models contain
                            // localized profile labels. Rebuild them as well
                            // as the static UiText so a language switch cannot
                            // leave stale values inside otherwise translated
                            // dropdowns.
                            service::refresh_sensors(&app);
                            service::load_attrs(&app, lang);
                            service::load_profile_tunables(&app, lang);
                            service::load_presets(&app);
                            service::load_sysinfo(&app, lang);
                        }
                    }
                    Err(error) => log::warn!("language persistence failed: {error}"),
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_font_scale(move |index| {
                let scale = font_scale_from_index(index);
                if let Err(error) = legionix_core::GuiConfig::update(|cfg| cfg.font_scale = scale) {
                    log::warn!("font scale persistence failed: {error}");
                }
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
                if !ok && let Some(app) = weak.upgrade() {
                    app.set_autostart(autostart::enabled());
                }
            });
        }
        {
            let weak = self.weak.clone();
            // (profile_choice_at maps a settings ComboBox index back to the
            // raw profile name; 0 = automation disabled.)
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
            app.on_set_tray_icon_style(move |index| {
                let value = legionix_core::gui_config::tray_icon_style_value(
                    usize::try_from(index).unwrap_or(0),
                );
                let persisted = legionix_core::GuiConfig::update(|config| {
                    config.tray_icon_style = value.to_string();
                });
                let resolved_value = match persisted {
                    Ok(config) => {
                        match request_tray_icon_style_refresh() {
                            Ok(applied) if applied != config.tray_icon_style => {
                                log::warn!(
                                    "tray refreshed a different icon style: persisted={}; applied={applied}",
                                    config.tray_icon_style
                                );
                            }
                            Ok(_) => {}
                            Err(error) => {
                                // Older or absent tray processes still pick up
                                // the persisted value on their normal refresh.
                                log::warn!("immediate tray icon refresh failed: {error}");
                            }
                        }
                        config.tray_icon_style
                    }
                    Err(error) => {
                        log::warn!("tray icon style persistence failed: {error}");
                        legionix_core::GuiConfig::load().tray_icon_style
                    }
                };
                if let Some(app) = weak.upgrade() {
                    app.set_tray_icon_style_index(
                        legionix_core::gui_config::tray_icon_style_index(&resolved_value) as i32,
                    );
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_profile_on_ac(move |index| {
                if let Some(app) = weak.upgrade() {
                    let profile = profile_choice_at(&app, index);
                    if let Err(error) = legionix_core::GuiConfig::update(|config| {
                        config.profile_on_ac = profile;
                        if config.profile_on_ac != "custom" {
                            config.preset_on_ac.clear();
                        }
                    }) {
                        log::warn!("AC profile automation persistence failed: {error}");
                    }
                    app.set_profile_on_ac_index(index);
                    let preset_index = automation_preset_index_at(
                        &app,
                        &legionix_core::GuiConfig::load().preset_on_ac,
                    );
                    app.set_preset_on_ac_index(preset_index);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_preset_on_ac(move |index| {
                if let Some(app) = weak.upgrade() {
                    if profile_choice_at(&app, app.get_profile_on_ac_index()) != "custom" {
                        app.set_preset_on_ac_index(0);
                        return;
                    }
                    let preset = automation_preset_at(&app, index);
                    if let Err(error) = legionix_core::GuiConfig::update(|config| {
                        config.preset_on_ac = preset;
                    }) {
                        log::warn!("AC preset automation persistence failed: {error}");
                    }
                    app.set_preset_on_ac_index(index);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_profile_on_battery(move |index| {
                if let Some(app) = weak.upgrade() {
                    let profile = profile_choice_at(&app, index);
                    if let Err(error) = legionix_core::GuiConfig::update(|config| {
                        config.profile_on_battery = profile;
                        if config.profile_on_battery != "custom" {
                            config.preset_on_battery.clear();
                        }
                    }) {
                        log::warn!("battery profile automation persistence failed: {error}");
                    }
                    app.set_profile_on_battery_index(index);
                    let preset_index = automation_preset_index_at(
                        &app,
                        &legionix_core::GuiConfig::load().preset_on_battery,
                    );
                    app.set_preset_on_battery_index(preset_index);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_preset_on_battery(move |index| {
                if let Some(app) = weak.upgrade() {
                    if profile_choice_at(&app, app.get_profile_on_battery_index()) != "custom" {
                        app.set_preset_on_battery_index(0);
                        return;
                    }
                    let preset = automation_preset_at(&app, index);
                    if let Err(error) = legionix_core::GuiConfig::update(|config| {
                        config.preset_on_battery = preset;
                    }) {
                        log::warn!("battery preset automation persistence failed: {error}");
                    }
                    app.set_preset_on_battery_index(index);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_add_app_rule(move |pattern, profile_index, preset_index| {
                let pattern = pattern.trim().to_string();
                let Some(app) = weak.upgrade() else { return };
                // The rules combo has no "off" entry, so the index maps
                // straight into the raw profile choices.
                let Some(profile) = app
                    .get_choices()
                    .row_data(profile_index.max(0) as usize)
                    .map(|choice| choice.to_string())
                else {
                    return;
                };
                if pattern.is_empty() {
                    return;
                }
                let preset = if profile == "custom" {
                    automation_preset_at(&app, preset_index)
                } else {
                    String::new()
                };
                if let Err(error) = legionix_core::GuiConfig::update(|config| {
                    config
                        .app_profile_rules
                        .retain(|rule| rule.pattern != pattern);
                    config
                        .app_profile_rules
                        .push(legionix_core::gui_config::AppProfileRule {
                            pattern,
                            profile,
                            preset,
                        });
                }) {
                    log::warn!("app profile rule persistence failed: {error}");
                }
                service::refresh_models(&app);
            });
        }
        {
            let weak = self.weak.clone();
            app.on_remove_app_rule(move |index| {
                let Some(app) = weak.upgrade() else { return };
                let index = index.max(0) as usize;
                if let Err(error) = legionix_core::GuiConfig::update(|config| {
                    if index < config.app_profile_rules.len() {
                        config.app_profile_rules.remove(index);
                    }
                }) {
                    log::warn!("app profile rule removal failed: {error}");
                }
                service::refresh_models(&app);
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_auto_update(move |enabled| {
                if let Err(error) =
                    legionix_core::GuiConfig::update(|cfg| cfg.auto_update_check = enabled)
                {
                    log::warn!("auto-update preference persistence failed: {error}");
                }
                if let Some(app) = weak.upgrade() {
                    app.set_auto_update(enabled);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_nvidia_boot_blacklisted(move |enabled| {
                use legionix_core::t;
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = match client::connect() {
                        Some(proxy) => proxy
                            .set_nvidia_boot_blacklisted(enabled)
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
            app.on_set_nvidia_framebuffer_boot_vga_only(move |enabled| {
                use legionix_core::t;
                let weak = weak.clone();
                if let Some(app) = weak.upgrade() {
                    app.set_framebuffer_switching(true);
                }
                std::thread::spawn(move || {
                    let result = match client::connect() {
                        Some(proxy) => proxy
                            .set_nvidia_framebuffer_boot_vga_only(enabled)
                            .map_err(|e| e.to_string()),
                        None => Err(t!("status.daemon_not_running").into_owned()),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        app.set_framebuffer_switching(false);
                        if let Err(error) = result {
                            service::status_line(
                                &app,
                                t!("status.error", detail = error).into_owned(),
                            );
                        } else {
                            service::status_line(
                                &app,
                                t!("system.gpu_framebuffer_reboot").into_owned(),
                            );
                        }
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_confirm_restart_compositor(move || {
                use legionix_core::t;
                let weak = weak.clone();
                // Off the UI thread: the supervisor needs seconds to put the
                // replacement in place, and this window is one of the clients
                // that does not survive the handover.
                std::thread::spawn(move || {
                    let result = zbus::blocking::Connection::session()
                        .map_err(|error| format!("session bus: {error}"))
                        .and_then(|connection| {
                            let compositor =
                                crate::display_session::supervised_compositor(&connection)?;
                            crate::display_session::restart_compositor(&connection, &compositor)
                        });
                    let message = match result {
                        Ok(pid) => {
                            log::info!("UI compositor restart complete; new pid {pid}");
                            t!("system.gpu_restart_compositor_done").into_owned()
                        }
                        Err(error) => {
                            log::warn!("UI compositor restart failed: {error}");
                            t!("status.error", detail = error).into_owned()
                        }
                    };
                    // Best effort: this process may already be gone.
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        service::status_line(&app, message);
                        service::refresh_sensors(&app);
                    });
                });
            });
        }
        {
            let weak = self.weak.clone();
            app.on_set_nvidia_loaded(move |loaded| {
                use legionix_core::t;
                let weak = weak.clone();
                if let Some(app) = weak.upgrade() {
                    app.set_nvidia_switching(true);
                }
                std::thread::spawn(move || {
                    log::info!("UI SetNvidiaLoaded request: loaded={loaded}");
                    let result = match client::connect() {
                        Some(proxy) => if loaded {
                            proxy.load_nvidia_modules()
                        } else {
                            proxy.unload_nvidia_modules()
                        }
                        .map_err(|e| e.to_string()),
                        None => Err(t!("status.daemon_not_running").into_owned()),
                    };
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        app.set_nvidia_switching(false);
                        match result {
                            Ok(()) => log::info!(
                                "UI SetNvidiaLoaded result: loaded={loaded}; request accepted"
                            ),
                            Err(e) => {
                                log::warn!(
                                    "UI SetNvidiaLoaded result: loaded={loaded}; failed: {e}"
                                );
                                service::status_line(
                                    &app,
                                    t!("status.error", detail = e).into_owned(),
                                );
                            }
                        }
                        service::refresh_sensors(&app);
                    });
                });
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
                log::info!("apply-update: user confirmed, spawning installer");
                if let Some(app) = weak.upgrade() {
                    app.set_install_update_shown(false);
                    app.set_installer_step(0);
                    app.set_installer_step_total(8);
                    app.set_installer_step_label(slint::SharedString::from(""));
                    app.set_installer_log(slint::SharedString::from(""));
                    app.set_installer_finished(false);
                    app.set_installer_ok(false);
                    app.set_installer_warning(false);
                    app.set_installer_reboot_required(false);
                    app.set_installer_shown(true);
                }
                spawn_installer(weak.clone());
            });
        }
        {
            let weak = self.weak.clone();
            app.on_installer_close(move || {
                if let Some(app) = weak.upgrade() {
                    app.set_installer_shown(false);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_installer_restart_now(move || {
                let reboot_required = weak
                    .upgrade()
                    .is_some_and(|app| app.get_installer_reboot_required());
                let result = if reboot_required {
                    perform_system_reboot()
                } else {
                    perform_restart()
                };
                match result {
                    Ok(()) => {
                        if let Some(app) = weak.upgrade() {
                            app.set_installer_shown(false);
                        }
                    }
                    Err(error) => {
                        log::warn!("restart handoff failed: {error}");
                        if let Some(app) = weak.upgrade() {
                            service::status_error(&app, error);
                        }
                    }
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_installer_copy_log(move || {
                let Some(app) = weak.upgrade() else { return };
                let text = app.get_installer_log().to_string();
                match arboard::Clipboard::new().and_then(|mut c| c.set_text(text.clone())) {
                    Ok(()) => log::info!(
                        "copied installer output to clipboard ({} chars)",
                        text.len()
                    ),
                    Err(e) => log::warn!("installer log clipboard write failed: {e}"),
                }
            });
        }
        {
            app.on_open_tray_extension_page(|| {
                let url = "https://extensions.gnome.org/extension/615/appindicator-support/";
                if let Err(e) = std::process::Command::new("xdg-open").arg(url).status() {
                    log::warn!("xdg-open {url}: {e}");
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_install_update_now(move || {
                if let Some(app) = weak.upgrade() {
                    app.set_install_update_shown(false);
                    app.invoke_apply_update();
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_install_update_later(move || {
                if let Some(app) = weak.upgrade() {
                    app.set_install_update_shown(false);
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_copy_status(move || {
                let Some(app) = weak.upgrade() else { return };
                let text = app.get_status_text().to_string();
                let _ = set_clipboard_text("status", text);
            });
        }
        {
            let weak = self.weak.clone();
            app.on_copy_sysinfo_row(move |key, value| {
                let Some(app) = weak.upgrade() else { return };
                let key = key.to_string();
                match set_clipboard_text(
                    "system information row",
                    sysinfo_clipboard_text([(key.clone(), value.to_string())]),
                ) {
                    Ok(()) => service::status_success(
                        &app,
                        t!("system.copied_row", name = key).into_owned(),
                    ),
                    Err(error) => {
                        service::status_error(&app, t!("status.error", detail = error).into_owned())
                    }
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_copy_sysinfo_all(move || {
                let Some(app) = weak.upgrade() else { return };
                let model = app.get_sysinfo();
                let rows = (0..model.row_count()).filter_map(|index| {
                    model
                        .row_data(index)
                        .map(|row| (row.key.to_string(), row.value.to_string()))
                });
                match set_clipboard_text("system information", sysinfo_clipboard_text(rows)) {
                    Ok(()) => service::status_success(&app, t!("system.copied_all").into_owned()),
                    Err(error) => {
                        service::status_error(&app, t!("status.error", detail = error).into_owned())
                    }
                }
            });
        }
        {
            let weak = self.weak.clone();
            app.on_open_logs(move || {
                let Some(destination) = rfd::FileDialog::new()
                    .add_filter("gzip archive", &["gz"])
                    .set_file_name(format!(
                        "legionix-diagnostics-{}.tar.gz",
                        chrono::Local::now().format("%Y%m%d-%H%M%S")
                    ))
                    .save_file()
                else {
                    return;
                };
                let weak = weak.clone();
                std::thread::spawn(move || {
                    let result = crate::diagnostics_bundle::export(&destination);
                    let _ = weak.upgrade_in_event_loop(move |app| match result {
                        Ok(()) => service::status_success(
                            &app,
                            t!(
                                "app.diagnostics_exported",
                                path = destination.display().to_string()
                            )
                            .into_owned(),
                        ),
                        Err(error) => service::status_error(
                            &app,
                            t!("status.error", detail = error).into_owned(),
                        ),
                    });
                });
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
    if app.get_preset_applying() {
        session
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        app.set_conflict_shown(false);
        return;
    }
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
    match service::apply_import(accepted, &resolutions) {
        Ok(n) => {
            service::status_success(app, t!("preset.imported", count = n).into_owned());
        }
        Err(e) => {
            service::status_error(app, t!("status.error", detail = e).into_owned());
        }
    }
    service::load_presets(app);
}

/// Format ISO 8601 UTC ("2026-07-22T20:50:45Z") as a locale-friendly local
/// timestamp ("2026-07-22 22:50"). Falls back to the raw string on parse
/// failure so we never lose the info.
fn format_published(iso: &str) -> String {
    use chrono::{DateTime, Local};
    match iso.parse::<DateTime<chrono::Utc>>() {
        Ok(utc) => utc
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        Err(_) => iso.to_string(),
    }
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
                        let published = format_published(&info.published_at);
                        let remote_short = &info.commit[..info.commit.len().min(7)];
                        let tag = format!("v{} · {remote_short}", info.version);
                        app.set_update_version(tag.clone().into());
                        app.set_update_published(published.clone().into());
                        app.set_update_info_text("".into());
                        let first_announcement = !UPDATE_TOAST_SHOWN.swap(true, Ordering::SeqCst);
                        if manual || first_announcement {
                            // An available update is an explicit modal action,
                            // not a transient tooltip/toast.
                            app.set_install_update_shown(true);
                        }
                    } else if manual {
                        let message = t!("settings.update_none").into_owned();
                        app.set_update_info_text(message.clone().into());
                        service::status_success(&app, message);
                    } else {
                        app.set_update_info_text("".into());
                    }
                }
                None if manual => {
                    let message = t!("status.error", detail = "no network").into_owned();
                    app.set_update_info_text(message.clone().into());
                    service::status_error(&app, message);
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
/// minimized, hidden to the tray, or merely obscured behind other windows.
///
/// Slint's `is_visible()` on Wayland is true even when the window is buried
/// under other apps — the earlier "skip bounce when visible" optimisation
/// meant left-clicking the tray on an obscured GUI was a no-op. Always
/// bouncing is worth the (visible-only) subtle re-map flicker: raising
/// beats not raising.
pub fn show_window(weak: &Weak<AppWindow>) {
    let _ = weak.upgrade_in_event_loop(|app| {
        let w = app.window();
        w.set_minimized(false);
        let _ = app.hide();
        let _ = app.show();
    });
}

/// Launch a detached copy of the freshly installed GUI as a restart
/// supervisor. It waits for this PID and the exact session-bus tray owner to
/// exit before acquiring either singleton, then starts both new binaries.
fn perform_restart() -> Result<(), String> {
    use std::process::{Command, Stdio};

    let old_pid = std::process::id().to_string();
    let unit = format!("legionix-gui-restart-{old_pid}");
    let mut command = Command::new("systemd-run");
    command.args([
        "--user",
        "--quiet",
        "--collect",
        &format!("--unit={unit}"),
        "--property=Type=exec",
    ]);
    for name in [
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
        "XAUTHORITY",
    ] {
        if let Ok(value) = std::env::var(name) {
            command.arg(format!("--setenv={name}={value}"));
        }
    }
    let status = command
        .args([
            "--",
            "/usr/local/bin/legionix-gui",
            crate::RESTART_AFTER_PID_ARG,
            &old_pid,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("failed to launch restart supervisor: {error}"))?;
    if !status.success() {
        let fallback = Command::new("setsid")
            .args([
                "--fork",
                "--",
                "/usr/local/bin/legionix-gui",
                crate::RESTART_AFTER_PID_ARG,
                &old_pid,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| format!("restart service and setsid fallback failed: {error}"))?;
        if !fallback.success() {
            return Err(format!(
                "restart service exited with {status}; setsid fallback exited with {fallback}"
            ));
        }
    }
    log::info!("restart: detached supervisor launched for old pid={old_pid}");
    slint::quit_event_loop().map_err(|error| format!("failed to stop old GUI: {error}"))
}

fn perform_system_reboot() -> Result<(), String> {
    let status = std::process::Command::new("systemctl")
        .arg("reboot")
        .status()
        .map_err(|error| format!("failed to request system reboot: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("system reboot request exited with {status}"))
    }
}

/// Spawn the pkexec installer child and pump its stdout/stderr into the
/// live-progress dialog. Stdout carries both human `-> ...` lines and the
/// machine-readable `##STEP:N/T:key` markers emitted by install.sh; both
/// are surfaced (marker → progress state, everything else → log tail).
fn spawn_installer(weak: Weak<AppWindow>) {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    std::thread::spawn(move || {
        let had_warnings = Arc::new(AtomicBool::new(false));
        let reboot_required = Arc::new(AtomicBool::new(false));
        let mut child = match Command::new("pkexec")
            .args([
                "/usr/local/bin/legionix-installer",
                "--update",
                "--skip-gui-restart",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                log::warn!("apply-update: spawn failed: {e}");
                installer_finish(weak, false, false, false, &format!("spawn failed: {e}"));
                return;
            }
        };

        let stdout = child.stdout.take().expect("stdout piped");
        let stderr = child.stderr.take().expect("stderr piped");

        let w1 = weak.clone();
        let warnings1 = had_warnings.clone();
        let reboot1 = reboot_required.clone();
        let t1 = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if installer_warning_marker(&line) {
                    warnings1.store(true, Ordering::Relaxed);
                }
                if installer_reboot_marker(&line) {
                    reboot1.store(true, Ordering::Relaxed);
                }
                installer_ingest(w1.clone(), line);
            }
        });
        let w2 = weak.clone();
        let warnings2 = had_warnings.clone();
        let reboot2 = reboot_required.clone();
        let t2 = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if installer_warning_marker(&line) {
                    warnings2.store(true, Ordering::Relaxed);
                }
                if installer_reboot_marker(&line) {
                    reboot2.store(true, Ordering::Relaxed);
                }
                installer_ingest(w2.clone(), line);
            }
        });

        let _ = t1.join();
        let _ = t2.join();
        let status = child.wait();
        let ok = matches!(&status, Ok(s) if s.success());
        let detail = match status {
            Ok(s) => format!("exit {s}"),
            Err(e) => format!("wait err: {e}"),
        };
        installer_finish(
            weak,
            ok,
            had_warnings.load(Ordering::Relaxed),
            reboot_required.load(Ordering::Relaxed),
            &detail,
        );
    });
}

fn installer_warning_marker(line: &str) -> bool {
    line.strip_prefix("##WARN:")
        .is_some_and(|warning| !warning.is_empty())
}

fn installer_reboot_marker(line: &str) -> bool {
    line.strip_prefix("##REBOOT_REQUIRED:")
        .is_some_and(|reason| !reason.is_empty())
}

fn installer_ingest(weak: Weak<AppWindow>, line: String) {
    if installer_warning_marker(&line) || installer_reboot_marker(&line) {
        return;
    }
    if let Some(rest) = line.strip_prefix("##STEP:")
        && let Some((counter, key)) = rest.split_once(':')
        && let Some((n_s, t_s)) = counter.split_once('/')
        && let (Ok(n), Ok(total)) = (n_s.parse::<i32>(), t_s.parse::<i32>())
    {
        let key = key.to_string();
        let _ = weak.upgrade_in_event_loop(move |app| {
            use legionix_core::t;
            let label = t!(format!("installer.{key}")).into_owned();
            app.set_installer_step(n);
            app.set_installer_step_total(total);
            app.set_installer_step_label(label.clone().into());
            // Emit a visual divider into the log tail so the user can
            // trace phase boundaries in the running output — each new
            // command block lands under its own header row.
            let divider = format!("\n── [{n}/{total}] {label} ──");
            append_log(&app, &divider);
        });
        return;
    }
    let _ = weak.upgrade_in_event_loop(move |app| {
        append_log(&app, &line);
    });
}

/// Append the complete installer output. The dialog scrolls it instead of
/// truncating it, and its Copy button must be able to preserve the failure
/// context that often appears before the last 200 lines.
fn append_log(app: &AppWindow, line: &str) {
    let mut buf: String = app.get_installer_log().to_string();
    buf.push_str(line);
    buf.push('\n');
    app.set_installer_log(buf.into());
}

fn installer_finish(
    weak: Weak<AppWindow>,
    ok: bool,
    had_warnings: bool,
    reboot_required: bool,
    detail: &str,
) {
    let detail_owned = detail.to_string();
    let _ = weak.upgrade_in_event_loop(move |app| {
        use legionix_core::t;
        app.set_installer_finished(true);
        app.set_installer_ok(ok);
        app.set_installer_warning(had_warnings);
        app.set_installer_reboot_required(ok && reboot_required);
        if ok && had_warnings {
            let total = app.get_installer_step_total();
            app.set_installer_step(total);
            app.set_installer_step_label(t!("installer.finished_warning").into_owned().into());
            service::status_warning(&app, t!("settings.update_warning").into_owned());
        } else if ok {
            let total = app.get_installer_step_total();
            app.set_installer_step(total);
            if reboot_required {
                app.set_installer_step_label(t!("installer.reboot_required").into_owned().into());
                service::status_warning(&app, t!("installer.reboot_required").into_owned());
            } else {
                app.set_installer_step_label(t!("installer.finished_ok").into_owned().into());
                service::status_success(&app, t!("settings.update_success").into_owned());
            }
        } else {
            let msg = format!("{}: {}", t!("installer.failed"), detail_owned);
            app.set_installer_step_label(msg.into());
            service::status_error(&app, t!("status.error", detail = detail_owned).into_owned());
        }
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use slint::{ModelRc, VecModel};

    use crate::AppWindow;

    use super::{
        PendingPresetApply, automation_preset_at, camera_error_is_stable_unsupported,
        installer_reboot_marker, installer_warning_marker, normalized_fan_curve_edit,
        parse_fan_curve_apply_response, preset_editor_value, preset_preview_fan_curve,
        selected_custom_preset, sysinfo_clipboard_text, take_pending_preset_apply,
    };

    #[test]
    fn camera_capability_persists_only_stable_firmware_rejections() {
        assert!(camera_error_is_stable_unsupported(
            "firmware did not apply requested operation: camera_power"
        ));
        assert!(camera_error_is_stable_unsupported(
            "operation is not supported by this firmware: camera"
        ));
        assert!(!camera_error_is_stable_unsupported(
            "I/O timeout talking to daemon"
        ));
    }

    #[test]
    fn installer_warning_markers_are_not_plain_log_lines() {
        assert!(installer_warning_marker("##WARN:dkms"));
        assert!(!installer_warning_marker("##WARN:"));
        assert!(!installer_warning_marker("-> DKMS build failed"));
    }

    #[test]
    fn installer_reboot_markers_require_a_reason() {
        assert!(installer_reboot_marker("##REBOOT_REQUIRED:kernel_bridge"));
        assert!(!installer_reboot_marker("##REBOOT_REQUIRED:"));
        assert!(!installer_reboot_marker(
            "-> bridge already loaded; new module will activate after reboot"
        ));
    }

    #[test]
    fn system_information_clipboard_is_plain_key_value_text() {
        assert_eq!(
            sysinfo_clipboard_text([
                ("Kernel".to_string(), "6.18.0".to_string()),
                ("Session".to_string(), "Wayland / KDE".to_string()),
            ]),
            "Kernel: 6.18.0\nSession: Wayland / KDE"
        );
    }

    #[test]
    fn automation_preset_indices_skip_only_the_off_option() {
        let app = AppWindow::new().unwrap();
        app.set_automation_preset_options(ModelRc::new(VecModel::from(vec![
            "Off".into(),
            "opt".into(),
            "perf opt".into(),
        ])));

        assert_eq!(automation_preset_at(&app, 0), "");
        assert_eq!(automation_preset_at(&app, 1), "opt");
        assert_eq!(automation_preset_at(&app, 2), "perf opt");
    }

    #[test]
    fn fan_curve_point_edits_preserve_nondecreasing_order() {
        let initial = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        assert_eq!(
            normalized_fan_curve_edit(&initial, 2, 7).unwrap(),
            [1, 2, 7, 7, 7, 7, 7, 8, 9, 10]
        );
        assert_eq!(
            normalized_fan_curve_edit(&initial, 7, 3).unwrap(),
            [1, 2, 3, 3, 3, 3, 3, 3, 9, 10]
        );
        assert!(normalized_fan_curve_edit(&initial, 10, 5).is_none());
    }

    #[test]
    fn fan_curve_apply_requires_complete_structured_read_back() {
        let attrs = BTreeMap::from([("ppt_pl1_spl".into(), 65)]);
        let applied = serde_json::json!({
            "applied": true,
            "profile": "custom",
            "profile_changed": true,
            "observed_profile": "custom",
            "tunables": [
                {"attr": "ppt_pl1_spl", "value": 65, "status": "applied", "detail": ""}
            ],
            "fan_curve": "applied",
            "error": null,
            "rollback": []
        });
        let outcome = parse_fan_curve_apply_response(&applied.to_string(), &attrs).unwrap();
        assert!(outcome.profile_changed);
        assert_eq!(outcome.observed_profile, "custom");

        for broken in [
            serde_json::json!({
                "applied": false,
                "profile": "custom",
                "profile_changed": true,
                "observed_profile": "performance",
                "tunables": [],
                "fan_curve": "failed",
                "error": "fan curve read-back failed",
                "rollback": ["profile:performance"]
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "profile_changed": true,
                "observed_profile": "custom",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"}
                ],
                "fan_curve": "failed",
                "error": null,
                "rollback": []
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "profile_changed": true,
                "observed_profile": "custom",
                "tunables": [],
                "fan_curve": "applied",
                "error": null,
                "rollback": []
            }),
        ] {
            assert!(parse_fan_curve_apply_response(&broken.to_string(), &attrs).is_err());
        }
        assert!(parse_fan_curve_apply_response("not-json", &attrs).is_err());
    }

    #[test]
    fn fan_curve_apply_reports_custom_only_when_failed_transaction_left_it_active() {
        let failed = serde_json::json!({
            "applied": false,
            "profile": "custom",
            "profile_changed": true,
            "observed_profile": "custom",
            "tunables": [],
            "fan_curve": "failed",
            "error": "fan curve read-back failed",
            "rollback": ["profile_failed:busy"]
        });
        let error =
            parse_fan_curve_apply_response(&failed.to_string(), &BTreeMap::new()).unwrap_err();
        assert!(error.left_in_custom);
        assert_eq!(error.observed_profile.as_deref(), Some("custom"));
        assert!(error.detail.contains("fan curve read-back failed"));
    }

    #[test]
    fn partial_preset_uses_live_instead_of_previous_preview_value() {
        let attrs = BTreeMap::from([("ppt_pl1_spl".into(), 65)]);
        assert_eq!(preset_editor_value(&attrs, "ppt_pl1_spl", 40), 65);
        assert_eq!(preset_editor_value(&attrs, "gpu_temp", 82), 82);
    }

    #[test]
    fn preset_preview_prefers_its_curve_and_rejects_invalid_payloads() {
        let stored = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let fallback = [2, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        assert_eq!(
            preset_preview_fan_curve(Some(&stored), Some(fallback)),
            Some(stored)
        );
        assert_eq!(
            preset_preview_fan_curve(Some(&[1, 2, 3]), Some(fallback)),
            Some(fallback)
        );
        assert_eq!(
            preset_preview_fan_curve(None, Some(fallback)),
            Some(fallback)
        );
    }

    #[test]
    fn custom_profile_restore_prefers_desired_active_preset() {
        let preset = |name: &str| legionix_core::preset::Preset {
            name: name.into(),
            attrs: BTreeMap::new(),
            fan_table: None,
            fan_full_speed: None,
            tray_color: None,
        };
        let mut store = legionix_core::preset::Store {
            active: Some("Quiet".into()),
            effective_active: None,
            presets: vec![preset("Gaming"), preset("Quiet")],
        };
        assert_eq!(
            selected_custom_preset(&store).map(|preset| preset.name),
            Some("Quiet".into())
        );
        store.active = Some("Missing".into());
        assert_eq!(
            selected_custom_preset(&store).map(|preset| preset.name),
            Some("Gaming".into())
        );
    }

    #[test]
    fn clamp_request_keeps_its_payload_and_rejects_editor_races() {
        let attrs = BTreeMap::from([("ppt_pl1_spl".into(), 65)]);
        let pending = Mutex::new(Some(PendingPresetApply {
            name: "A".into(),
            attrs: attrs.clone(),
        }));
        let request = take_pending_preset_apply(&pending, "A")
            .expect("pending")
            .expect("same editor");
        assert_eq!(request.name, "A");
        assert_eq!(request.attrs, attrs);
        assert!(take_pending_preset_apply(&pending, "A").is_none());

        let pending = Mutex::new(Some(PendingPresetApply {
            name: "A".into(),
            attrs,
        }));
        assert_eq!(
            take_pending_preset_apply(&pending, "B")
                .expect("pending")
                .unwrap_err(),
            "A"
        );
        assert!(take_pending_preset_apply(&pending, "A").is_none());
    }
}
