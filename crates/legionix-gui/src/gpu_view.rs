//! Presentation of the GPU domain snapshot.
//!
//! The whole GUI's knowledge of graphics hardware passes through this module.
//! It fetches the daemon's domain snapshot, localizes the domain's advisory
//! codes and fills Slint properties. It contains no hardware reasoning: if a
//! statement is not in the snapshot, the GUI does not make it.

use legionix_api::gpu;
use legionix_client as client;
use legionix_core::gpu::{
    DgpuConsumerGroup, DgpuConsumerIdentity, DgpuConsumerInventory, DgpuConsumerProtection,
    DiscreteRecoveryOutcome, DiscreteRecoveryResult, ExpectationVerdict, GpuMode as CoreGpuMode,
    ModeRequest, ReconcileReport,
};
use legionix_core::i18n::Lang;
use legionix_core::t;
use slint::{Image, Model, ModelRc, SharedString, VecModel};

use crate::{AppWindow, DgpuConsumerEntry, NoticeEntry};

/// Notice tone shared with `SettingsNotice`: 0 muted, 1 info, 2 warning,
/// 3 error.
const TONE_INFO: i32 = 1;
const TONE_WARN: i32 = 2;

fn mode_label_raw(raw: u32, lang: Lang) -> String {
    let key = match raw {
        0 => "system.gpu_mode_hybrid",
        1 => "system.gpu_mode_igpu_only",
        2 => "system.gpu_mode_auto",
        3 => "system.gpu_mode_dgpu_only",
        _ => "system.gpu_mode_hybrid",
    };
    t!(key, locale = lang.code()).into_owned()
}

/// Localize a legacy command result while GPU reads migrate independently to
/// the typed API contract.
pub fn mode_label(mode: CoreGpuMode, lang: Lang) -> String {
    mode_label_raw(mode.raw(), lang)
}

fn api_mode_raw(mode: gpu::GpuMode) -> u32 {
    match mode {
        gpu::GpuMode::Hybrid => 0,
        gpu::GpuMode::IGpuOnly => 1,
        gpu::GpuMode::Auto => 2,
        gpu::GpuMode::DGpuOnly => 3,
    }
}

fn api_mode_label(mode: gpu::GpuMode, lang: Lang) -> String {
    mode_label_raw(api_mode_raw(mode), lang)
}

fn mode_icon(mode: gpu::GpuMode) -> Image {
    let svg: &[u8] = match mode {
        gpu::GpuMode::Hybrid => include_bytes!("../assets/icons/refresh-cw.svg"),
        gpu::GpuMode::IGpuOnly => include_bytes!("../assets/icons/cpu.svg"),
        gpu::GpuMode::Auto => include_bytes!("../assets/icons/activity.svg"),
        gpu::GpuMode::DGpuOnly => include_bytes!("../assets/icons/gpu.svg"),
    };
    Image::load_from_svg_data(svg).unwrap_or_default()
}

/// Localize one advisory. Every arm names the domain code, so a new code
/// cannot silently render as nothing.
fn advisory_notice(advisory: &gpu::Advisory, lang: Lang) -> (String, i32) {
    match advisory {
        gpu::Advisory::RebootRequiredForMode { mode } => (
            t!(
                "system.gpu_advisory_reboot_required",
                locale = lang.code(),
                mode = api_mode_label(*mode, lang)
            )
            .into_owned(),
            TONE_INFO,
        ),
        gpu::Advisory::DriverUnbound => (
            t!("system.gpu_advisory_driver_unbound", locale = lang.code()).into_owned(),
            TONE_WARN,
        ),
        gpu::Advisory::DiscreteOffByPolicy { mode } => (
            t!(
                "system.gpu_advisory_discrete_off_by_policy",
                locale = lang.code(),
                mode = api_mode_label(*mode, lang)
            )
            .into_owned(),
            TONE_INFO,
        ),
        gpu::Advisory::HdmiOnDiscrete => (
            t!("system.gpu_advisory_hdmi_on_discrete", locale = lang.code()).into_owned(),
            TONE_INFO,
        ),
        gpu::Advisory::DesktopOnDiscrete => (
            t!(
                "system.gpu_advisory_desktop_on_discrete",
                locale = lang.code()
            )
            .into_owned(),
            TONE_INFO,
        ),
        gpu::Advisory::BlacklistConflictsWithMode { mode } => (
            t!(
                "system.gpu_advisory_blacklist_conflict",
                locale = lang.code(),
                mode = api_mode_label(*mode, lang)
            )
            .into_owned(),
            TONE_WARN,
        ),
        gpu::Advisory::NvidiaFramebufferRecommended => (
            t!(
                "system.gpu_advisory_framebuffer_boot_vga",
                locale = lang.code()
            )
            .into_owned(),
            TONE_INFO,
        ),
        gpu::Advisory::StaleOutputHoldsDiscrete { outputs } => (
            t!(
                "system.gpu_stale_output",
                locale = lang.code(),
                outputs = outputs.join(", ")
            )
            .into_owned(),
            TONE_INFO,
        ),
        gpu::Advisory::ExpectationUnmet { requested, actual } => (
            t!(
                "system.gpu_advisory_expectation_unmet",
                locale = lang.code(),
                requested = api_mode_label(*requested, lang),
                actual = api_mode_label(*actual, lang)
            )
            .into_owned(),
            TONE_WARN,
        ),
    }
}

/// One line describing the discrete GPU's runtime reality, combining driver
/// binding with power state so the two can never be shown as contradicting
/// each other.
fn discrete_status(snapshot: &gpu::GpuSnapshot, lang: Lang) -> String {
    let Some(device) = snapshot
        .devices
        .iter()
        .find(|device| device.role == gpu::GpuRole::Discrete)
    else {
        return t!("system.dgpu_absent", locale = lang.code()).into_owned();
    };
    // Say why, not how. An unbound GPU has three very different causes and
    // only the last one is an anomaly, so name the cause the domain observed
    // instead of the mechanism it produced.
    let off_by_policy = snapshot.active_mode == Some(gpu::GpuMode::IGpuOnly);
    let awaiting_restart = snapshot
        .advisories
        .iter()
        .any(|advisory| matches!(advisory, gpu::Advisory::RebootRequiredForMode { .. }));
    let key = match (device.driver, device.power) {
        (gpu::DriverBinding::Unbound, _) if off_by_policy => "system.dgpu_state_off_by_policy",
        (gpu::DriverBinding::Unbound, _) if awaiting_restart => {
            "system.dgpu_state_awaiting_restart"
        }
        (gpu::DriverBinding::Unbound, _) => "system.dgpu_state_driverless",
        (gpu::DriverBinding::Unknown, _) => "system.dgpu_state_unknown",
        (gpu::DriverBinding::Bound, gpu::PowerState::Active) => "system.dgpu_state_active",
        (gpu::DriverBinding::Bound, gpu::PowerState::Suspended) => "system.dgpu_state_suspended",
        (gpu::DriverBinding::Bound, gpu::PowerState::Unknown) => "system.dgpu_state_unknown",
    };
    t!(key, locale = lang.code()).into_owned()
}

/// Read the snapshot from the daemon. Returns `None` when the daemon is not
/// reachable; callers then leave the previous state untouched.
pub fn fetch(scan_consumers: bool) -> Option<gpu::GpuSnapshot> {
    client::connect_typed()
        .and_then(|client| client.gpu_state(gpu::GpuStateQuery { scan_consumers }))
        .inspect_err(|error| log::warn!("GPU state unavailable: {error}"))
        .ok()
        .map(|response| response.snapshot)
}

/// Ask the daemon for a mode and return the outcome.
pub fn request_mode(mode: CoreGpuMode) -> Result<ModeRequest, String> {
    let proxy = client::connect().ok_or_else(|| t!("status.daemon_not_running").into_owned())?;
    let json = proxy
        .request_gpu_mode(mode.raw())
        .map_err(|error| error.to_string())?;
    serde_json::from_str(&json).map_err(|error| format!("unreadable mode outcome: {error}"))
}

/// Ask the daemon to restore discrete graphics through its single
/// domain-owned recovery flow and return the structured, verified outcome.
/// Callers decide how to present failures; transport and parsing details must
/// never become user-facing hardware explanations.
pub fn enable_discrete_graphics() -> Result<DiscreteRecoveryResult, String> {
    let proxy = client::connect().ok_or_else(|| "GPU service unavailable".to_owned())?;
    let json = proxy
        .enable_discrete_graphics()
        .map_err(|error| error.to_string())?;
    serde_json::from_str(&json)
        .map_err(|error| format!("unreadable discrete graphics recovery outcome: {error}"))
}

/// Localized summary of the daemon-verified recovery result.
pub fn discrete_recovery_outcome_text(result: &DiscreteRecoveryResult, lang: Lang) -> String {
    let key = match result.outcome {
        DiscreteRecoveryOutcome::EnabledNow => "system.dgpu_enable_complete",
        DiscreteRecoveryOutcome::RebootRequired => "system.dgpu_enable_reboot_required",
        DiscreteRecoveryOutcome::Partial => "system.dgpu_enable_partial",
    };
    t!(key, locale = lang.code()).into_owned()
}

/// Generic localized presentation for a transport or decoding failure. The
/// detailed error remains in logs instead of leaking D-Bus or adapter wording.
pub fn discrete_recovery_error_text(lang: Lang) -> String {
    t!("system.dgpu_enable_failed", locale = lang.code()).into_owned()
}

/// Ask the daemon to reconcile and return the report.
pub fn reconcile() -> Result<ReconcileReport, String> {
    let proxy = client::connect().ok_or_else(|| t!("status.daemon_not_running").into_owned())?;
    let json = proxy.reconcile_gpu().map_err(|error| error.to_string())?;
    serde_json::from_str(&json).map_err(|error| format!("unreadable reconcile report: {error}"))
}

/// Read the detailed daemon-verified dGPU holder inventory. This is
/// deliberately separate from `GpuState`: command lines and open nodes stay
/// behind the authenticated D-Bus method.
pub fn detailed_consumers() -> Result<DgpuConsumerInventory, String> {
    let proxy = client::connect().ok_or_else(|| t!("status.daemon_not_running").into_owned())?;
    let json = proxy
        .detailed_dgpu_consumers()
        .map_err(|error| error.to_string())?;
    serde_json::from_str(&json)
        .map_err(|error| format!("unreadable dGPU holder inventory: {error}"))
}

/// Ask daemon to gracefully close one previously displayed app identity.
/// `true` means the daemon delivered SIGTERM through a pidfd; it is not a
/// claim that all dGPU fds have already been released.
pub fn terminate_consumer(identity_json: &str) -> Result<bool, String> {
    let proxy = client::connect().ok_or_else(|| t!("status.daemon_not_running").into_owned())?;
    let response = proxy
        .terminate_dgpu_consumer(identity_json)
        .map_err(|error| error.to_string())?;
    Ok(response_has_signalled(&response))
}

/// Ask daemon to close only the exact batch the user confirmed in the dialog.
pub fn terminate_consumers(identity_json: &str) -> Result<bool, String> {
    let proxy = client::connect().ok_or_else(|| t!("status.daemon_not_running").into_owned())?;
    let response = proxy
        .terminate_dgpu_consumers(identity_json)
        .map_err(|error| error.to_string())?;
    Ok(response_has_signalled(&response))
}

fn response_has_signalled(response: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(response)
        .ok()
        .and_then(|value| value.get("outcomes").cloned())
        .and_then(|outcomes| outcomes.as_array().cloned())
        .is_some_and(|outcomes| {
            outcomes.iter().any(|outcome| {
                outcome.get("status").and_then(serde_json::Value::as_str) == Some("signalled")
            })
        })
}

fn protection_text(protection: DgpuConsumerProtection, lang: Lang) -> String {
    let key = match protection {
        DgpuConsumerProtection::ScanIncomplete => "system.dgpu_protection_scan_incomplete",
        DgpuConsumerProtection::MissingProcessFacts => "system.dgpu_protection_missing_facts",
        DgpuConsumerProtection::AmbiguousParentChain => "system.dgpu_protection_ambiguous",
        DgpuConsumerProtection::ForeignUser => "system.dgpu_protection_foreign_user",
        DgpuConsumerProtection::RootOwned => "system.dgpu_protection_root_owned",
        DgpuConsumerProtection::SessionOrSystemProcess => "system.dgpu_protection_system",
        DgpuConsumerProtection::CallerProcess => "system.dgpu_protection_caller",
    };
    t!(key, locale = lang.code()).into_owned()
}

fn quote_command_arg(arg: &str) -> String {
    if arg.is_empty() {
        return "''".into();
    }
    if arg
        .chars()
        .any(|character| character.is_whitespace() || matches!(character, '\'' | '"' | '\\'))
    {
        format!("'{}'", arg.replace('\'', "'\"'\"'"))
    } else {
        arg.to_owned()
    }
}

fn holder_pids(group: &DgpuConsumerGroup, unavailable: &str) -> String {
    let values: Vec<String> = group
        .holders
        .iter()
        .map(|holder| format!("{} ({})", holder.pid, holder.name))
        .collect();
    if values.is_empty() {
        unavailable.into()
    } else {
        values.join(", ")
    }
}

fn open_nodes(group: &DgpuConsumerGroup, unavailable: &str) -> String {
    let values: Vec<String> = group
        .holders
        .iter()
        .flat_map(|holder| {
            holder
                .open_nodes
                .iter()
                .map(move |node| format!("{}: {} (fd {})", holder.pid, node.target, node.fd))
        })
        .collect();
    if values.is_empty() {
        unavailable.into()
    } else {
        values.join("\n")
    }
}

fn entry_from_group(group: &DgpuConsumerGroup, lang: Lang) -> DgpuConsumerEntry {
    let unavailable = t!("system.dgpu_value_unavailable", locale = lang.code()).into_owned();
    let command = group
        .command
        .as_ref()
        .map(|arguments| {
            arguments
                .iter()
                .map(|argument| quote_command_arg(argument))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let token = group
        .identity
        .as_ref()
        .filter(|_| group.protection.is_none())
        .and_then(|identity| serde_json::to_string(identity).ok())
        .unwrap_or_default();
    let can_close = !token.is_empty();
    DgpuConsumerEntry {
        token: token.into(),
        name: group.name.clone().into(),
        pid: group.root_pid as i32,
        executable: group
            .executable
            .clone()
            .unwrap_or_else(|| unavailable.clone())
            .into(),
        command: command.clone().into(),
        has_command: !command.is_empty(),
        cgroup: group
            .cgroup
            .as_ref()
            .filter(|paths| !paths.is_empty())
            .map(|paths| paths.join("\n"))
            .unwrap_or_else(|| unavailable.clone())
            .into(),
        holder_pids: holder_pids(group, &unavailable).into(),
        open_nodes: open_nodes(group, &unavailable).into(),
        protection_reason: group
            .protection
            .map(|protection| protection_text(protection, lang))
            .unwrap_or_default()
            .into(),
        can_close,
    }
}

/// Render the detailed inventory without changing the summary carried by the
/// public GPU snapshot. A protected group always lands in the read-only tab.
pub fn apply_detailed_consumers(app: &AppWindow, inventory: &DgpuConsumerInventory, lang: Lang) {
    let mut user = Vec::new();
    let mut system = Vec::new();
    app.set_dgpu_consumers_scan_complete(inventory.scan_complete);
    for group in &inventory.groups {
        let entry = entry_from_group(group, lang);
        if group.protection.is_none() && entry.can_close {
            user.push(entry);
        } else {
            system.push(entry);
        }
    }
    app.set_dgpu_user_consumers(ModelRc::new(VecModel::from(user)));
    app.set_dgpu_system_consumers(ModelRc::new(VecModel::from(system)));
}

/// Serialize exactly the entries currently shown as closeable. The daemon
/// independently revalidates each one, so this is selection data, not trust.
pub fn closeable_identity_batch(app: &AppWindow) -> Result<String, String> {
    let identities = app
        .get_dgpu_user_consumers()
        .iter()
        .filter(|entry| entry.can_close && !entry.token.is_empty())
        .map(|entry| serde_json::from_str::<DgpuConsumerIdentity>(&entry.token))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("invalid dGPU identity in dialog: {error}"))?;
    serde_json::to_string(&identities)
        .map_err(|error| format!("could not encode dGPU application identities: {error}"))
}

/// Localized sentence for a completed mode request.
pub fn outcome_text(outcome: &ModeRequest, lang: Lang) -> String {
    match outcome {
        ModeRequest::AlreadyActive { mode } => t!(
            "system.gpu_mode_already_active",
            locale = lang.code(),
            mode = mode_label(*mode, lang)
        )
        .into_owned(),
        ModeRequest::Applied { mode } => t!(
            "system.gpu_mode_applied_now",
            locale = lang.code(),
            mode = mode_label(*mode, lang)
        )
        .into_owned(),
        ModeRequest::RebootRequired { mode } => t!(
            "system.gpu_mode_needs_reboot",
            locale = lang.code(),
            mode = mode_label(*mode, lang)
        )
        .into_owned(),
    }
}

/// Whether the outcome asks the user to restart.
pub fn outcome_offers_reboot(outcome: &ModeRequest) -> bool {
    matches!(outcome, ModeRequest::RebootRequired { .. })
}

/// Localized summary of a reconciliation, or `None` when nothing happened.
pub fn reconcile_text(report: &ReconcileReport, lang: Lang) -> Option<String> {
    match &report.expectation {
        Some(ExpectationVerdict::Met { mode }) => Some(
            t!(
                "system.gpu_reconcile_met",
                locale = lang.code(),
                mode = mode_label(*mode, lang)
            )
            .into_owned(),
        ),
        Some(ExpectationVerdict::Unmet { requested, actual }) => Some(
            t!(
                "system.gpu_advisory_expectation_unmet",
                locale = lang.code(),
                requested = mode_label(*requested, lang),
                actual = mode_label(*actual, lang)
            )
            .into_owned(),
        ),
        // Pending means the restart has not happened yet; the advisory list
        // already says a reboot is required, so this adds nothing.
        Some(ExpectationVerdict::Pending { .. }) | None => None,
    }
}

/// Push the snapshot into the window's properties.
///
/// Logs one line whenever the advisory set changes, so a support bundle shows
/// exactly what the user was being told without flooding on every refresh.
pub fn apply(app: &AppWindow, snapshot: &gpu::GpuSnapshot, lang: Lang) {
    app.set_gpu_state_available(true);
    app.set_can_enable_discrete_graphics(
        snapshot
            .discrete_recovery
            .as_ref()
            .is_some_and(|state| state.can_enable_discrete_graphics),
    );
    log_state_change(snapshot);
    let modes = &snapshot.supported_modes;
    app.set_bridge_available(!modes.is_empty());
    app.set_gpu_mode_options(ModelRc::new(VecModel::from(
        modes
            .iter()
            .map(|mode| api_mode_raw(*mode) as i32)
            .collect::<Vec<_>>(),
    )));
    app.set_gpu_mode_option_labels(ModelRc::new(VecModel::from(
        modes
            .iter()
            .map(|mode| SharedString::from(api_mode_label(*mode, lang)))
            .collect::<Vec<_>>(),
    )));
    app.set_gpu_mode_option_icons(ModelRc::new(VecModel::from(
        modes
            .iter()
            .map(|mode| mode_icon(*mode))
            .collect::<Vec<_>>(),
    )));
    // Set the model before the selection: Slint resets a dropdown's index when
    // its model is replaced.
    if let Some(active) = snapshot.active_mode {
        app.set_gpu_mode(api_mode_raw(active) as i32);
    }
    app.set_gpu_mode_index(
        snapshot
            .active_mode
            .and_then(|active| modes.iter().position(|mode| *mode == active))
            .unwrap_or(0) as i32,
    );

    let notices: Vec<NoticeEntry> = snapshot
        .advisories
        .iter()
        .map(|advisory| {
            let (text, tone) = advisory_notice(advisory, lang);
            NoticeEntry {
                text: text.into(),
                tone,
            }
        })
        .collect();
    app.set_gpu_advisories(ModelRc::new(VecModel::from(notices)));
    // The restart affordance follows from state, not from having just clicked:
    // a request made in an earlier GUI session must still offer it.
    app.set_gpu_reboot_pending(
        snapshot
            .advisories
            .iter()
            .any(|advisory| matches!(advisory, gpu::Advisory::RebootRequiredForMode { .. })),
    );

    let discrete = snapshot
        .devices
        .iter()
        .find(|device| device.role == gpu::GpuRole::Discrete);
    let integrated = snapshot
        .devices
        .iter()
        .find(|device| device.role == gpu::GpuRole::Integrated);
    app.set_has_dgpu(discrete.is_some());
    app.set_has_nvidia_dgpu(
        discrete.is_some_and(|device| device.vendor.eq_ignore_ascii_case("NVIDIA")),
    );
    app.set_has_igpu(integrated.is_some());
    app.set_dgpu_status_text(discrete_status(snapshot, lang).into());
    app.set_dgpu_deactivation_supported(snapshot.deactivation_supported);
    app.set_nvidia_loaded(!snapshot.driver.modules_loaded.is_empty());
    app.set_nvidia_boot_blacklisted(snapshot.driver.blocked_at_boot);
    app.set_nvidia_framebuffer_boot_vga_only(snapshot.framebuffer_boot_vga_only);
    let stale = snapshot
        .advisories
        .iter()
        .any(|advisory| matches!(advisory, gpu::Advisory::StaleOutputHoldsDiscrete { .. }));
    app.set_stale_output_holds_discrete(stale);

    // The domain already decided whether removal is possible; mirroring that
    // rule here is what made the button and the daemon disagree.
    app.set_nvidia_unload_blocked(driver_removal_blocked(snapshot));

    apply_consumers(app, snapshot);
}

/// Only replace the consumer inventory when the snapshot actually carried one.
///
/// The snapshot states that explicitly: inferring it from an empty list meant a
/// successful rescan could never clear stale holders, while a scan-free refresh
/// silently cleared a real list.
fn apply_consumers(app: &AppWindow, snapshot: &gpu::GpuSnapshot) {
    if !snapshot.consumers_scanned {
        return;
    }
    let mut user: Vec<String> = snapshot
        .consumers
        .iter()
        .filter(|consumer| !consumer.system_owned)
        .map(|consumer| consumer.name.clone())
        .collect();
    let mut system: Vec<String> = snapshot
        .consumers
        .iter()
        .filter(|consumer| consumer.system_owned)
        .map(|consumer| consumer.name.clone())
        .collect();
    for list in [&mut user, &mut system] {
        list.sort();
        list.dedup();
    }
    app.set_has_dgpu_consumers(!user.is_empty());
    app.set_dgpu_consumers_text(compact_list(&user).into());
    app.set_has_system_dgpu_consumers(!system.is_empty());
    app.set_system_dgpu_consumers_text(compact_list(&system).into());
}

fn compact_list(names: &[String]) -> String {
    names.join(", ")
}

/// The typed contract distinguishes an explicit domain allow from an omitted
/// gate. This is deliberately fail-closed: a mixed/partial daemon response
/// must not turn a potentially session-breaking driver action back on.
fn driver_removal_blocked(snapshot: &gpu::GpuSnapshot) -> bool {
    !snapshot.driver_removal_observed || snapshot.driver_removal_block.is_some()
}

/// Report a changed GPU picture once, not on every refresh.
fn log_state_change(snapshot: &gpu::GpuSnapshot) {
    use std::sync::Mutex;
    static LAST: Mutex<Option<String>> = Mutex::new(None);
    let state = format!(
        "mode={:?}; advisories={:?}; devices=[{}]",
        snapshot.active_mode,
        snapshot
            .advisories
            .iter()
            .map(|advisory| format!("{advisory:?}"))
            .collect::<Vec<_>>(),
        snapshot
            .devices
            .iter()
            .map(|device| format!("{} {:?} {:?}", device.address, device.driver, device.power))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let Ok(mut last) = LAST.lock() else { return };
    if last.as_deref() != Some(state.as_str()) {
        log::info!("GPU view: {state}");
        *last = Some(state);
    }
}

/// Refresh GPU state from the daemon on a worker thread.
pub fn refresh(weak: slint::Weak<AppWindow>, scan_consumers: bool) {
    std::thread::spawn(move || {
        let Some(snapshot) = fetch(scan_consumers) else {
            let _ = weak.upgrade_in_event_loop(|app| {
                app.set_gpu_state_available(false);
                // Eligibility is a fresh domain verdict. If the snapshot is
                // unavailable, fail closed instead of leaving stale recovery
                // or driver-unload actions visible.
                app.set_can_enable_discrete_graphics(false);
                app.set_nvidia_unload_blocked(true);
            });
            return;
        };
        let _ = weak.upgrade_in_event_loop(move |app| {
            let lang = crate::i18n::effective_lang();
            apply(&app, &snapshot, lang);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use legionix_api::gpu::{
        Advisory as ApiAdvisory, DriverBinding as ApiDriverBinding,
        DriverRemovalBlock as ApiDriverRemovalBlock, DriverStatus as ApiDriverStatus,
        GpuDevice as ApiGpuDevice, GpuMode as ApiGpuMode, GpuRole as ApiGpuRole,
        GpuSnapshot as ApiGpuSnapshot, PowerState as ApiPowerState,
    };
    use legionix_core::gpu::{
        DgpuConsumerGroup, DgpuHolderDetail, DgpuOpenNodeDetail, GpuMode as CoreGpuMode,
    };

    fn snapshot(devices: Vec<ApiGpuDevice>) -> ApiGpuSnapshot {
        ApiGpuSnapshot {
            supported_modes: vec![
                ApiGpuMode::Hybrid,
                ApiGpuMode::IGpuOnly,
                ApiGpuMode::Auto,
                ApiGpuMode::DGpuOnly,
            ],
            active_mode: Some(ApiGpuMode::Hybrid),
            deactivation_supported: true,
            devices,
            outputs: Vec::new(),
            driver: ApiDriverStatus::default(),
            consumers: Vec::new(),
            consumers_scanned: true,
            framebuffer_boot_vga_only: true,
            discrete_recovery: None,
            expectation: None,
            driver_removal_observed: true,
            driver_removal_block: None,
            advisories: Vec::new(),
        }
    }

    fn discrete(driver: ApiDriverBinding, power: ApiPowerState) -> ApiGpuDevice {
        ApiGpuDevice {
            address: "0000:01:00.0".into(),
            role: ApiGpuRole::Discrete,
            vendor: "NVIDIA".into(),
            model: None,
            driver,
            power,
            boot_display_owner: false,
        }
    }

    #[test]
    fn driver_binding_wins_over_power_state_in_the_status_line() {
        let lang = Lang::En;
        // Powered but driverless must not read as healthy.
        let driverless = snapshot(vec![discrete(
            ApiDriverBinding::Unbound,
            ApiPowerState::Active,
        )]);
        let active = snapshot(vec![discrete(
            ApiDriverBinding::Bound,
            ApiPowerState::Active,
        )]);
        let suspended = snapshot(vec![discrete(
            ApiDriverBinding::Bound,
            ApiPowerState::Suspended,
        )]);
        assert_ne!(
            discrete_status(&driverless, lang),
            discrete_status(&active, lang)
        );
        assert_ne!(
            discrete_status(&active, lang),
            discrete_status(&suspended, lang)
        );
        assert_eq!(
            discrete_status(&snapshot(Vec::new()), lang),
            t!("system.dgpu_absent", locale = "en").into_owned()
        );
    }

    #[test]
    fn an_unbound_gpu_names_its_cause_rather_than_the_mechanism() {
        let lang = Lang::En;
        let base = snapshot(vec![discrete(
            ApiDriverBinding::Unbound,
            ApiPowerState::Active,
        )]);

        let mut policy = base.clone();
        policy.active_mode = Some(ApiGpuMode::IGpuOnly);

        let mut pending = base.clone();
        pending.advisories = vec![ApiAdvisory::RebootRequiredForMode {
            mode: ApiGpuMode::Hybrid,
        }];

        let policy_text = discrete_status(&policy, lang);
        let pending_text = discrete_status(&pending, lang);
        let anomaly_text = discrete_status(&base, lang);
        // Three causes, three different sentences.
        assert_ne!(policy_text, pending_text);
        assert_ne!(pending_text, anomaly_text);
        assert_ne!(policy_text, anomaly_text);
    }

    #[test]
    fn missing_driver_removal_observation_keeps_the_action_blocked() {
        let allowed = snapshot(Vec::new());
        assert!(!driver_removal_blocked(&allowed));

        let mut incomplete = allowed;
        incomplete.driver_removal_observed = false;
        assert!(driver_removal_blocked(&incomplete));

        let mut unverified = snapshot(Vec::new());
        unverified.driver_removal_block = Some(ApiDriverRemovalBlock::HoldersUnverified);
        assert!(driver_removal_blocked(&unverified));
    }

    #[test]
    fn every_advisory_code_renders_a_non_empty_notice() {
        let lang = Lang::En;
        for advisory in [
            ApiAdvisory::RebootRequiredForMode {
                mode: ApiGpuMode::IGpuOnly,
            },
            ApiAdvisory::DriverUnbound,
            ApiAdvisory::DiscreteOffByPolicy {
                mode: ApiGpuMode::IGpuOnly,
            },
            ApiAdvisory::HdmiOnDiscrete,
            ApiAdvisory::DesktopOnDiscrete,
            ApiAdvisory::BlacklistConflictsWithMode {
                mode: ApiGpuMode::Hybrid,
            },
            ApiAdvisory::NvidiaFramebufferRecommended,
            ApiAdvisory::ExpectationUnmet {
                requested: ApiGpuMode::DGpuOnly,
                actual: ApiGpuMode::Hybrid,
            },
        ] {
            let (text, tone) = advisory_notice(&advisory, lang);
            assert!(!text.is_empty(), "{advisory:?}");
            assert!(!text.contains("system.gpu_advisory"), "{text}");
            assert!((TONE_INFO..=3).contains(&tone), "{advisory:?}");
        }
    }

    #[test]
    fn only_a_reboot_required_outcome_offers_a_restart() {
        assert!(outcome_offers_reboot(&ModeRequest::RebootRequired {
            mode: CoreGpuMode::IGpuOnly
        }));
        assert!(!outcome_offers_reboot(&ModeRequest::Applied {
            mode: CoreGpuMode::Auto
        }));
        assert!(!outcome_offers_reboot(&ModeRequest::AlreadyActive {
            mode: CoreGpuMode::Hybrid
        }));
    }

    #[test]
    fn outcome_sentences_differ_per_variant_and_name_the_mode() {
        let lang = Lang::En;
        let applied = outcome_text(
            &ModeRequest::Applied {
                mode: CoreGpuMode::Auto,
            },
            lang,
        );
        let reboot = outcome_text(
            &ModeRequest::RebootRequired {
                mode: CoreGpuMode::IGpuOnly,
            },
            lang,
        );
        let noop = outcome_text(
            &ModeRequest::AlreadyActive {
                mode: CoreGpuMode::Hybrid,
            },
            lang,
        );
        assert!(applied.contains(&mode_label(CoreGpuMode::Auto, lang)));
        assert!(reboot.contains(&mode_label(CoreGpuMode::IGpuOnly, lang)));
        assert!(noop.contains(&mode_label(CoreGpuMode::Hybrid, lang)));
        assert_ne!(applied, reboot);
        assert_ne!(applied, noop);
    }

    #[test]
    fn same_uid_system_entry_shows_diagnostic_pids_without_a_close_token() {
        let entry = entry_from_group(
            &DgpuConsumerGroup {
                identity: None,
                root_pid: 4421,
                uid: None,
                name: "kwin_wayland".into(),
                executable: None,
                command: None,
                cgroup: None,
                holders: vec![DgpuHolderDetail {
                    pid: 4421,
                    start_time_ticks: None,
                    name: "kwin_wayland".into(),
                    open_nodes: Vec::<DgpuOpenNodeDetail>::new(),
                }],
                protection: Some(DgpuConsumerProtection::SessionOrSystemProcess),
            },
            Lang::En,
        );

        assert_eq!(entry.pid, 4421);
        assert_eq!(entry.holder_pids, "4421 (kwin_wayland)");
        assert!(entry.token.is_empty());
        assert!(!entry.can_close);
        assert!(!entry.protection_reason.is_empty());
    }
}
