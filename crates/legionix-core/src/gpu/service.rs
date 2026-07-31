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
    DriverBinding, DriverRemovalBlock, DriverStatus, ExpectationVerdict, GpuRole, GpuSnapshot,
    HygieneAction, ModeExpectation, ModeRequest, OutputKind, OutputState, ReconcileReport,
};
use super::ports::{
    ConsumerPort, DevicePort, DisplayPort, DriverPort, ExpectationStore, FirmwareModePort,
    HygienePort, PortResult,
};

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
        Ok(snapshot)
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

    /// Free the discrete GPU from user applications. System and session
    /// holders are never signalled; they are reported so the caller can tell
    /// the user a logout is required.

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
