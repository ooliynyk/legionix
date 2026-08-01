//! GPU use cases. The only place that orchestrates ports, and the only place
//! the daemon talks to.
//!
//! Two rules shape everything here:
//!
//! * Firmware decides whether a mode transition is accepted. The service adds
//!   no gate of its own and reports the firmware's verdict verbatim.
//! * Gates exist only for actions the product performs itself — unloading the
//!   vendor driver or blocking it at boot — because those can black out a
//!   running session.

use super::advisor;
use super::mode::{GpuMode, transition_effect};
use super::model::{
    ConsumerCaller, ConsumerFactScan, ConsumerHolderFact, ConsumerProcessFact, DgpuConsumerGroup,
    DgpuConsumerIdentity, DgpuConsumerInventory, DgpuConsumerProtection, DgpuHolderDetail,
    DiscreteDriverBinding, DiscreteRecoveryAction, DiscreteRecoveryActionResult,
    DiscreteRecoveryActionStatus, DiscreteRecoveryFailure, DiscreteRecoveryOutcome,
    DiscreteRecoveryResult, DiscreteRecoveryState, DriverBinding, DriverRemovalBlock, DriverStatus,
    ExpectationVerdict, GpuRole, GpuSnapshot, HygieneAction, ModeExpectation, ModeRequest,
    OutputKind, OutputState, ReconcileReport, is_protected_process_name,
};
use super::ports::{
    ConsumerPort, DevicePort, DisplayPort, DriverPort, ExpectationStore, FirmwareModePort,
    HygienePort, PortResult,
};

const REQUIRED_NVIDIA_MODULES: [&str; 4] = ["nvidia", "nvidia_modeset", "nvidia_drm", "nvidia_uvm"];

pub struct GpuService<F, D, S, V, C, H, E> {
    firmware: F,
    devices: D,
    displays: S,
    driver: V,
    consumers: C,
    hygiene: H,
    expectations: E,
}

impl<F, D, S, V, C, H, E> GpuService<F, D, S, V, C, H, E>
where
    F: FirmwareModePort,
    D: DevicePort,
    S: DisplayPort,
    V: DriverPort,
    C: ConsumerPort,
    H: HygienePort,
    E: ExpectationStore,
{
    pub fn new(
        firmware: F,
        devices: D,
        displays: S,
        driver: V,
        consumers: C,
        hygiene: H,
        expectations: E,
    ) -> Self {
        Self {
            firmware,
            devices,
            displays,
            driver,
            consumers,
            hygiene,
            expectations,
        }
    }

    /// Firmware modes written so far. Test-only: a refusal that still mutated
    /// hardware must be detectable, not merely described by its message.
    #[cfg(test)]
    pub fn firmware_writes(&self) -> Vec<GpuMode>
    where
        F: FirmwareWriteLog,
    {
        self.firmware.writes()
    }

    /// Number of driver-unload attempts reaching the port. Test-only.
    #[cfg(test)]
    pub fn driver_unload_calls(&self) -> std::cell::Ref<'_, u32>
    where
        V: DriverUnloadLog,
    {
        self.driver.unload_calls()
    }

    /// Read everything, then derive the advisories once.
    ///
    /// `scan_consumers` is opt-in because walking `/proc/*/fd` is too
    /// expensive for the high-frequency telemetry path.
    pub fn observe(&self, scan_consumers: bool) -> PortResult<GpuSnapshot> {
        let (supported_modes, active_mode) = if self.firmware.available() {
            (
                self.firmware.supported_modes().unwrap_or_default(),
                self.firmware.active_mode().ok(),
            )
        } else {
            (Vec::new(), None)
        };
        let devices = self.devices.devices()?;
        let outputs = self.displays.outputs()?;
        let driver = DriverStatus {
            modules_loaded: self.driver.loaded_modules()?,
            blocked_at_boot: self.driver.blocked_at_boot()?,
        };
        let framebuffer_disabled = self.driver.nvidia_framebuffer_disabled()?;
        let framebuffer_boot_vga_only = devices
            .iter()
            .find(|device| device.role == GpuRole::Discrete)
            .is_some_and(|device| framebuffer_disabled == !device.boot_display_owner);
        let consumers = if scan_consumers {
            self.consumers.consumers()?
        } else {
            Vec::new()
        };
        let expectation = self.expectations.load()?;
        let boot_id = self.expectations.current_boot_id()?;

        let mut snapshot = GpuSnapshot {
            supported_modes: supported_modes.clone(),
            active_mode,
            deactivation_supported: self.firmware.deactivation_supported(),
            devices,
            outputs,
            driver,
            consumers,
            consumers_scanned: scan_consumers,
            framebuffer_boot_vga_only,
            discrete_recovery: None,
            expectation: expectation.clone(),
            driver_removal_block: None,
            advisories: Vec::new(),
        };
        snapshot.driver_removal_block = driver_removal_block(&snapshot, scan_consumers);
        snapshot.advisories = advisor::advise(
            &supported_modes,
            active_mode,
            &snapshot,
            expectation.as_ref(),
            &boot_id,
        );
        snapshot.discrete_recovery = self.recovery_state().ok();
        Ok(snapshot)
    }

    /// Read only the evidence which authoritatively decides whether discrete
    /// graphics are usable. Every call is fresh; callers serialize it with
    /// mutations at the daemon boundary.
    pub fn recovery_state(&self) -> PortResult<DiscreteRecoveryState> {
        let firmware_mode = if self.firmware.available() {
            Some(self.firmware.active_mode()?)
        } else {
            None
        };
        let boot_id = self.expectations.current_boot_id()?;
        let pending_mode = self
            .expectations
            .load()?
            .filter(|expectation| expectation.boot_id == boot_id)
            .map(|expectation| expectation.mode);
        let managed_boot_blacklisted = self.driver.managed_blocked_at_boot()?;
        let foreign_boot_blacklisted = self.driver.foreign_blocked_at_boot()?;
        let boot_blacklisted = managed_boot_blacklisted || foreign_boot_blacklisted;
        let modules_loaded = self.driver.loaded_modules()?;
        let device = self.devices.discrete_recovery_device()?;
        let binding = device
            .as_ref()
            .map(|device| device.binding)
            .unwrap_or(DiscreteDriverBinding::Unknown);
        let nvidia_drm_available = device
            .as_ref()
            .is_some_and(|device| device.nvidia_drm_available);
        let full_module_stack = REQUIRED_NVIDIA_MODULES
            .iter()
            .all(|required| modules_loaded.iter().any(|loaded| loaded == required));
        let enabled_now =
            full_module_stack && binding == DiscreteDriverBinding::Nvidia && nvidia_drm_available;
        let recovery_required = !enabled_now
            || boot_blacklisted
            || firmware_mode == Some(GpuMode::IGpuOnly)
            || pending_mode == Some(GpuMode::IGpuOnly);
        let firmware_recovery_needed =
            firmware_mode == Some(GpuMode::IGpuOnly) || pending_mode == Some(GpuMode::IGpuOnly);
        let firmware_recovery_available = if firmware_recovery_needed {
            let supported = self.firmware.supported_modes()?;
            supported.contains(&GpuMode::Hybrid)
                && (firmware_mode != Some(GpuMode::Hybrid) || supported.contains(&GpuMode::Auto))
        } else {
            true
        };
        let can_enable_discrete_graphics = recovery_required
            && !foreign_boot_blacklisted
            && firmware_recovery_available
            && device.as_ref().is_some_and(|device| {
                device.binding != DiscreteDriverBinding::Foreign
                    && device.binding != DiscreteDriverBinding::Unknown
                    && (device.binding != DiscreteDriverBinding::Unbound || device.probe_eligible)
            });
        Ok(DiscreteRecoveryState {
            observation_complete: true,
            firmware_mode,
            pending_mode,
            managed_boot_blacklisted,
            foreign_boot_blacklisted,
            boot_blacklisted,
            modules_loaded,
            binding,
            nvidia_drm_available,
            enabled_now,
            recovery_required,
            can_enable_discrete_graphics,
        })
    }

    /// Restore discrete graphics through one bounded, additive transaction.
    /// Cross-layer work is deliberately not rolled back: after firmware or
    /// persistent policy changed, later failures are reported as partial or
    /// reboot-required and the observed end state remains truthful.
    pub fn enable_discrete_graphics(&self) -> PortResult<DiscreteRecoveryResult> {
        let before = self.recovery_state()?;
        if !before.recovery_required {
            return Ok(DiscreteRecoveryResult {
                outcome: DiscreteRecoveryOutcome::EnabledNow,
                before: before.clone(),
                after: before,
                actions: Vec::new(),
            });
        }
        // This is a domain gate, not merely UI availability. A direct D-Bus
        // caller cannot make firmware/module changes around foreign policy or
        // without one safely identified NVIDIA function.
        if !before.can_enable_discrete_graphics {
            return Ok(DiscreteRecoveryResult {
                outcome: DiscreteRecoveryOutcome::Partial,
                before: before.clone(),
                after: before,
                actions: Vec::new(),
            });
        }
        let mut actions = Vec::new();
        let firmware_recovery_needed = before.firmware_mode == Some(GpuMode::IGpuOnly)
            || before.pending_mode == Some(GpuMode::IGpuOnly);

        if firmware_recovery_needed {
            let target_mode = GpuMode::Hybrid;
            let action = DiscreteRecoveryAction::RestoreFirmwareMode { mode: target_mode };
            let result = (|| {
                if !self.firmware.available() {
                    return Err(DiscreteRecoveryFailure::FirmwareModeUnavailable);
                }
                let supported = self
                    .firmware
                    .supported_modes()
                    .map_err(|_| DiscreteRecoveryFailure::FirmwareModeUnavailable)?;
                if !supported.contains(&target_mode)
                    || (before.firmware_mode == Some(target_mode)
                        && !supported.contains(&GpuMode::Auto))
                {
                    return Err(DiscreteRecoveryFailure::FirmwareModeUnavailable);
                }
                let boot_id = self
                    .expectations
                    .current_boot_id()
                    .map_err(|_| DiscreteRecoveryFailure::ObservationUnavailable)?;
                // Reasserting the value already exposed by the getter can be
                // a no-op below userspace and cannot cancel an opposite
                // mailbox intent. Cross a separately advertised,
                // discrete-preserving policy first, verify it through the
                // port, then return to Hybrid. This never uses a guessed raw
                // value and keeps durable evidence aligned after each step.
                if before.firmware_mode == Some(target_mode) {
                    self.expectations
                        .save(&ModeExpectation {
                            mode: GpuMode::Auto,
                            boot_id: boot_id.clone(),
                        })
                        .map_err(|_| DiscreteRecoveryFailure::ObservationUnavailable)?;
                    if let Err(error) = self.firmware.write_mode(GpuMode::Auto) {
                        log::warn!("discrete recovery Auto reassert step failed: {error}");
                        // The write may have reached firmware before read-back
                        // failed. Keep the last attempted Auto intent as the
                        // durable evidence; never restore stale iGPU intent.
                        return Err(DiscreteRecoveryFailure::FirmwareModeRefused);
                    }
                }
                self.expectations
                    .save(&ModeExpectation {
                        mode: target_mode,
                        boot_id: boot_id.clone(),
                    })
                    .map_err(|_| DiscreteRecoveryFailure::ObservationUnavailable)?;
                if let Err(error) = self.firmware.write_mode(target_mode) {
                    log::warn!("discrete recovery firmware request failed: {error}");
                    // Preserve Hybrid, the last attempted intent. HAL errors
                    // can follow a delivered write whose read-back remained
                    // uncertain; rolling durable evidence backward would lie.
                    return Err(DiscreteRecoveryFailure::FirmwareModeRefused);
                }
                Ok(())
            })();
            actions.push(recovery_action_result(action, result));
        }

        if before.managed_boot_blacklisted {
            let result = self
                .driver
                .set_blocked_at_boot(false)
                .map_err(|_| DiscreteRecoveryFailure::BootPolicyStillBlocksDriver);
            actions.push(recovery_action_result(
                DiscreteRecoveryAction::RemoveManagedBootBlacklist,
                result,
            ));
        }

        let middle = match self.recovery_state() {
            Ok(state) => state,
            Err(error) => {
                log::warn!("discrete recovery read-back failed after policy steps: {error}");
                return Ok(partial_recovery_result(before, actions));
            }
        };
        let full_module_stack = REQUIRED_NVIDIA_MODULES.iter().all(|required| {
            middle
                .modules_loaded
                .iter()
                .any(|loaded| loaded == required)
        });
        if !full_module_stack && !middle.foreign_boot_blacklisted {
            let result = self
                .driver
                .load()
                .map_err(|_| DiscreteRecoveryFailure::ModulesUnavailable);
            actions.push(recovery_action_result(
                DiscreteRecoveryAction::LoadNvidiaModules,
                result,
            ));
        }

        let before_probe = match self.recovery_state() {
            Ok(state) => state,
            Err(error) => {
                log::warn!("discrete recovery read-back failed after module step: {error}");
                return Ok(partial_recovery_result(before, actions));
            }
        };
        let probe_device = match self.devices.discrete_recovery_device() {
            Ok(device) => device,
            Err(error) => {
                log::warn!("discrete recovery exact device read-back failed: {error}");
                return Ok(partial_recovery_result(before, actions));
            }
        };
        if !before_probe.foreign_boot_blacklisted
            && probe_device.as_ref().is_some_and(|device| {
                device.binding == DiscreteDriverBinding::Unbound && device.probe_eligible
            })
        {
            let device = probe_device.expect("checked above");
            let result = self
                .devices
                .probe_discrete(&device.address)
                .map_err(|error| {
                    log::warn!("discrete recovery exact NVIDIA probe failed: {error}");
                    DiscreteRecoveryFailure::BindingUnavailable
                });
            actions.push(recovery_action_result(
                DiscreteRecoveryAction::ReprobeNvidiaDevices,
                result,
            ));
        }

        let mut after = match self.recovery_state() {
            Ok(state) => state,
            Err(error) => {
                log::warn!("discrete recovery final read-back failed: {error}");
                return Ok(partial_recovery_result(before, actions));
            }
        };
        for result in &mut actions {
            if result.status != DiscreteRecoveryActionStatus::Completed {
                continue;
            }
            let failure = match result.action {
                DiscreteRecoveryAction::RestoreFirmwareMode { .. }
                    if after.pending_mode == Some(GpuMode::IGpuOnly) =>
                {
                    Some(DiscreteRecoveryFailure::FirmwareModeRefused)
                }
                DiscreteRecoveryAction::RemoveManagedBootBlacklist
                    if after.managed_boot_blacklisted =>
                {
                    Some(DiscreteRecoveryFailure::BootPolicyStillBlocksDriver)
                }
                DiscreteRecoveryAction::LoadNvidiaModules
                    if !REQUIRED_NVIDIA_MODULES.iter().all(|required| {
                        after.modules_loaded.iter().any(|loaded| loaded == required)
                    }) =>
                {
                    Some(DiscreteRecoveryFailure::ModulesUnavailable)
                }
                DiscreteRecoveryAction::ReprobeNvidiaDevices
                    if after.binding != DiscreteDriverBinding::Nvidia =>
                {
                    Some(DiscreteRecoveryFailure::BindingUnavailable)
                }
                DiscreteRecoveryAction::ReprobeNvidiaDevices if !after.nvidia_drm_available => {
                    Some(DiscreteRecoveryFailure::DrmUnavailable)
                }
                _ => None,
            };
            if let Some(failure) = failure {
                result.status = DiscreteRecoveryActionStatus::Failed;
                result.failure = Some(failure);
            }
        }
        if actions.iter().any(|result| {
            matches!(
                result,
                DiscreteRecoveryActionResult {
                    action: DiscreteRecoveryAction::RestoreFirmwareMode { .. },
                    status: DiscreteRecoveryActionStatus::Failed,
                    failure: Some(DiscreteRecoveryFailure::FirmwareModeRefused),
                }
            )
        }) {
            // The configured getter is not authoritative after a delivered
            // write whose verification failed. Fail closed in the immediate
            // result while retaining the last attempted durable expectation.
            after.observation_complete = false;
            after.enabled_now = false;
            after.recovery_required = true;
            after.can_enable_discrete_graphics = false;
        }
        let any_failure = actions
            .iter()
            .any(|result| result.status == DiscreteRecoveryActionStatus::Failed);
        let firmware_recovery_completed = firmware_recovery_needed
            && actions.iter().any(|result| {
                matches!(
                    result,
                    DiscreteRecoveryActionResult {
                        action: DiscreteRecoveryAction::RestoreFirmwareMode { .. },
                        status: DiscreteRecoveryActionStatus::Completed,
                        ..
                    }
                )
            });
        let outcome = if any_failure {
            DiscreteRecoveryOutcome::Partial
        } else if firmware_recovery_completed {
            // Firmware evidence is configured state, not proof that every
            // boot/display route has settled. Even if exact live binding and
            // DRM already work, the queued recovery is judged after reboot.
            DiscreteRecoveryOutcome::RebootRequired
        } else if after.enabled_now
            && !after.boot_blacklisted
            && after.pending_mode != Some(GpuMode::IGpuOnly)
        {
            DiscreteRecoveryOutcome::EnabledNow
        } else {
            DiscreteRecoveryOutcome::Partial
        };
        Ok(DiscreteRecoveryResult {
            outcome,
            before,
            after,
            actions,
        })
    }

    /// Build a read-only, caller-scoped inventory for an authenticated layer.
    /// This method neither authorizes nor controls processes. Any later action
    /// must repeat the scan and match the complete stable identity.
    pub fn detailed_consumers(&self, caller: ConsumerCaller) -> PortResult<DgpuConsumerInventory> {
        let scan = self.consumers.consumer_facts()?;
        let boot_id = self.expectations.current_boot_id()?;
        Ok(group_dgpu_consumers(scan, caller, boot_id))
    }

    /// Ask firmware for a mode.
    ///
    /// The only rejections owned by the product are "firmware does not
    /// advertise this mode" and "already active". Everything else is the
    /// firmware's call, including transitions that leave the session without
    /// a discrete GPU until the next boot.
    pub fn request_mode(&self, mode: GpuMode) -> PortResult<ModeRequest> {
        if !self.firmware.available() {
            return Err("platform firmware bridge is unavailable".into());
        }
        let supported = self.firmware.supported_modes()?;
        if !supported.contains(&mode) {
            return Err(format!(
                "firmware does not advertise {mode:?}; advertised: {supported:?}"
            ));
        }
        // A transient read error must not be mistaken for "unknown current
        // mode": that would report an immediate Hybrid↔Auto move as
        // reboot-required and invent an expectation for it.
        let active = self.firmware.active_mode()?;
        if active == mode {
            // Nothing was written, so nothing may be claimed — and nothing may
            // be forgotten either: an intent queued for the next boot is still
            // in firmware, so deleting its record would lose the only evidence
            // that a restart is pending.
            return Ok(ModeRequest::AlreadyActive { mode });
        }

        let effect = transition_effect(Some(active), mode);
        let request = ModeRequest::from_effect(mode, effect);

        // Durable evidence first: if the record cannot be written, the caller
        // learns that before the hardware changes, not after.
        if matches!(request, ModeRequest::RebootRequired { .. }) {
            let boot_id = self.expectations.current_boot_id()?;
            self.expectations.save(&ModeExpectation { mode, boot_id })?;
        }
        if let Err(error) = self.firmware.write_mode(mode) {
            // The write never happened, so the record must not outlive it.
            if matches!(request, ModeRequest::RebootRequired { .. }) {
                let _ = self.expectations.clear();
            }
            return Err(error);
        }
        // An immediate transition has no restart to wait for.
        if matches!(request, ModeRequest::Applied { .. }) {
            self.clear_expectation_if_any()?;
        }
        Ok(request)
    }

    fn clear_expectation_if_any(&self) -> PortResult<()> {
        if self.expectations.load()?.is_some() {
            self.expectations.clear()?;
        }
        Ok(())
    }

    /// Post-boot reconciliation: judge an earlier request, then remove
    /// configuration that is known to break sessions.
    ///
    /// Every step degrades on its own so one failure cannot stop the rest.
    pub fn reconcile_boot(&self) -> ReconcileReport {
        let mut report = ReconcileReport::default();
        self.purge_leftovers(&mut report);

        match self.judge_expectation() {
            Ok(verdict) => report.expectation = verdict,
            Err(error) => report
                .warnings
                .push(format!("mode expectation unreadable: {error}")),
        }

        report
    }

    /// Remove display-routing files earlier versions installed.
    fn purge_leftovers(&self, report: &mut ReconcileReport) {
        let (actions, failure) = self.hygiene.purge_managed_files();
        report
            .actions
            .extend(actions.into_iter().map(|detail| HygieneAction { detail }));
        if let Some(failure) = failure {
            report
                .warnings
                .push(format!("managed leftovers not fully removed: {failure}"));
        }
    }

    fn judge_expectation(&self) -> PortResult<Option<ExpectationVerdict>> {
        let Some(expectation) = self.expectations.load()? else {
            return Ok(None);
        };
        let boot_id = self.expectations.current_boot_id()?;
        if expectation.boot_id == boot_id {
            return Ok(Some(ExpectationVerdict::Pending {
                mode: expectation.mode,
            }));
        }
        // Judge only against a mode that could actually be read. Turning a
        // transient read error into `None` used to fabricate an impossible
        // `Unmet { requested: X, actual: X }` and destroy the evidence with it.
        let actual = self.firmware.active_mode()?;
        // The restart happened and the verdict is known, so the record has
        // served its purpose; keeping it would nag on every later boot.
        self.expectations.clear()?;
        Ok(Some(if actual == expectation.mode {
            ExpectationVerdict::Met { mode: actual }
        } else {
            ExpectationVerdict::Unmet {
                requested: expectation.mode,
                actual,
            }
        }))
    }

    /// Load or unload the vendor driver for this session.
    ///
    /// Unloading is gated: it is our own action and it can remove a live
    /// display. Loading is additive and needs no gate.
    pub fn set_driver_loaded(&self, loaded: bool) -> PortResult<()> {
        if loaded {
            return self.driver.load();
        }
        // Fresh evidence immediately before acting, holder scan included.
        let snapshot = self.observe(true)?;
        if let Some(block) = driver_removal_block(&snapshot, true) {
            return Err(format!(
                "refusing to remove the discrete driver: {}",
                describe_block(&block)
            ));
        }
        self.driver.unload()
    }

    /// Block or unblock the vendor driver for future boots. Blocking is gated
    /// for the same reason as unloading: it can leave the next boot without a
    /// display when the discrete GPU owns the panel.
    pub fn set_driver_blocked_at_boot(&self, blocked: bool) -> PortResult<()> {
        if blocked {
            let snapshot = self.observe(false)?;
            self.ensure_panel_survives_without_discrete(&snapshot)?;
            // The next boot is what the blacklist affects, so judge the mode
            // that boot will run: a queued dGPU-only request would route the
            // panel through a driver this blacklist forbids.
            let next_mode = snapshot
                .expectation
                .as_ref()
                .map(|expectation| expectation.mode)
                .or(snapshot.active_mode);
            if let Some(mode) = next_mode
                && mode == GpuMode::DGpuOnly
            {
                return Err(format!(
                    "refusing to block the discrete driver at boot: {mode:?} will route the display through it"
                ));
            }
        }
        self.driver.set_blocked_at_boot(blocked)
    }

    /// Configure NVIDIA's framebuffer to exist only when NVIDIA is the
    /// firmware-selected `boot_vga` device. The module option is next-boot
    /// state; the adapter rebuilds initramfs and verifies the managed file.
    pub fn set_framebuffer_boot_vga_only(&self, enabled: bool) -> PortResult<()> {
        let snapshot = self.observe(false)?;
        let discrete = snapshot
            .discrete()
            .ok_or_else(|| "no discrete GPU is available".to_string())?;
        let disable_nvidia_framebuffer = enabled && !discrete.boot_display_owner;
        self.driver
            .set_nvidia_framebuffer_disabled(disable_nvidia_framebuffer)?;
        let after = self.observe(false)?;
        if after.framebuffer_boot_vga_only != enabled {
            return Err(format!(
                "framebuffer policy read-back failed: requested={enabled}, observed={}",
                after.framebuffer_boot_vga_only
            ));
        }
        Ok(())
    }

    /// Ask firmware to power the discrete GPU down when nothing holds it.
    ///
    /// Idempotent, and a hint rather than a command: firmware decides. The one
    /// gate is our own — never ask for a power-down while the panel has no
    /// integrated owner to fall back to.
    pub fn deactivate_discrete(&self) -> PortResult<()> {
        if !self.firmware.deactivation_supported() {
            return Err("this firmware does not expose dGPU deactivation".into());
        }
        let snapshot = self.observe(false)?;
        self.ensure_panel_survives_without_discrete(&snapshot)?;
        self.firmware.deactivate_discrete()
    }

    /// Ask the kernel to re-probe the bus so a powered-up discrete GPU can
    /// bind its driver again without a reboot. Explicit user action only.
    pub fn reprobe_devices(&self) -> PortResult<String> {
        self.devices.reprobe()
    }

    /// The panel must keep a usable owner once the discrete GPU is gone.
    fn ensure_panel_survives_without_discrete(&self, snapshot: &GpuSnapshot) -> PortResult<()> {
        if integrated_panel_is_usable(snapshot) {
            return Ok(());
        }
        Err(
            "refusing to act: no integrated GPU with a bound driver owns a lit internal panel"
                .into(),
        )
    }
}

fn recovery_action_result(
    action: DiscreteRecoveryAction,
    result: Result<(), DiscreteRecoveryFailure>,
) -> DiscreteRecoveryActionResult {
    match result {
        Ok(()) => DiscreteRecoveryActionResult {
            action,
            status: DiscreteRecoveryActionStatus::Completed,
            failure: None,
        },
        Err(failure) => DiscreteRecoveryActionResult {
            action,
            status: DiscreteRecoveryActionStatus::Failed,
            failure: Some(failure),
        },
    }
}

fn partial_recovery_result(
    before: DiscreteRecoveryState,
    mut actions: Vec<DiscreteRecoveryActionResult>,
) -> DiscreteRecoveryResult {
    if let Some(last) = actions.last_mut() {
        last.status = DiscreteRecoveryActionStatus::Failed;
        last.failure = Some(DiscreteRecoveryFailure::ObservationUnavailable);
    }
    let mut after = before.clone();
    after.observation_complete = false;
    after.enabled_now = false;
    after.recovery_required = true;
    after.can_enable_discrete_graphics = false;
    DiscreteRecoveryResult {
        outcome: DiscreteRecoveryOutcome::Partial,
        before,
        after,
        actions,
    }
}

fn known_shell_boundary(process: &ConsumerProcessFact) -> bool {
    let Some(exe) = process.exe.as_deref() else {
        return false;
    };
    let executable = std::path::Path::new(exe)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    matches!(
        executable,
        "sh" | "bash" | "dash" | "zsh" | "fish" | "ksh" | "tcsh"
    ) && process.comm.eq_ignore_ascii_case(executable)
}

fn known_session_boundary(process: &ConsumerProcessFact) -> bool {
    if process.pid == 1 && matches!(process.comm.as_str(), "systemd" | "init") {
        return true;
    }
    if matches!(process.comm.as_str(), "dbus-daemon" | "dbus-broker") {
        return true;
    }
    let init_scope = process.cgroup.as_ref().is_some_and(|groups| {
        groups
            .iter()
            .any(|group| group.ends_with("/init.scope") || group == "/init.scope")
    });
    (process.comm == "systemd" && init_scope) || known_shell_boundary(process)
}

fn proven_user_app_scope(process: &ConsumerProcessFact, uid: u32) -> bool {
    let app_prefix = format!("/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/");
    process.cgroup.as_ref().is_some_and(|groups| {
        groups.iter().any(|group| {
            group
                .strip_prefix(&app_prefix)
                .is_some_and(|application| !application.is_empty() && !application.starts_with('/'))
        })
    })
}

fn stable_process(process: &ConsumerProcessFact) -> bool {
    process.start_time_ticks.is_some()
        && process.uid.is_some()
        && process.exe.as_deref().is_some_and(|exe| !exe.is_empty())
        && process
            .cgroup
            .as_ref()
            .is_some_and(|groups| !groups.is_empty())
        && !process.comm.is_empty()
}

fn classify_holder(
    holder: &ConsumerHolderFact,
    caller: ConsumerCaller,
    scan_complete: bool,
) -> (&ConsumerProcessFact, Option<DgpuConsumerProtection>) {
    let direct = &holder.process;
    if !scan_complete {
        return (direct, Some(DgpuConsumerProtection::ScanIncomplete));
    }
    let Some(uid) = direct.uid else {
        return (direct, Some(DgpuConsumerProtection::MissingProcessFacts));
    };
    if uid == 0 {
        return (direct, Some(DgpuConsumerProtection::RootOwned));
    }
    if uid != caller.uid {
        return (direct, Some(DgpuConsumerProtection::ForeignUser));
    }
    if !stable_process(direct) {
        return (direct, Some(DgpuConsumerProtection::MissingProcessFacts));
    }
    if known_session_boundary(direct) || is_protected_process_name(&direct.comm) {
        return (direct, Some(DgpuConsumerProtection::SessionOrSystemProcess));
    }
    if !holder.ancestor_chain_complete {
        return (direct, Some(DgpuConsumerProtection::AmbiguousParentChain));
    }

    let mut root = direct;
    let mut expected_parent = direct.ppid;
    let mut found_boundary = false;
    for ancestor in &holder.ancestors {
        if expected_parent != Some(ancestor.pid) || !stable_process(ancestor) {
            return (direct, Some(DgpuConsumerProtection::MissingProcessFacts));
        }
        if known_session_boundary(ancestor) {
            found_boundary = true;
            break;
        }
        if ancestor.uid != Some(uid) {
            return (direct, Some(DgpuConsumerProtection::ForeignUser));
        }
        if is_protected_process_name(&ancestor.comm) {
            return (direct, Some(DgpuConsumerProtection::SessionOrSystemProcess));
        }
        root = ancestor;
        expected_parent = ancestor.ppid;
    }
    if !found_boundary {
        return (direct, Some(DgpuConsumerProtection::AmbiguousParentChain));
    }
    if !proven_user_app_scope(root, uid) {
        return (root, Some(DgpuConsumerProtection::SessionOrSystemProcess));
    }
    if root.pid == caller.pid
        || direct.pid == caller.pid
        || holder.ancestors.iter().any(|entry| entry.pid == caller.pid)
    {
        return (root, Some(DgpuConsumerProtection::CallerProcess));
    }
    (root, None)
}

/// A group must retain the strictest classification of every holder that
/// merged into it. In particular, a same-UID session process may expose only
/// diagnostic PIDs, but a later incomplete or ambiguous holder must restore
/// full redaction independent of scan order.
fn protection_priority(protection: DgpuConsumerProtection) -> u8 {
    match protection {
        DgpuConsumerProtection::SessionOrSystemProcess => 1,
        DgpuConsumerProtection::CallerProcess => 2,
        DgpuConsumerProtection::ForeignUser => 3,
        DgpuConsumerProtection::RootOwned => 4,
        DgpuConsumerProtection::AmbiguousParentChain => 5,
        DgpuConsumerProtection::MissingProcessFacts => 6,
        DgpuConsumerProtection::ScanIncomplete => 7,
    }
}

fn merge_protection(
    existing: Option<DgpuConsumerProtection>,
    incoming: Option<DgpuConsumerProtection>,
) -> Option<DgpuConsumerProtection> {
    match (existing, incoming) {
        (None, other) | (other, None) => other,
        (Some(existing), Some(incoming)) => {
            if protection_priority(existing) >= protection_priority(incoming) {
                Some(existing)
            } else {
                Some(incoming)
            }
        }
    }
}

fn same_uid_system_group(group: &DgpuConsumerGroup, caller: ConsumerCaller) -> bool {
    group.protection == Some(DgpuConsumerProtection::SessionOrSystemProcess)
        && group.uid == Some(caller.uid)
}

/// Pure grouping over one mechanical scan. PGID/SID are deliberately absent
/// from both its input and its decisions.
pub fn group_dgpu_consumers(
    scan: ConsumerFactScan,
    caller: ConsumerCaller,
    boot_id: String,
) -> DgpuConsumerInventory {
    let mut groups: Vec<DgpuConsumerGroup> = Vec::new();
    for holder in scan.holders {
        let (root, protection) = classify_holder(&holder, caller, scan.scan_complete);
        let key = (root.pid, root.start_time_ticks, root.uid);
        let detail = DgpuHolderDetail {
            pid: holder.process.pid,
            start_time_ticks: holder.process.start_time_ticks,
            name: holder.process.comm.clone(),
            open_nodes: holder.open_nodes.clone(),
        };
        if let Some(group) = groups.iter_mut().find(|group| {
            (
                group.root_pid,
                group.identity.as_ref().map(|id| id.start_time_ticks),
                group.uid,
            ) == key
        }) {
            group.protection = merge_protection(group.protection, protection);
            group.holders.push(detail);
            continue;
        }
        let identity = match (root.start_time_ticks, root.uid) {
            (Some(start_time_ticks), Some(uid)) if !boot_id.is_empty() => {
                Some(DgpuConsumerIdentity {
                    boot_id: boot_id.clone(),
                    root_pid: root.pid,
                    start_time_ticks,
                    uid,
                })
            }
            _ => None,
        };
        groups.push(DgpuConsumerGroup {
            identity,
            root_pid: root.pid,
            uid: root.uid,
            name: root.comm.clone(),
            executable: root.exe.clone(),
            // Even same-UID argv is removed below if any protection applies.
            command: (root.uid == Some(caller.uid))
                .then(|| root.command.clone())
                .flatten(),
            cgroup: root.cgroup.clone(),
            holders: vec![detail],
            protection,
        });
    }
    for group in &mut groups {
        if group.protection.is_some() {
            // The privileged daemon can read procfs fields which are hidden
            // from its caller. A protected group remains visible only as a
            // coarse process name and its protection reason. The sole narrow
            // exception is a positively proved same-UID session/system
            // group: its PID and holder PID/name pairs are useful diagnostics
            // and do not create any process-control authority.
            let show_same_uid_system_pids = same_uid_system_group(group, caller);
            group.identity = None;
            group.uid = None;
            group.executable = None;
            group.command = None;
            group.cgroup = None;
            if show_same_uid_system_pids {
                group.holders.sort_by_key(|holder| holder.pid);
                for holder in &mut group.holders {
                    holder.start_time_ticks = None;
                    holder.open_nodes.clear();
                }
            } else {
                group.root_pid = 0;
                group.holders.clear();
            }
            continue;
        }
        group.holders.sort_by_key(|holder| holder.pid);
        for holder in &mut group.holders {
            holder
                .open_nodes
                .sort_by(|left, right| left.target.cmp(&right.target).then(left.fd.cmp(&right.fd)));
            holder.open_nodes.dedup();
        }
    }
    groups.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then(left.root_pid.cmp(&right.root_pid))
    });
    DgpuConsumerInventory {
        boot_id,
        scan_complete: scan.scan_complete,
        groups,
    }
}

/// The single implementation of "may the discrete driver be removed".
///
/// `holders_scanned` must be true only when the snapshot really carries the
/// `/proc` holder inventory; without it nothing has proved the device free.
pub fn driver_removal_block(
    snapshot: &GpuSnapshot,
    holders_scanned: bool,
) -> Option<DriverRemovalBlock> {
    if !integrated_panel_is_usable(snapshot) {
        return Some(DriverRemovalBlock::NoIntegratedPanel);
    }
    if snapshot
        .discrete()
        .is_some_and(|device| device.driver == DriverBinding::Unknown)
    {
        return Some(DriverRemovalBlock::BindingUnknown);
    }
    let outputs: Vec<String> = snapshot
        .outputs
        .iter()
        .filter(|output| output.owner == GpuRole::Discrete && output.possibly_lit())
        .map(|output| output.name.clone())
        .collect();
    if !outputs.is_empty() {
        return Some(DriverRemovalBlock::DrivesOutput { outputs });
    }
    if !holders_scanned {
        return Some(DriverRemovalBlock::HoldersUnverified);
    }
    let holders: Vec<String> = snapshot
        .consumers
        .iter()
        .map(|consumer| consumer.name.clone())
        .collect();
    if !holders.is_empty() {
        return Some(DriverRemovalBlock::Held { holders });
    }
    None
}

/// Whether an integrated GPU can actually keep a picture on the built-in
/// panel: it owns a connected internal connector that is not proven dark, and
/// its own driver is bound. A merely `Connected` connector is not proof — the
/// fallback also needs a driver to drive it.
pub fn integrated_panel_is_usable(snapshot: &GpuSnapshot) -> bool {
    let integrated_driver_bound = snapshot
        .integrated()
        .is_some_and(|device| device.driver == DriverBinding::Bound);
    integrated_driver_bound
        && snapshot.outputs.iter().any(|output| {
            output.kind == OutputKind::Internal
                && output.owner == GpuRole::Integrated
                && output.state == OutputState::Connected
                && output.enabled != Some(false)
        })
}

/// Diagnostic text for a refusal. User-facing wording is the GUI's job; this
/// is what lands in the daemon log and the D-Bus error.
fn describe_block(block: &DriverRemovalBlock) -> String {
    match block {
        DriverRemovalBlock::DrivesOutput { outputs } => {
            format!("it drives {}", outputs.join(", "))
        }
        DriverRemovalBlock::NoIntegratedPanel => {
            "no integrated GPU owns a connected internal panel".to_string()
        }
        DriverRemovalBlock::Held { holders } => {
            format!("still held by {}", holders.join(", "))
        }
        DriverRemovalBlock::BindingUnknown => {
            "its driver binding could not be determined".to_string()
        }
        DriverRemovalBlock::HoldersUnverified => {
            "the holder inventory was not collected".to_string()
        }
    }
}

/// Test-only introspection: the fake firmware records what was written.
#[cfg(test)]
pub trait FirmwareWriteLog {
    fn writes(&self) -> Vec<GpuMode>;
}

/// Test-only introspection: the fake driver counts unload attempts.
#[cfg(test)]
pub trait DriverUnloadLog {
    fn unload_calls(&self) -> std::cell::Ref<'_, u32>;
}
