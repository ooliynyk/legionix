//! Presentation of the GPU domain snapshot.
//!
//! The whole GUI's knowledge of graphics hardware passes through this module.
//! It fetches the daemon's domain snapshot, localizes the domain's advisory
//! codes and fills Slint properties. It contains no hardware reasoning: if a
//! statement is not in the snapshot, the GUI does not make it.

use legionix_client as client;
use legionix_core::gpu::{
    Advisory, DgpuConsumerGroup, DgpuConsumerIdentity, DgpuConsumerInventory,
    DgpuConsumerProtection, DiscreteRecoveryOutcome, DiscreteRecoveryResult, DriverBinding,
    ExpectationVerdict, GpuMode, GpuSnapshot, ModeRequest, PowerState, ReconcileReport,
};
use legionix_core::i18n::Lang;
use legionix_core::t;
use slint::{Image, Model, ModelRc, SharedString, VecModel};

use crate::{AppWindow, DgpuConsumerEntry, NoticeEntry};

/// Notice tone shared with `SettingsNotice`: 0 muted, 1 info, 2 warning,
/// 3 error.
const TONE_INFO: i32 = 1;
const TONE_WARN: i32 = 2;

pub fn mode_label(mode: GpuMode, lang: Lang) -> String {
    let key = match mode {
        GpuMode::Hybrid => "system.gpu_mode_hybrid",
        GpuMode::IGpuOnly => "system.gpu_mode_igpu_only",
        GpuMode::Auto => "system.gpu_mode_auto",
        GpuMode::DGpuOnly => "system.gpu_mode_dgpu_only",
    };
    t!(key, locale = lang.code()).into_owned()
}

fn mode_icon(mode: GpuMode) -> Image {
    let svg: &[u8] = match mode {
        GpuMode::Hybrid => include_bytes!("../assets/icons/refresh-cw.svg"),
        GpuMode::IGpuOnly => include_bytes!("../assets/icons/cpu.svg"),
        GpuMode::Auto => include_bytes!("../assets/icons/activity.svg"),
        GpuMode::DGpuOnly => include_bytes!("../assets/icons/gpu.svg"),
    };
    Image::load_from_svg_data(svg).unwrap_or_default()
}

/// Localize one advisory. Every arm names the domain code, so a new code
/// cannot silently render as nothing.
fn advisory_notice(advisory: &Advisory, lang: Lang) -> (String, i32) {
    match advisory {
        Advisory::RebootRequiredForMode { mode } => (
            t!(
                "system.gpu_advisory_reboot_required",
                locale = lang.code(),
                mode = mode_label(*mode, lang)
            )
            .into_owned(),
            TONE_INFO,
        ),
        Advisory::DriverUnbound => (
            t!("system.gpu_advisory_driver_unbound", locale = lang.code()).into_owned(),
            TONE_WARN,
        ),
        Advisory::DiscreteOffByPolicy { mode } => (
            t!(
                "system.gpu_advisory_discrete_off_by_policy",
                locale = lang.code(),
                mode = mode_label(*mode, lang)
            )
            .into_owned(),
            TONE_INFO,
        ),
        Advisory::HdmiOnDiscrete => (
            t!("system.gpu_advisory_hdmi_on_discrete", locale = lang.code()).into_owned(),
            TONE_INFO,
        ),
        Advisory::DesktopOnDiscrete => (
            t!(
                "system.gpu_advisory_desktop_on_discrete",
                locale = lang.code()
            )
            .into_owned(),
            TONE_INFO,
        ),
        Advisory::BlacklistConflictsWithMode { mode } => (
            t!(
                "system.gpu_advisory_blacklist_conflict",
                locale = lang.code(),
                mode = mode_label(*mode, lang)
            )
            .into_owned(),
            TONE_WARN,
        ),
        Advisory::NvidiaFramebufferRecommended => (
            t!(
                "system.gpu_advisory_framebuffer_boot_vga",
                locale = lang.code()
            )
            .into_owned(),
            TONE_INFO,
        ),
        Advisory::StaleOutputHoldsDiscrete { outputs } => (
            t!(
                "system.gpu_stale_output",
                locale = lang.code(),
                outputs = outputs.join(", ")
            )
            .into_owned(),
            TONE_INFO,
        ),
        Advisory::ExpectationUnmet { requested, actual } => (
            t!(
                "system.gpu_advisory_expectation_unmet",
                locale = lang.code(),
                requested = mode_label(*requested, lang),
                actual = mode_label(*actual, lang)
            )
            .into_owned(),
            TONE_WARN,
        ),
    }
}

/// One line describing the discrete GPU's runtime reality, combining driver
/// binding with power state so the two can never be shown as contradicting
/// each other.
fn discrete_status(snapshot: &GpuSnapshot, lang: Lang) -> String {
    let Some(device) = snapshot.discrete() else {
        return t!("system.dgpu_absent", locale = lang.code()).into_owned();
    };
    // Say why, not how. An unbound GPU has three very different causes and
    // only the last one is an anomaly, so name the cause the domain observed
    // instead of the mechanism it produced.
    let off_by_policy = snapshot
        .active_mode
        .is_some_and(|mode| !mode.keeps_discrete());
    let awaiting_restart = snapshot
        .advisories
        .iter()
        .any(|advisory| matches!(advisory, Advisory::RebootRequiredForMode { .. }));
    let key = match (device.driver, device.power) {
        (DriverBinding::Unbound, _) if off_by_policy => "system.dgpu_state_off_by_policy",
        (DriverBinding::Unbound, _) if awaiting_restart => "system.dgpu_state_awaiting_restart",
        (DriverBinding::Unbound, _) => "system.dgpu_state_driverless",
        (DriverBinding::Unknown, _) => "system.dgpu_state_unknown",
        (DriverBinding::Bound, PowerState::Active) => "system.dgpu_state_active",
        (DriverBinding::Bound, PowerState::Suspended) => "system.dgpu_state_suspended",
        (DriverBinding::Bound, PowerState::Unknown) => "system.dgpu_state_unknown",
    };
    t!(key, locale = lang.code()).into_owned()
}

/// Read the snapshot from the daemon. Returns `None` when the daemon is not
/// reachable; callers then leave the previous state untouched.
pub fn fetch(scan_consumers: bool) -> Option<GpuSnapshot> {
    let proxy = client::connect()?;
    let json = proxy
        .gpu_state(scan_consumers)
        .inspect_err(|error| log::warn!("GPU state unavailable: {error}"))
        .ok()?;
    serde_json::from_str(&json)
        .inspect_err(|error| log::warn!("GPU state could not be parsed: {error}"))
        .ok()
}

/// Ask the daemon for a mode and return the outcome.
pub fn request_mode(mode: GpuMode) -> Result<ModeRequest, String> {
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
pub fn apply(app: &AppWindow, snapshot: &GpuSnapshot, lang: Lang) {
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
            .map(|mode| mode.raw() as i32)
            .collect::<Vec<_>>(),
    )));
    app.set_gpu_mode_option_labels(ModelRc::new(VecModel::from(
        modes
            .iter()
            .map(|mode| SharedString::from(mode_label(*mode, lang)))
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
        app.set_gpu_mode(active.raw() as i32);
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
            .any(|advisory| matches!(advisory, Advisory::RebootRequiredForMode { .. })),
    );

    app.set_has_dgpu(snapshot.discrete().is_some());
    app.set_has_nvidia_dgpu(
        snapshot
            .discrete()
            .is_some_and(|device| device.vendor.eq_ignore_ascii_case("NVIDIA")),
    );
    app.set_has_igpu(snapshot.integrated().is_some());
    app.set_dgpu_status_text(discrete_status(snapshot, lang).into());
    app.set_dgpu_deactivation_supported(snapshot.deactivation_supported);
    app.set_nvidia_loaded(snapshot.driver.loaded());
    app.set_nvidia_boot_blacklisted(snapshot.driver.blocked_at_boot);
    app.set_nvidia_framebuffer_boot_vga_only(snapshot.framebuffer_boot_vga_only);
    // The action is offered only where the domain saw a stuck output AND a
    // supervisor exists to bring the compositor back. Both halves are facts,
    // not preferences, so neither is cached across refreshes.
    let stale = snapshot
        .advisories
        .iter()
        .any(|advisory| matches!(advisory, Advisory::StaleOutputHoldsDiscrete { .. }));
    app.set_stale_output_holds_discrete(stale);
    app.set_compositor_restart_available(stale && crate::display_session::restart_offer_ready());

    // The domain already decided whether removal is possible; mirroring that
    // rule here is what made the button and the daemon disagree.
    app.set_nvidia_unload_blocked(snapshot.driver_removal_block.is_some());

    apply_consumers(app, snapshot);
}

/// Only replace the consumer inventory when the snapshot actually carried one.
///
/// The snapshot states that explicitly: inferring it from an empty list meant a
/// successful rescan could never clear stale holders, while a scan-free refresh
/// silently cleared a real list.
fn apply_consumers(app: &AppWindow, snapshot: &GpuSnapshot) {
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

/// Report a changed GPU picture once, not on every refresh.
fn log_state_change(snapshot: &GpuSnapshot) {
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
                // unavailable, fail closed instead of leaving a stale
                // recovery action visible.
                app.set_can_enable_discrete_graphics(false);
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
    use legionix_core::gpu::{
        DgpuConsumerGroup, DgpuHolderDetail, DgpuOpenNodeDetail, DriverStatus, GpuDevice, GpuRole,
    };

    fn snapshot(devices: Vec<GpuDevice>) -> GpuSnapshot {
        GpuSnapshot {
            supported_modes: GpuMode::ALL.to_vec(),
            active_mode: Some(GpuMode::Hybrid),
            deactivation_supported: true,
            devices,
            outputs: Vec::new(),
            driver: DriverStatus::default(),
            consumers: Vec::new(),
            consumers_scanned: true,
            framebuffer_boot_vga_only: true,
            discrete_recovery: None,
            expectation: None,
            driver_removal_block: None,
            advisories: Vec::new(),
        }
    }

    fn discrete(driver: DriverBinding, power: PowerState) -> GpuDevice {
        GpuDevice {
            address: "0000:01:00.0".into(),
            role: GpuRole::Discrete,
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
        let driverless = snapshot(vec![discrete(DriverBinding::Unbound, PowerState::Active)]);
        let active = snapshot(vec![discrete(DriverBinding::Bound, PowerState::Active)]);
        let suspended = snapshot(vec![discrete(DriverBinding::Bound, PowerState::Suspended)]);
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
        let base = snapshot(vec![discrete(DriverBinding::Unbound, PowerState::Active)]);

        let mut policy = base.clone();
        policy.active_mode = Some(GpuMode::IGpuOnly);

        let mut pending = base.clone();
        pending.advisories = vec![Advisory::RebootRequiredForMode {
            mode: GpuMode::Hybrid,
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
    fn every_advisory_code_renders_a_non_empty_notice() {
        let lang = Lang::En;
        for advisory in [
            Advisory::RebootRequiredForMode {
                mode: GpuMode::IGpuOnly,
            },
            Advisory::DriverUnbound,
            Advisory::DiscreteOffByPolicy {
                mode: GpuMode::IGpuOnly,
            },
            Advisory::HdmiOnDiscrete,
            Advisory::DesktopOnDiscrete,
            Advisory::BlacklistConflictsWithMode {
                mode: GpuMode::Hybrid,
            },
            Advisory::NvidiaFramebufferRecommended,
            Advisory::ExpectationUnmet {
                requested: GpuMode::DGpuOnly,
                actual: GpuMode::Hybrid,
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
            mode: GpuMode::IGpuOnly
        }));
        assert!(!outcome_offers_reboot(&ModeRequest::Applied {
            mode: GpuMode::Auto
        }));
        assert!(!outcome_offers_reboot(&ModeRequest::AlreadyActive {
            mode: GpuMode::Hybrid
        }));
    }

    #[test]
    fn outcome_sentences_differ_per_variant_and_name_the_mode() {
        let lang = Lang::En;
        let applied = outcome_text(
            &ModeRequest::Applied {
                mode: GpuMode::Auto,
            },
            lang,
        );
        let reboot = outcome_text(
            &ModeRequest::RebootRequired {
                mode: GpuMode::IGpuOnly,
            },
            lang,
        );
        let noop = outcome_text(
            &ModeRequest::AlreadyActive {
                mode: GpuMode::Hybrid,
            },
            lang,
        );
        assert!(applied.contains(&mode_label(GpuMode::Auto, lang)));
        assert!(reboot.contains(&mode_label(GpuMode::IGpuOnly, lang)));
        assert!(noop.contains(&mode_label(GpuMode::Hybrid, lang)));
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
