//! The single place that turns observed state into statements for the user.
//!
//! Keeping this pure and in one function is what prevents two pages from
//! describing the same PCI function differently.

use super::mode::GpuMode;
use super::model::{
    Advisory, DriverBinding, GpuRole, GpuSnapshot, ModeExpectation, OutputKind, OutputState,
};

/// Derive advisories from evidence only. Every branch names the fact it is
/// based on; none of them is inferred from a write having succeeded.
pub fn advise(
    supported_modes: &[GpuMode],
    active_mode: Option<GpuMode>,
    snapshot: &GpuSnapshot,
    expectation: Option<&ModeExpectation>,
    current_boot_id: &str,
) -> Vec<Advisory> {
    let _ = supported_modes;
    let mut advisories = Vec::new();
    let discrete = snapshot.discrete();

    // A request made in an earlier boot that firmware did not honour is the
    // most important thing to say, so it comes first.
    if let Some(expectation) = expectation {
        if expectation.boot_id == current_boot_id {
            advisories.push(Advisory::RebootRequiredForMode {
                mode: expectation.mode,
            });
        } else if let Some(actual) = active_mode
            && actual != expectation.mode
        {
            advisories.push(Advisory::ExpectationUnmet {
                requested: expectation.mode,
                actual,
            });
        }
    }

    // Present but driverless has three causes and only one is a fault. In
    // iGPU-only it is the mode working as intended; while a restart is pending
    // the reboot advisory already explains it, and saying both would contradict
    // the status line.
    let reboot_pending = advisories
        .iter()
        .any(|advisory| matches!(advisory, Advisory::RebootRequiredForMode { .. }));
    if discrete.is_some_and(|device| device.driver == DriverBinding::Unbound) {
        match active_mode {
            Some(mode) if !mode.keeps_discrete() => {
                advisories.push(Advisory::DiscreteOffByPolicy { mode });
            }
            _ if reboot_pending => {}
            _ => advisories.push(Advisory::DriverUnbound),
        }
    }

    // Firmware owns the boot display route; report it instead of forcing it.
    if discrete.is_some_and(|device| device.boot_display_owner) {
        advisories.push(Advisory::DesktopOnDiscrete);
    }

    // HDMI wired to the discrete GPU is the reason iGPU-only loses it. Say so
    // when iGPU-only is active or has just been requested; merely offering the
    // mode is not a user-facing problem and must not leave a permanent banner
    // on every Hybrid/Auto dashboard.
    let hdmi_on_discrete = snapshot
        .outputs
        .iter()
        .any(|output| output.kind == OutputKind::Hdmi && output.owner == GpuRole::Discrete);
    let igpu_only_relevant = active_mode == Some(GpuMode::IGpuOnly)
        || expectation.is_some_and(|expectation| expectation.mode == GpuMode::IGpuOnly);
    if hdmi_on_discrete && igpu_only_relevant {
        advisories.push(Advisory::HdmiOnDiscrete);
    }

    // A blacklist defeats every mode that needs the discrete driver, and it
    // takes effect on the next boot — so judge the mode that boot will run,
    // exactly as the blacklist gate does.
    let next_mode = expectation
        .map(|expectation| expectation.mode)
        .or(active_mode);
    if snapshot.driver.blocked_at_boot
        && let Some(mode) = next_mode
        && mode.keeps_discrete()
        && discrete.is_some()
    {
        advisories.push(Advisory::BlacklistConflictsWithMode { mode });
    }

    // On an iGPU-primary boot, NVIDIA's fbdev client is unnecessary and was
    // measured to keep the dGPU awake after HDMI unplug. This is a
    // recommendation, not a routing mutation: the user explicitly applies it
    // through the graphics control and the kernel uses the setting next boot.
    if discrete.is_some_and(|device| !device.boot_display_owner)
        && !snapshot.framebuffer_boot_vga_only
    {
        advisories.push(Advisory::NvidiaFramebufferRecommended);
    }

    // A connector the kernel reports as unplugged while its modeset is still
    // active is a display the compositor never tore down. Both halves come
    // straight from sysfs, so this needs no vendor query and no guess — and it
    // is the one thing measured to keep the discrete GPU out of runtime
    // suspend. Reported only; the product has no way to disable an output it
    // does not own.
    let stale: Vec<String> = snapshot
        .outputs
        .iter()
        .filter(|output| {
            output.owner == GpuRole::Discrete
                && output.state == OutputState::Disconnected
                && output.enabled == Some(true)
        })
        .map(|output| output.name.clone())
        .collect();
    if !stale.is_empty() {
        advisories.push(Advisory::StaleOutputHoldsDiscrete { outputs: stale });
    }

    advisories
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::model::{DisplayOutput, DriverStatus, GpuDevice, PowerState};

    fn device(role: GpuRole, driver: DriverBinding, boot_owner: bool) -> GpuDevice {
        GpuDevice {
            address: match role {
                GpuRole::Discrete => "0000:01:00.0".into(),
                GpuRole::Integrated => "0000:06:00.0".into(),
            },
            role,
            vendor: match role {
                GpuRole::Discrete => "NVIDIA".into(),
                GpuRole::Integrated => "AMD".into(),
            },
            model: None,
            driver,
            power: PowerState::Active,
            boot_display_owner: boot_owner,
        }
    }

    fn output(name: &str, kind: OutputKind, owner: GpuRole, state: OutputState) -> DisplayOutput {
        DisplayOutput {
            name: name.into(),
            kind,
            owner,
            state,
            enabled: Some(state == OutputState::Connected),
        }
    }

    fn snapshot(devices: Vec<GpuDevice>, outputs: Vec<DisplayOutput>) -> GpuSnapshot {
        GpuSnapshot {
            supported_modes: GpuMode::ALL.to_vec(),
            active_mode: Some(GpuMode::Hybrid),
            deactivation_supported: true,
            devices,
            outputs,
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

    fn hybrid_machine() -> GpuSnapshot {
        snapshot(
            vec![
                device(GpuRole::Discrete, DriverBinding::Bound, false),
                device(GpuRole::Integrated, DriverBinding::Bound, true),
            ],
            vec![
                output(
                    "card1-HDMI-A-1",
                    OutputKind::Hdmi,
                    GpuRole::Discrete,
                    OutputState::Disconnected,
                ),
                output(
                    "card2-eDP-2",
                    OutputKind::Internal,
                    GpuRole::Integrated,
                    OutputState::Connected,
                ),
            ],
        )
    }

    #[test]
    fn healthy_hybrid_machine_does_not_show_an_igpu_only_warning() {
        let snapshot = hybrid_machine();
        let advisories = advise(
            &snapshot.supported_modes,
            Some(GpuMode::Hybrid),
            &snapshot,
            None,
            "boot-a",
        );
        assert!(advisories.is_empty());
    }

    #[test]
    fn i_gpu_boot_vga_recommends_disabling_nvidia_framebuffer() {
        let mut snapshot = hybrid_machine();
        snapshot.framebuffer_boot_vga_only = false;
        let advisories = advise(
            &snapshot.supported_modes,
            Some(GpuMode::Hybrid),
            &snapshot,
            None,
            "boot-a",
        );
        assert!(advisories.contains(&Advisory::NvidiaFramebufferRecommended));

        snapshot.framebuffer_boot_vga_only = true;
        let advisories = advise(
            &snapshot.supported_modes,
            Some(GpuMode::Hybrid),
            &snapshot,
            None,
            "boot-a",
        );
        assert!(!advisories.contains(&Advisory::NvidiaFramebufferRecommended));
    }

    #[test]
    fn unbound_discrete_gpu_is_reported_even_while_powered() {
        let mut snapshot = hybrid_machine();
        snapshot.devices[0].driver = DriverBinding::Unbound;
        let advisories = advise(
            &snapshot.supported_modes,
            Some(GpuMode::Hybrid),
            &snapshot,
            None,
            "boot-a",
        );
        assert!(advisories.contains(&Advisory::DriverUnbound));
    }

    #[test]
    fn an_unbound_discrete_gpu_in_igpu_only_is_the_mode_working_not_a_fault() {
        let mut snapshot = hybrid_machine();
        snapshot.devices[0].driver = DriverBinding::Unbound;
        snapshot.active_mode = Some(GpuMode::IGpuOnly);
        let advisories = advise(
            &snapshot.supported_modes,
            Some(GpuMode::IGpuOnly),
            &snapshot,
            None,
            "boot-a",
        );
        assert!(advisories.contains(&Advisory::DiscreteOffByPolicy {
            mode: GpuMode::IGpuOnly
        }));
        assert!(advisories.contains(&Advisory::HdmiOnDiscrete));
        assert!(!advisories.contains(&Advisory::DriverUnbound));
    }

    #[test]
    fn an_incomplete_driver_scan_is_not_reported_as_unbound() {
        let mut snapshot = hybrid_machine();
        snapshot.devices[0].driver = DriverBinding::Unknown;
        let advisories = advise(
            &snapshot.supported_modes,
            Some(GpuMode::Hybrid),
            &snapshot,
            None,
            "boot-a",
        );
        assert!(!advisories.contains(&Advisory::DriverUnbound));
    }

    #[test]
    fn request_in_this_boot_reports_reboot_required() {
        let snapshot = hybrid_machine();
        let expectation = ModeExpectation {
            mode: GpuMode::IGpuOnly,
            boot_id: "boot-a".into(),
        };
        let advisories = advise(
            &snapshot.supported_modes,
            Some(GpuMode::Hybrid),
            &snapshot,
            Some(&expectation),
            "boot-a",
        );
        assert_eq!(
            advisories.first(),
            Some(&Advisory::RebootRequiredForMode {
                mode: GpuMode::IGpuOnly
            })
        );
    }

    #[test]
    fn request_that_survived_a_reboot_without_taking_effect_is_reported_unmet() {
        let snapshot = hybrid_machine();
        let expectation = ModeExpectation {
            mode: GpuMode::IGpuOnly,
            boot_id: "boot-a".into(),
        };
        let advisories = advise(
            &snapshot.supported_modes,
            Some(GpuMode::Hybrid),
            &snapshot,
            Some(&expectation),
            "boot-b",
        );
        assert_eq!(
            advisories.first(),
            Some(&Advisory::ExpectationUnmet {
                requested: GpuMode::IGpuOnly,
                actual: GpuMode::Hybrid
            })
        );
    }

    #[test]
    fn discrete_boot_display_owner_is_reported_not_corrected() {
        let mut snapshot = hybrid_machine();
        snapshot.devices[0].boot_display_owner = true;
        snapshot.devices[1].boot_display_owner = false;
        let advisories = advise(
            &snapshot.supported_modes,
            Some(GpuMode::Hybrid),
            &snapshot,
            None,
            "boot-a",
        );
        assert!(advisories.contains(&Advisory::DesktopOnDiscrete));
    }

    #[test]
    fn blacklist_conflicts_only_with_modes_that_need_the_discrete_driver() {
        let mut snapshot = hybrid_machine();
        snapshot.driver.blocked_at_boot = true;
        let conflicting = advise(
            &snapshot.supported_modes,
            Some(GpuMode::Hybrid),
            &snapshot,
            None,
            "boot-a",
        );
        assert!(conflicting.contains(&Advisory::BlacklistConflictsWithMode {
            mode: GpuMode::Hybrid
        }));

        let igpu_only = advise(
            &snapshot.supported_modes,
            Some(GpuMode::IGpuOnly),
            &snapshot,
            None,
            "boot-a",
        );
        assert!(
            !igpu_only
                .iter()
                .any(|advisory| matches!(advisory, Advisory::BlacklistConflictsWithMode { .. }))
        );
    }
}

#[cfg(test)]
mod stale_output_tests {
    use super::*;
    use crate::gpu::model::{DisplayOutput, DriverStatus, GpuDevice, PowerState};

    fn machine(state: OutputState, enabled: Option<bool>) -> GpuSnapshot {
        GpuSnapshot {
            supported_modes: GpuMode::ALL.to_vec(),
            active_mode: Some(GpuMode::Hybrid),
            deactivation_supported: true,
            devices: vec![
                GpuDevice {
                    address: "0000:01:00.0".into(),
                    role: GpuRole::Discrete,
                    vendor: "NVIDIA".into(),
                    model: None,
                    driver: DriverBinding::Bound,
                    power: PowerState::Active,
                    boot_display_owner: false,
                },
                GpuDevice {
                    address: "0000:06:00.0".into(),
                    role: GpuRole::Integrated,
                    vendor: "AMD".into(),
                    model: None,
                    driver: DriverBinding::Bound,
                    power: PowerState::Active,
                    boot_display_owner: true,
                },
            ],
            outputs: vec![DisplayOutput {
                name: "card1-HDMI-A-1".into(),
                kind: OutputKind::Hdmi,
                owner: GpuRole::Discrete,
                state,
                enabled,
            }],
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

    fn advise_for(snapshot: &GpuSnapshot) -> Vec<Advisory> {
        advise(
            &snapshot.supported_modes,
            snapshot.active_mode,
            snapshot,
            None,
            "boot-a",
        )
    }

    #[test]
    fn an_unplugged_output_still_programmed_is_reported_by_name() {
        let snapshot = machine(OutputState::Disconnected, Some(true));
        assert!(
            advise_for(&snapshot).contains(&Advisory::StaleOutputHoldsDiscrete {
                outputs: vec!["card1-HDMI-A-1".into()]
            })
        );
    }

    #[test]
    fn an_output_the_compositor_tore_down_is_not_reported() {
        // The healthy end state measured after a fresh compositor: unplugged and
        // no longer programmed, with the device free to suspend.
        let snapshot = machine(OutputState::Disconnected, Some(false));
        assert!(
            !advise_for(&snapshot)
                .iter()
                .any(|advisory| matches!(advisory, Advisory::StaleOutputHoldsDiscrete { .. }))
        );
    }

    #[test]
    fn a_connected_and_programmed_display_is_not_stale() {
        let snapshot = machine(OutputState::Connected, Some(true));
        assert!(
            !advise_for(&snapshot)
                .iter()
                .any(|advisory| matches!(advisory, Advisory::StaleOutputHoldsDiscrete { .. }))
        );
    }

    #[test]
    fn an_unreadable_modeset_is_never_called_stale() {
        // `None` means the attribute could not be read. Naming an output stale
        // on that basis would tell the user a fault we did not observe.
        for state in [OutputState::Disconnected, OutputState::Unknown] {
            let snapshot = machine(state, None);
            assert!(
                !advise_for(&snapshot)
                    .iter()
                    .any(|advisory| matches!(advisory, Advisory::StaleOutputHoldsDiscrete { .. })),
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_stale_output_on_the_integrated_gpu_is_not_this_advisory() {
        // The statement is about the discrete GPU failing to suspend; the
        // integrated one has no runtime suspend to lose here.
        let mut snapshot = machine(OutputState::Disconnected, Some(true));
        snapshot.outputs[0].owner = GpuRole::Integrated;
        assert!(
            !advise_for(&snapshot)
                .iter()
                .any(|advisory| matches!(advisory, Advisory::StaleOutputHoldsDiscrete { .. }))
        );
    }
}
