//! Service behaviour against in-memory ports. These tests are the executable
//! form of the rewrite's contract: firmware decides mode acceptance, the
//! product only gates its own destructive actions, and nothing is claimed
//! that was not observed.

use std::cell::RefCell;

use super::mode::GpuMode;
use super::model::{
    ConsumerCaller, ConsumerFactScan, ConsumerHolderFact, ConsumerProcessFact,
    DgpuConsumerProtection, DgpuOpenNodeDetail, DiscreteDriverBinding, DiscreteRecoveryAction,
    DiscreteRecoveryActionResult, DiscreteRecoveryActionStatus, DiscreteRecoveryFailure,
    DiscreteRecoveryOutcome, DisplayOutput, DriverBinding, ExpectationVerdict, GpuConsumer,
    GpuDevice, GpuRole, ModeExpectation, ModeRequest, OutputKind, OutputState, PowerState,
};
use super::ports::*;
use super::service::{DriverUnloadLog, FirmwareWriteLog, GpuService, group_dgpu_consumers};

#[derive(Default)]
struct FakeFirmware {
    available: bool,
    supported: Vec<GpuMode>,
    active: RefCell<Option<GpuMode>>,
    /// Firmware verdict for the next write; `None` accepts it.
    reject_with: Option<String>,
    writes: RefCell<Vec<GpuMode>>,
}

impl FirmwareModePort for FakeFirmware {
    fn available(&self) -> bool {
        self.available
    }
    fn supported_modes(&self) -> PortResult<Vec<GpuMode>> {
        Ok(self.supported.clone())
    }
    fn active_mode(&self) -> PortResult<GpuMode> {
        self.active.borrow().ok_or_else(|| "unreadable".to_string())
    }
    fn write_mode(&self, mode: GpuMode) -> PortResult<()> {
        self.writes.borrow_mut().push(mode);
        if let Some(error) = &self.reject_with {
            return Err(error.clone());
        }
        *self.active.borrow_mut() = Some(mode);
        Ok(())
    }
    fn deactivation_supported(&self) -> bool {
        true
    }
    fn deactivate_discrete(&self) -> PortResult<()> {
        Ok(())
    }
}

#[derive(Default)]
struct FakeDevices {
    devices: Vec<GpuDevice>,
    reprobes: RefCell<u32>,
    recovery_binding: Option<DiscreteDriverBinding>,
    recovery_binding_after_reprobe: Option<DiscreteDriverBinding>,
    recovery_drm_available: Option<bool>,
    recovery_device_present: Option<bool>,
}

impl DevicePort for FakeDevices {
    fn devices(&self) -> PortResult<Vec<GpuDevice>> {
        Ok(self.devices.clone())
    }
    fn discrete_recovery_device(&self) -> PortResult<Option<DiscreteRecoveryDevice>> {
        if self.recovery_device_present == Some(false) {
            return Ok(None);
        }
        let binding = if *self.reprobes.borrow() > 0 {
            self.recovery_binding_after_reprobe
                .or(self.recovery_binding)
                .unwrap_or(DiscreteDriverBinding::Nvidia)
        } else {
            self.recovery_binding
                .unwrap_or(DiscreteDriverBinding::Nvidia)
        };
        Ok(Some(DiscreteRecoveryDevice {
            address: "0000:01:00.0".into(),
            binding,
            nvidia_drm_available: self.recovery_drm_available.unwrap_or(true),
            probe_eligible: binding == DiscreteDriverBinding::Unbound,
        }))
    }
    fn probe_discrete(&self, _address: &str) -> PortResult<()> {
        *self.reprobes.borrow_mut() += 1;
        Ok(())
    }
    fn reprobe(&self) -> PortResult<String> {
        *self.reprobes.borrow_mut() += 1;
        Ok("reprobed".into())
    }
}

#[derive(Default)]
struct FakeDisplays {
    outputs: Vec<DisplayOutput>,
}

impl DisplayPort for FakeDisplays {
    fn outputs(&self) -> PortResult<Vec<DisplayOutput>> {
        Ok(self.outputs.clone())
    }
}

#[derive(Default)]
struct FakeDriver {
    modules: Vec<String>,
    modules_after_load: Option<Vec<String>>,
    blocked: bool,
    foreign_blocked: bool,
    load_error: Option<String>,
    loads: RefCell<u32>,
    unloads: RefCell<u32>,
    blocked_writes: RefCell<Vec<bool>>,
}

impl DriverUnloadLog for FakeDriver {
    fn unload_calls(&self) -> std::cell::Ref<'_, u32> {
        self.unloads.borrow()
    }
}

impl FirmwareWriteLog for FakeFirmware {
    fn writes(&self) -> Vec<GpuMode> {
        self.writes.borrow().clone()
    }
}

impl DriverPort for FakeDriver {
    fn loaded_modules(&self) -> PortResult<Vec<String>> {
        if *self.loads.borrow() > 0 {
            Ok(self
                .modules_after_load
                .clone()
                .unwrap_or_else(|| self.modules.clone()))
        } else {
            Ok(self.modules.clone())
        }
    }
    fn blocked_at_boot(&self) -> PortResult<bool> {
        Ok(self
            .blocked_writes
            .borrow()
            .last()
            .copied()
            .unwrap_or(self.blocked))
    }
    fn managed_blocked_at_boot(&self) -> PortResult<bool> {
        self.blocked_at_boot()
    }
    fn foreign_blocked_at_boot(&self) -> PortResult<bool> {
        Ok(self.foreign_blocked)
    }
    fn load(&self) -> PortResult<()> {
        *self.loads.borrow_mut() += 1;
        match &self.load_error {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }
    fn unload(&self) -> PortResult<()> {
        *self.unloads.borrow_mut() += 1;
        Ok(())
    }
    fn set_blocked_at_boot(&self, blocked: bool) -> PortResult<()> {
        self.blocked_writes.borrow_mut().push(blocked);
        Ok(())
    }
}

#[derive(Default)]
struct FakeConsumers {
    consumers: Vec<GpuConsumer>,
}

impl ConsumerPort for FakeConsumers {
    fn consumers(&self) -> PortResult<Vec<GpuConsumer>> {
        Ok(self.consumers.clone())
    }
}

#[derive(Default)]
struct FakeHygiene {
    purge: Vec<String>,
    purge_error: Option<String>,
}

impl HygienePort for FakeHygiene {
    fn purge_managed_files(&self) -> (Vec<String>, Option<String>) {
        (self.purge.clone(), self.purge_error.clone())
    }
}

struct FakeExpectations {
    stored: RefCell<Option<ModeExpectation>>,
    boot_id: String,
}

impl Default for FakeExpectations {
    fn default() -> Self {
        Self {
            stored: RefCell::new(None),
            boot_id: "boot-a".into(),
        }
    }
}

impl ExpectationStore for FakeExpectations {
    fn load(&self) -> PortResult<Option<ModeExpectation>> {
        Ok(self.stored.borrow().clone())
    }
    fn save(&self, expectation: &ModeExpectation) -> PortResult<()> {
        *self.stored.borrow_mut() = Some(expectation.clone());
        Ok(())
    }
    fn clear(&self) -> PortResult<()> {
        *self.stored.borrow_mut() = None;
        Ok(())
    }
    fn current_boot_id(&self) -> PortResult<String> {
        Ok(self.boot_id.clone())
    }
}

type Service = GpuService<
    FakeFirmware,
    FakeDevices,
    FakeDisplays,
    FakeDriver,
    FakeConsumers,
    FakeHygiene,
    FakeExpectations,
>;

fn discrete(driver: DriverBinding) -> GpuDevice {
    GpuDevice {
        address: "0000:01:00.0".into(),
        role: GpuRole::Discrete,
        vendor: "NVIDIA".into(),
        model: Some("RTX 4060".into()),
        driver,
        power: PowerState::Active,
        boot_display_owner: false,
    }
}

fn integrated() -> GpuDevice {
    GpuDevice {
        address: "0000:06:00.0".into(),
        role: GpuRole::Integrated,
        vendor: "AMD".into(),
        model: Some("Phoenix1".into()),
        driver: DriverBinding::Bound,
        power: PowerState::Active,
        boot_display_owner: true,
    }
}

fn panel_on_integrated() -> DisplayOutput {
    DisplayOutput {
        name: "card2-eDP-2".into(),
        kind: OutputKind::Internal,
        owner: GpuRole::Integrated,
        state: OutputState::Connected,
        enabled: Some(true),
    }
}

fn hdmi_on_discrete(state: OutputState, enabled: bool) -> DisplayOutput {
    DisplayOutput {
        name: "card1-HDMI-A-1".into(),
        kind: OutputKind::Hdmi,
        owner: GpuRole::Discrete,
        state,
        enabled: Some(enabled),
    }
}

/// The reference machine in a Hybrid boot.
fn service() -> Service {
    GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound), integrated()],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![
                panel_on_integrated(),
                hdmi_on_discrete(OutputState::Disconnected, false),
            ],
        },
        FakeDriver {
            modules: vec!["nvidia".into(), "nvidia_drm".into()],
            ..Default::default()
        },
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    )
}

fn full_nvidia_stack() -> Vec<String> {
    ["nvidia", "nvidia_modeset", "nvidia_drm", "nvidia_uvm"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

#[test]
fn recovery_state_requires_the_exact_stack_binding_and_drm_node() {
    let service = service();
    let state = service.recovery_state().expect("observed");
    assert!(!state.enabled_now, "a partial module stack is not enabled");
    assert!(state.recovery_required);

    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound), integrated()],
            recovery_binding: Some(DiscreteDriverBinding::Nvidia),
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![hdmi_on_discrete(OutputState::Disconnected, false)],
        },
        FakeDriver {
            modules: full_nvidia_stack(),
            ..Default::default()
        },
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let state = service.recovery_state().expect("observed");
    assert!(state.enabled_now);
    assert!(!state.recovery_required);
}

#[test]
fn pending_igpu_only_crosses_auto_then_returns_to_verified_hybrid() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            // Existing request_mode intentionally no-ops here. Recovery must
            // still overwrite the pending iGPU-only mailbox intent.
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound), integrated()],
            recovery_binding: Some(DiscreteDriverBinding::Nvidia),
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![hdmi_on_discrete(OutputState::Disconnected, false)],
        },
        FakeDriver {
            modules: full_nvidia_stack(),
            ..Default::default()
        },
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations {
            stored: RefCell::new(Some(ModeExpectation {
                mode: GpuMode::IGpuOnly,
                boot_id: "boot-a".into(),
            })),
            boot_id: "boot-a".into(),
        },
    );
    let result = service.enable_discrete_graphics().expect("recovered");
    assert_eq!(
        service.firmware_writes(),
        vec![GpuMode::Auto, GpuMode::Hybrid]
    );
    assert_eq!(result.outcome, DiscreteRecoveryOutcome::RebootRequired);
    assert_eq!(result.after.pending_mode, Some(GpuMode::Hybrid));
    assert!(matches!(
        result.actions.as_slice(),
        [action]
            if action.action == (DiscreteRecoveryAction::RestoreFirmwareMode { mode: GpuMode::Hybrid })
                && action.status == DiscreteRecoveryActionStatus::Completed
    ));
}

#[test]
fn uncertain_firmware_write_keeps_last_intent_and_marks_observation_incomplete() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::IGpuOnly)),
            reject_with: Some("write delivered but read-back uncertain".into()),
            ..Default::default()
        },
        FakeDevices {
            recovery_binding: Some(DiscreteDriverBinding::Nvidia),
            ..Default::default()
        },
        FakeDisplays::default(),
        FakeDriver {
            modules: full_nvidia_stack(),
            ..Default::default()
        },
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let result = service.enable_discrete_graphics().expect("reported");
    assert_eq!(service.firmware_writes(), vec![GpuMode::Hybrid]);
    assert_eq!(result.outcome, DiscreteRecoveryOutcome::Partial);
    assert!(!result.after.observation_complete);
    assert!(!result.after.enabled_now);
    assert_eq!(result.after.pending_mode, Some(GpuMode::Hybrid));
}

#[test]
fn recovery_never_reprobes_a_foreign_bound_discrete_gpu() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Auto)),
            ..Default::default()
        },
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound), integrated()],
            recovery_binding: Some(DiscreteDriverBinding::Foreign),
            ..Default::default()
        },
        FakeDisplays::default(),
        FakeDriver {
            modules: full_nvidia_stack(),
            ..Default::default()
        },
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let result = service.enable_discrete_graphics().expect("reported");
    assert_eq!(result.outcome, DiscreteRecoveryOutcome::Partial);
    assert!(result.actions.is_empty());
    assert!(service.firmware_writes().is_empty());
    assert!(!result.before.can_enable_discrete_graphics);
}

#[test]
fn foreign_boot_policy_disables_recovery_and_is_never_bypassed() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::IGpuOnly)),
            ..Default::default()
        },
        FakeDevices {
            recovery_binding: Some(DiscreteDriverBinding::Unbound),
            ..Default::default()
        },
        FakeDisplays::default(),
        FakeDriver {
            foreign_blocked: true,
            modules_after_load: Some(full_nvidia_stack()),
            ..Default::default()
        },
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let result = service.enable_discrete_graphics().expect("reported");
    assert!(!result.before.can_enable_discrete_graphics);
    assert!(result.actions.is_empty(), "foreign policy is read-only");
    assert_eq!(result.outcome, DiscreteRecoveryOutcome::Partial);
    assert!(service.firmware_writes().is_empty());
}

#[test]
fn managed_blacklist_is_removed_before_loading_and_exact_probe() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices {
            recovery_binding: Some(DiscreteDriverBinding::Unbound),
            recovery_binding_after_reprobe: Some(DiscreteDriverBinding::Nvidia),
            ..Default::default()
        },
        FakeDisplays::default(),
        FakeDriver {
            blocked: true,
            modules_after_load: Some(full_nvidia_stack()),
            ..Default::default()
        },
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let result = service.enable_discrete_graphics().expect("recovered");
    assert_eq!(result.outcome, DiscreteRecoveryOutcome::EnabledNow);
    assert!(!result.after.managed_boot_blacklisted);
    assert!(result.after.enabled_now);
    assert!(result.actions.iter().all(|action| {
        action.status == DiscreteRecoveryActionStatus::Completed && action.failure.is_none()
    }));
    assert!(matches!(
        result.actions.as_slice(),
        [
            DiscreteRecoveryActionResult {
                action: DiscreteRecoveryAction::RemoveManagedBootBlacklist,
                ..
            },
            DiscreteRecoveryActionResult {
                action: DiscreteRecoveryAction::LoadNvidiaModules,
                ..
            },
            DiscreteRecoveryActionResult {
                action: DiscreteRecoveryAction::ReprobeNvidiaDevices,
                ..
            }
        ]
    ));
}

#[test]
fn missing_nvidia_identity_is_not_recovery_eligible() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices {
            recovery_device_present: Some(false),
            ..Default::default()
        },
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let state = service.recovery_state().expect("observed");
    assert!(state.recovery_required);
    assert!(!state.can_enable_discrete_graphics);
    assert_eq!(state.binding, DiscreteDriverBinding::Unknown);
}

#[test]
fn recovery_reports_module_failure_without_raw_adapter_detail() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices {
            recovery_binding: Some(DiscreteDriverBinding::Nvidia),
            ..Default::default()
        },
        FakeDisplays::default(),
        FakeDriver {
            load_error: Some("/sys/private/raw failure".into()),
            ..Default::default()
        },
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let result = service
        .enable_discrete_graphics()
        .expect("structured result");
    assert_eq!(result.outcome, DiscreteRecoveryOutcome::Partial);
    assert!(matches!(
        result.actions.as_slice(),
        [action]
            if action.status == DiscreteRecoveryActionStatus::Failed
                && action.failure == Some(DiscreteRecoveryFailure::ModulesUnavailable)
    ));
    let json = serde_json::to_string(&result).expect("serialized");
    assert!(!json.contains("/sys/private"), "{json}");
}

#[test]
fn hybrid_to_auto_applies_immediately_and_stores_no_expectation() {
    let service = service();
    let outcome = service.request_mode(GpuMode::Auto).expect("accepted");
    assert_eq!(
        outcome,
        ModeRequest::Applied {
            mode: GpuMode::Auto
        }
    );
    let snapshot = service.observe(false).expect("observed");
    assert_eq!(snapshot.expectation, None);
}

#[test]
fn igpu_only_is_written_without_any_product_gate_and_needs_a_reboot() {
    let service = service();
    // An external display owned by NVIDIA used to be refused here. Firmware
    // owns that decision now.
    let outcome = service.request_mode(GpuMode::IGpuOnly).expect("accepted");
    assert_eq!(
        outcome,
        ModeRequest::RebootRequired {
            mode: GpuMode::IGpuOnly
        }
    );
    assert_eq!(
        service.observe(false).unwrap().expectation.unwrap().mode,
        GpuMode::IGpuOnly
    );
}

#[test]
fn dgpu_only_is_written_even_while_the_driver_is_unbound() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices {
            devices: vec![discrete(DriverBinding::Unbound), integrated()],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![panel_on_integrated()],
        },
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let outcome = service.request_mode(GpuMode::DGpuOnly).expect("accepted");
    assert_eq!(
        outcome,
        ModeRequest::RebootRequired {
            mode: GpuMode::DGpuOnly
        }
    );
}

#[test]
fn reselecting_the_active_mode_writes_nothing() {
    let service = service();
    let outcome = service.request_mode(GpuMode::Hybrid).expect("no-op");
    assert_eq!(
        outcome,
        ModeRequest::AlreadyActive {
            mode: GpuMode::Hybrid
        }
    );
}

#[test]
fn a_mode_the_firmware_does_not_advertise_is_refused_before_writing() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: vec![GpuMode::Hybrid, GpuMode::Auto],
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let error = service
        .request_mode(GpuMode::DGpuOnly)
        .expect_err("refused");
    assert!(error.contains("does not advertise"), "{error}");
}

#[test]
fn a_firmware_refusal_reaches_the_caller_verbatim_and_stores_no_expectation() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            reject_with: Some("read-back mismatch: requested=1 read_back=0".into()),
            ..Default::default()
        },
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let error = service
        .request_mode(GpuMode::IGpuOnly)
        .expect_err("refused");
    assert_eq!(error, "read-back mismatch: requested=1 read_back=0");
    assert_eq!(service.observe(false).unwrap().expectation, None);
}

#[test]
fn reconciliation_after_a_restart_judges_the_request_and_forgets_it() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::IGpuOnly)),
            ..Default::default()
        },
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene {
            purge: vec![
                "removed stale Xorg policy".into(),
                "removed stale udev rules".into(),
            ],
            ..Default::default()
        },
        FakeExpectations {
            stored: RefCell::new(Some(ModeExpectation {
                mode: GpuMode::IGpuOnly,
                boot_id: "boot-previous".into(),
            })),
            boot_id: "boot-a".into(),
        },
    );
    let report = service.reconcile_boot();
    assert_eq!(
        report.expectation,
        Some(ExpectationVerdict::Met {
            mode: GpuMode::IGpuOnly
        })
    );
    assert_eq!(report.actions.len(), 2);
    assert!(report.warnings.is_empty());
    assert_eq!(service.observe(false).unwrap().expectation, None);
}

#[test]
fn reconciliation_reports_a_request_the_firmware_did_not_honour() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations {
            stored: RefCell::new(Some(ModeExpectation {
                mode: GpuMode::DGpuOnly,
                boot_id: "boot-previous".into(),
            })),
            boot_id: "boot-a".into(),
        },
    );
    let report = service.reconcile_boot();
    assert_eq!(
        report.expectation,
        Some(ExpectationVerdict::Unmet {
            requested: GpuMode::DGpuOnly,
            actual: GpuMode::Hybrid
        })
    );
}

#[test]
fn a_request_made_in_this_boot_stays_pending_through_reconciliation() {
    let service = service();
    service.request_mode(GpuMode::IGpuOnly).expect("accepted");
    let report = service.reconcile_boot();
    assert_eq!(
        report.expectation,
        Some(ExpectationVerdict::Pending {
            mode: GpuMode::IGpuOnly
        })
    );
    // Still pending, so the record must survive for the boot that follows.
    assert!(service.observe(false).unwrap().expectation.is_some());
}

#[test]
fn one_failing_hygiene_step_does_not_stop_the_other() {
    let service = GpuService::new(
        FakeFirmware::default(),
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene {
            purge: vec!["removed stale Xorg policy".into()],
            purge_error: Some("permission denied".into()),
        },
        FakeExpectations::default(),
    );
    let report = service.reconcile_boot();
    assert_eq!(report.actions.len(), 1);
    assert_eq!(report.warnings.len(), 1);
    assert!(report.warnings[0].contains("permission denied"));
}

#[test]
fn unloading_the_driver_is_refused_while_it_drives_a_lit_display() {
    let service = GpuService::new(
        FakeFirmware::default(),
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound), integrated()],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![
                panel_on_integrated(),
                hdmi_on_discrete(OutputState::Connected, true),
            ],
        },
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let error = service.set_driver_loaded(false).expect_err("refused");
    assert!(error.contains("card1-HDMI-A-1"), "{error}");
}

#[test]
fn unloading_the_driver_is_refused_while_processes_hold_it() {
    let service = GpuService::new(
        FakeFirmware::default(),
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound), integrated()],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![panel_on_integrated()],
        },
        FakeDriver::default(),
        FakeConsumers {
            consumers: vec![GpuConsumer {
                pid: 42,
                name: "kwin_wayland".into(),
                system_owned: true,
            }],
        },
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let error = service.set_driver_loaded(false).expect_err("refused");
    assert!(error.contains("kwin_wayland"), "{error}");
}

#[test]
fn unloading_the_driver_is_refused_when_the_panel_has_no_integrated_owner() {
    let service = GpuService::new(
        FakeFirmware::default(),
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound)],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![DisplayOutput {
                name: "card1-eDP-1".into(),
                kind: OutputKind::Internal,
                owner: GpuRole::Discrete,
                state: OutputState::Connected,
                enabled: Some(true),
            }],
        },
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let error = service.set_driver_loaded(false).expect_err("refused");
    assert!(error.contains("internal panel"), "{error}");
}

#[test]
fn loading_the_driver_needs_no_gate() {
    let service = service();
    service.set_driver_loaded(true).expect("loaded");
}

#[test]
fn blocking_the_driver_at_boot_requires_an_integrated_panel_owner() {
    let service = GpuService::new(
        FakeFirmware::default(),
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound)],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![DisplayOutput {
                name: "card1-eDP-1".into(),
                kind: OutputKind::Internal,
                owner: GpuRole::Discrete,
                state: OutputState::Connected,
                enabled: Some(true),
            }],
        },
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    service
        .set_driver_blocked_at_boot(true)
        .expect_err("refused");
    // Unblocking is always allowed: it can only restore a driver.
    service.set_driver_blocked_at_boot(false).expect("allowed");
}

#[test]
fn an_output_whose_modeset_is_unreadable_counts_as_lit() {
    // The unload gate fails closed: "could not tell" is never "dark".
    let service = GpuService::new(
        FakeFirmware::default(),
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound), integrated()],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![
                panel_on_integrated(),
                DisplayOutput {
                    name: "card1-HDMI-A-1".into(),
                    kind: OutputKind::Hdmi,
                    owner: GpuRole::Discrete,
                    state: OutputState::Connected,
                    enabled: None,
                },
            ],
        },
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let error = service.set_driver_loaded(false).expect_err("refused");
    assert!(error.contains("card1-HDMI-A-1"), "{error}");
}

#[test]
fn blocking_the_driver_at_boot_is_refused_while_dgpu_only_is_queued() {
    // The blacklist affects the next boot, so it must judge the mode that boot
    // will run — not only the one running now.
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound), integrated()],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![panel_on_integrated()],
        },
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations {
            stored: RefCell::new(Some(ModeExpectation {
                mode: GpuMode::DGpuOnly,
                boot_id: "boot-a".into(),
            })),
            boot_id: "boot-a".into(),
        },
    );
    let error = service
        .set_driver_blocked_at_boot(true)
        .expect_err("refused");
    assert!(error.contains("DGpuOnly"), "{error}");
}

#[test]
fn observation_skips_the_expensive_consumer_scan_unless_asked() {
    let service = GpuService::new(
        FakeFirmware::default(),
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers {
            consumers: vec![GpuConsumer {
                pid: 10,
                name: "blender".into(),
                system_owned: false,
            }],
        },
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    assert!(service.observe(false).unwrap().consumers.is_empty());
    assert_eq!(service.observe(true).unwrap().consumers.len(), 1);
}

#[test]
fn a_request_without_a_firmware_bridge_fails_instead_of_pretending() {
    let service = GpuService::new(
        FakeFirmware {
            available: false,
            ..Default::default()
        },
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let error = service.request_mode(GpuMode::Auto).expect_err("no bridge");
    assert!(error.contains("unavailable"), "{error}");
    let snapshot = service.observe(false).expect("still observable");
    assert!(snapshot.supported_modes.is_empty());
    assert_eq!(snapshot.active_mode, None);
}

#[test]
fn reselecting_the_active_mode_keeps_a_pending_intent() {
    // dGPU-only is queued for the next boot while Hybrid is still active.
    // Choosing Hybrid again writes nothing — and must not delete the only
    // evidence that a restart is pending, or the next boot surprises the user.
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            ..Default::default()
        },
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations {
            stored: RefCell::new(Some(ModeExpectation {
                mode: GpuMode::DGpuOnly,
                boot_id: "boot-a".into(),
            })),
            boot_id: "boot-a".into(),
        },
    );
    assert_eq!(
        service.request_mode(GpuMode::Hybrid).expect("no-op"),
        ModeRequest::AlreadyActive {
            mode: GpuMode::Hybrid
        }
    );
    assert_eq!(
        service.observe(false).unwrap().expectation.unwrap().mode,
        GpuMode::DGpuOnly
    );
}

#[test]
fn a_refused_firmware_write_leaves_no_expectation_behind() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(Some(GpuMode::Hybrid)),
            reject_with: Some("firmware refused".into()),
            ..Default::default()
        },
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    service
        .request_mode(GpuMode::IGpuOnly)
        .expect_err("refused");
    assert_eq!(service.observe(false).unwrap().expectation, None);
}

#[test]
fn an_unreadable_active_mode_refuses_instead_of_guessing_the_effect() {
    // Reporting a Hybrid→Auto move as reboot-required, or inventing an
    // expectation for it, would both come from treating a read error as
    // "unknown current mode".
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(None),
            ..Default::default()
        },
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    service.request_mode(GpuMode::Auto).expect_err("unreadable");
    assert_eq!(service.observe(false).unwrap().expectation, None);
}

#[test]
fn an_unreadable_mode_after_a_restart_keeps_the_evidence() {
    let service = GpuService::new(
        FakeFirmware {
            available: true,
            supported: GpuMode::ALL.to_vec(),
            active: RefCell::new(None),
            ..Default::default()
        },
        FakeDevices::default(),
        FakeDisplays::default(),
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations {
            stored: RefCell::new(Some(ModeExpectation {
                mode: GpuMode::IGpuOnly,
                boot_id: "boot-previous".into(),
            })),
            boot_id: "boot-a".into(),
        },
    );
    let report = service.reconcile_boot();
    // No fabricated verdict, and the record survives for the next attempt.
    assert_eq!(report.expectation, None);
    assert!(report.warnings.iter().any(|w| w.contains("unreadable")));
    assert!(service.observe(false).unwrap().expectation.is_some());
}

#[test]
fn a_panel_whose_integrated_driver_is_unbound_is_not_a_fallback() {
    // A connected connector is not proof: without a bound driver the
    // integrated GPU cannot put a picture on it.
    let service = GpuService::new(
        FakeFirmware::default(),
        FakeDevices {
            devices: vec![
                discrete(DriverBinding::Bound),
                GpuDevice {
                    driver: DriverBinding::Unbound,
                    ..integrated()
                },
            ],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![panel_on_integrated()],
        },
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    let error = service.set_driver_loaded(false).expect_err("refused");
    assert!(error.contains("integrated"), "{error}");
}

#[test]
fn a_refusal_performs_no_mutation_at_all() {
    // The error message alone is not proof: an implementation that unloaded
    // first and then refused would pass a message-only assertion.
    let service = GpuService::new(
        FakeFirmware::default(),
        FakeDevices {
            devices: vec![discrete(DriverBinding::Bound), integrated()],
            ..Default::default()
        },
        FakeDisplays {
            outputs: vec![
                panel_on_integrated(),
                hdmi_on_discrete(OutputState::Connected, true),
            ],
        },
        FakeDriver::default(),
        FakeConsumers::default(),
        FakeHygiene::default(),
        FakeExpectations::default(),
    );
    service.set_driver_loaded(false).expect_err("refused");
    assert_eq!(*service.driver_unload_calls(), 0);
}

#[test]
fn an_accepted_mode_request_really_writes_to_firmware() {
    let service = service();
    service.request_mode(GpuMode::Auto).expect("accepted");
    assert_eq!(service.firmware_writes(), vec![GpuMode::Auto]);
}

#[test]
fn a_snapshot_states_whether_holders_were_scanned() {
    let service = service();
    assert!(!service.observe(false).unwrap().consumers_scanned);
    assert!(service.observe(true).unwrap().consumers_scanned);
}

fn process(pid: u32, ppid: u32, name: &str, uid: u32) -> ConsumerProcessFact {
    ConsumerProcessFact {
        pid,
        ppid: Some(ppid),
        start_time_ticks: Some(u64::from(pid) * 100),
        uid: Some(uid),
        comm: name.into(),
        exe: Some(format!("/usr/bin/{name}")),
        command: Some(vec![format!("/usr/bin/{name}"), "--gpu".into()]),
        cgroup: Some(vec![format!(
            "/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/app-{name}.scope"
        )]),
    }
}

fn systemd_boundary(uid: u32) -> ConsumerProcessFact {
    ConsumerProcessFact {
        pid: 10,
        ppid: Some(1),
        start_time_ticks: Some(10),
        uid: Some(uid),
        comm: "systemd".into(),
        exe: Some("/usr/lib/systemd/systemd".into()),
        command: Some(vec!["/usr/lib/systemd/systemd".into(), "--user".into()]),
        cgroup: Some(vec![format!(
            "/user.slice/user-{uid}.slice/user@{uid}.service/init.scope"
        )]),
    }
}

fn holder(
    leaf: ConsumerProcessFact,
    app_root: ConsumerProcessFact,
    uid: u32,
) -> ConsumerHolderFact {
    ConsumerHolderFact {
        process: leaf,
        open_nodes: vec![
            DgpuOpenNodeDetail {
                fd: 8,
                target: "/dev/nvidia0".into(),
            },
            DgpuOpenNodeDetail {
                fd: 9,
                target: "/dev/nvidiactl".into(),
            },
        ],
        ancestors: vec![app_root, systemd_boundary(uid)],
        ancestor_chain_complete: true,
    }
}

fn assert_fully_redacted_group(
    group: &super::model::DgpuConsumerGroup,
    protection: DgpuConsumerProtection,
) {
    assert_eq!(group.protection, Some(protection));
    assert!(group.identity.is_none());
    assert_eq!(group.root_pid, 0);
    assert!(group.uid.is_none());
    assert!(group.executable.is_none());
    assert!(group.command.is_none());
    assert!(group.cgroup.is_none());
    assert!(group.holders.is_empty());
    assert!(!group.name.is_empty());
}

fn assert_same_uid_system_group_is_read_only(group: &super::model::DgpuConsumerGroup) {
    assert_eq!(
        group.protection,
        Some(DgpuConsumerProtection::SessionOrSystemProcess)
    );
    assert!(group.identity.is_none());
    assert_ne!(group.root_pid, 0);
    assert!(group.uid.is_none());
    assert!(group.executable.is_none());
    assert!(group.command.is_none());
    assert!(group.cgroup.is_none());
    assert!(!group.holders.is_empty());
    assert!(!group.name.is_empty());
    for holder in &group.holders {
        assert_ne!(holder.pid, 0);
        assert!(!holder.name.is_empty());
        assert!(holder.start_time_ticks.is_none());
        assert!(holder.open_nodes.is_empty());
    }
}

#[test]
fn detailed_inventory_groups_gpu_worker_under_stable_app_root() {
    let root = process(20, 10, "firefox", 1000);
    let worker_a = process(30, 20, "firefox-gpu", 1000);
    let worker_b = process(31, 20, "firefox-gpu", 1000);
    let inventory = group_dgpu_consumers(
        ConsumerFactScan {
            holders: vec![
                holder(worker_a, root.clone(), 1000),
                holder(worker_b, root, 1000),
            ],
            scan_complete: true,
        },
        ConsumerCaller { uid: 1000, pid: 99 },
        "boot-a".into(),
    );
    assert_eq!(inventory.groups.len(), 1);
    assert_eq!(inventory.groups[0].root_pid, 20);
    assert_eq!(inventory.groups[0].holders.len(), 2);
    assert_eq!(inventory.groups[0].protection, None);
    assert_eq!(
        inventory.groups[0].identity.as_ref().unwrap().boot_id,
        "boot-a"
    );
}

#[test]
fn protected_process_name_can_only_disable_the_group() {
    let mut compositor = process(30, 10, "kwin_wayland", 1000);
    compositor.ppid = Some(10);
    let inventory = group_dgpu_consumers(
        ConsumerFactScan {
            holders: vec![ConsumerHolderFact {
                process: compositor,
                open_nodes: vec![DgpuOpenNodeDetail {
                    fd: 7,
                    target: "/dev/dri/renderD129".into(),
                }],
                ancestors: vec![systemd_boundary(1000)],
                ancestor_chain_complete: true,
            }],
            scan_complete: true,
        },
        ConsumerCaller { uid: 1000, pid: 99 },
        "boot-a".into(),
    );
    assert_same_uid_system_group_is_read_only(&inventory.groups[0]);
    assert_eq!(inventory.groups[0].root_pid, 30);
    assert_eq!(inventory.groups[0].holders[0].pid, 30);
    assert_eq!(inventory.groups[0].holders[0].name, "kwin_wayland");
}

#[test]
fn dbus_session_boundary_is_always_protected() {
    for name in ["dbus-daemon", "dbus-broker"] {
        let mut session_bus = process(30, 10, name, 1000);
        session_bus.ppid = Some(10);
        let inventory = group_dgpu_consumers(
            ConsumerFactScan {
                holders: vec![ConsumerHolderFact {
                    process: session_bus,
                    open_nodes: vec![DgpuOpenNodeDetail {
                        fd: 7,
                        target: "/dev/dri/renderD129".into(),
                    }],
                    ancestors: vec![systemd_boundary(1000)],
                    ancestor_chain_complete: true,
                }],
                scan_complete: true,
            },
            ConsumerCaller { uid: 1000, pid: 99 },
            "boot-a".into(),
        );
        assert_same_uid_system_group_is_read_only(&inventory.groups[0]);
    }
}

#[test]
fn session_and_manager_scopes_are_never_application_roots() {
    for cgroup in [
        "/user.slice/user-1000.slice/user@1000.service/session.slice/session-2.scope",
        "/user.slice/user-1000.slice/user@1000.service/background.slice/portal.service",
        "/user.slice/user-1000.slice/user@1000.service/init.scope",
    ] {
        let mut root = process(20, 10, "session-component", 1000);
        root.cgroup = Some(vec![cgroup.into()]);
        let inventory = group_dgpu_consumers(
            ConsumerFactScan {
                holders: vec![holder(process(30, 20, "gpu-worker", 1000), root, 1000)],
                scan_complete: true,
            },
            ConsumerCaller { uid: 1000, pid: 99 },
            "boot-a".into(),
        );
        assert_same_uid_system_group_is_read_only(&inventory.groups[0]);
    }
}

#[test]
fn app_slice_must_match_the_exact_user_manager_hierarchy() {
    let mut root = process(20, 10, "lookalike", 1000);
    root.cgroup = Some(vec![
        "/other.slice/user.slice/user-1000.slice/user@1000.service/app.slice/app-lookalike.scope"
            .into(),
    ]);
    let inventory = group_dgpu_consumers(
        ConsumerFactScan {
            holders: vec![holder(process(30, 20, "gpu-worker", 1000), root, 1000)],
            scan_complete: true,
        },
        ConsumerCaller { uid: 1000, pid: 99 },
        "boot-a".into(),
    );
    assert_same_uid_system_group_is_read_only(&inventory.groups[0]);
}

#[test]
fn foreign_uid_and_missing_chain_are_fail_closed() {
    let foreign = holder(
        process(30, 20, "game", 1001),
        process(20, 10, "launcher", 1001),
        1001,
    );
    let mut incomplete = holder(
        process(40, 21, "browser-gpu", 1000),
        process(21, 10, "browser", 1000),
        1000,
    );
    incomplete.ancestor_chain_complete = false;
    let inventory = group_dgpu_consumers(
        ConsumerFactScan {
            holders: vec![foreign, incomplete],
            scan_complete: true,
        },
        ConsumerCaller { uid: 1000, pid: 99 },
        "boot-a".into(),
    );
    assert!(
        inventory
            .groups
            .iter()
            .any(|group| { group.protection == Some(DgpuConsumerProtection::ForeignUser) })
    );
    let foreign_group = inventory
        .groups
        .iter()
        .find(|group| group.protection == Some(DgpuConsumerProtection::ForeignUser))
        .expect("foreign group");
    assert_fully_redacted_group(foreign_group, DgpuConsumerProtection::ForeignUser);
    let ambiguous_group = inventory
        .groups
        .iter()
        .find(|group| group.protection == Some(DgpuConsumerProtection::AmbiguousParentChain))
        .expect("ambiguous group");
    assert_fully_redacted_group(
        ambiguous_group,
        DgpuConsumerProtection::AmbiguousParentChain,
    );
}

#[test]
fn root_owned_inventory_is_coarse_and_redacted() {
    let inventory = group_dgpu_consumers(
        ConsumerFactScan {
            holders: vec![holder(
                process(30, 20, "root-gpu-service", 0),
                process(20, 10, "root-launcher", 0),
                0,
            )],
            scan_complete: true,
        },
        ConsumerCaller { uid: 1000, pid: 99 },
        "boot-a".into(),
    );
    assert_fully_redacted_group(&inventory.groups[0], DgpuConsumerProtection::RootOwned);
}

#[test]
fn missing_facts_and_the_caller_process_are_redacted() {
    let mut missing = process(30, 20, "racing-process", 1000);
    missing.exe = None;
    let caller_root = process(40, 10, "legionix-gui", 1000);
    let inventory = group_dgpu_consumers(
        ConsumerFactScan {
            holders: vec![
                holder(missing, process(20, 10, "launcher", 1000), 1000),
                holder(process(41, 40, "gpu-worker", 1000), caller_root, 1000),
            ],
            scan_complete: true,
        },
        ConsumerCaller { uid: 1000, pid: 40 },
        "boot-a".into(),
    );
    let missing_group = inventory
        .groups
        .iter()
        .find(|group| group.protection == Some(DgpuConsumerProtection::MissingProcessFacts))
        .expect("missing-facts group");
    assert_fully_redacted_group(missing_group, DgpuConsumerProtection::MissingProcessFacts);
    let caller_group = inventory
        .groups
        .iter()
        .find(|group| group.protection == Some(DgpuConsumerProtection::CallerProcess))
        .expect("caller group");
    assert_fully_redacted_group(caller_group, DgpuConsumerProtection::CallerProcess);
}

#[test]
fn incomplete_global_scan_disables_every_group() {
    let inventory = group_dgpu_consumers(
        ConsumerFactScan {
            holders: vec![holder(
                process(30, 20, "worker", 1000),
                process(20, 10, "game", 1000),
                1000,
            )],
            scan_complete: false,
        },
        ConsumerCaller { uid: 1000, pid: 99 },
        "boot-a".into(),
    );
    assert_fully_redacted_group(&inventory.groups[0], DgpuConsumerProtection::ScanIncomplete);
}

#[test]
fn mixed_system_and_ambiguous_holders_are_fully_redacted_regardless_of_order() {
    let session = ConsumerHolderFact {
        process: process(30, 10, "kwin_wayland", 1000),
        open_nodes: vec![DgpuOpenNodeDetail {
            fd: 7,
            target: "/dev/dri/renderD129".into(),
        }],
        ancestors: vec![systemd_boundary(1000)],
        ancestor_chain_complete: true,
    };
    let ambiguous = ConsumerHolderFact {
        // Same mechanical root key as `session`, but no trustworthy parent
        // chain. The result must not depend on which one is scanned first.
        process: process(30, 10, "ordinary-worker", 1000),
        open_nodes: vec![DgpuOpenNodeDetail {
            fd: 8,
            target: "/dev/dri/renderD129".into(),
        }],
        ancestors: Vec::new(),
        ancestor_chain_complete: false,
    };

    for holders in [
        vec![session.clone(), ambiguous.clone()],
        vec![ambiguous, session],
    ] {
        let inventory = group_dgpu_consumers(
            ConsumerFactScan {
                holders,
                scan_complete: true,
            },
            ConsumerCaller { uid: 1000, pid: 99 },
            "boot-a".into(),
        );
        assert_eq!(inventory.groups.len(), 1);
        assert_fully_redacted_group(
            &inventory.groups[0],
            DgpuConsumerProtection::AmbiguousParentChain,
        );
    }
}
