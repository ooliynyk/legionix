//! Outer-adapter mapping from the GPU domain into the versioned API contract.

use legionix_api::gpu as api;
use legionix_core::gpu as domain;
use legionix_core::gpu::model::{DriverRemovalBlock, GpuConsumer, ModeExpectation};

pub(crate) fn gpu_state_response(snapshot: domain::GpuSnapshot) -> api::GpuStateResponse {
    api::GpuStateResponse::new(map_snapshot(snapshot))
}

fn map_snapshot(snapshot: domain::GpuSnapshot) -> api::GpuSnapshot {
    api::GpuSnapshot {
        supported_modes: snapshot.supported_modes.into_iter().map(map_mode).collect(),
        active_mode: snapshot.active_mode.map(map_mode),
        deactivation_supported: snapshot.deactivation_supported,
        devices: snapshot.devices.into_iter().map(map_device).collect(),
        outputs: snapshot.outputs.into_iter().map(map_output).collect(),
        driver: map_driver_status(snapshot.driver),
        consumers: snapshot.consumers.into_iter().map(map_consumer).collect(),
        consumers_scanned: snapshot.consumers_scanned,
        framebuffer_boot_vga_only: snapshot.framebuffer_boot_vga_only,
        discrete_recovery: snapshot.discrete_recovery.map(map_recovery_state),
        expectation: snapshot.expectation.map(map_expectation),
        // `GpuService::observe` reaches this field only after it has produced
        // the domain-owned gate, including `None` as an explicit allow.
        driver_removal_observed: true,
        driver_removal_block: snapshot.driver_removal_block.map(map_driver_removal_block),
        advisories: snapshot.advisories.into_iter().map(map_advisory).collect(),
    }
}

fn map_mode(mode: domain::GpuMode) -> api::GpuMode {
    match mode {
        domain::GpuMode::Hybrid => api::GpuMode::Hybrid,
        domain::GpuMode::IGpuOnly => api::GpuMode::IGpuOnly,
        domain::GpuMode::Auto => api::GpuMode::Auto,
        domain::GpuMode::DGpuOnly => api::GpuMode::DGpuOnly,
    }
}

fn map_role(role: domain::GpuRole) -> api::GpuRole {
    match role {
        domain::GpuRole::Integrated => api::GpuRole::Integrated,
        domain::GpuRole::Discrete => api::GpuRole::Discrete,
    }
}

fn map_driver_binding(binding: domain::DriverBinding) -> api::DriverBinding {
    match binding {
        domain::DriverBinding::Bound => api::DriverBinding::Bound,
        domain::DriverBinding::Unbound => api::DriverBinding::Unbound,
        domain::DriverBinding::Unknown => api::DriverBinding::Unknown,
    }
}

fn map_power_state(state: domain::PowerState) -> api::PowerState {
    match state {
        domain::PowerState::Active => api::PowerState::Active,
        domain::PowerState::Suspended => api::PowerState::Suspended,
        domain::PowerState::Unknown => api::PowerState::Unknown,
    }
}

fn map_output_kind(kind: domain::OutputKind) -> api::OutputKind {
    match kind {
        domain::OutputKind::Internal => api::OutputKind::Internal,
        domain::OutputKind::Hdmi => api::OutputKind::Hdmi,
        domain::OutputKind::DisplayPort => api::OutputKind::DisplayPort,
        domain::OutputKind::Other => api::OutputKind::Other,
    }
}

fn map_output_state(state: domain::OutputState) -> api::OutputState {
    match state {
        domain::OutputState::Connected => api::OutputState::Connected,
        domain::OutputState::Disconnected => api::OutputState::Disconnected,
        domain::OutputState::Unknown => api::OutputState::Unknown,
    }
}

fn map_device(device: domain::GpuDevice) -> api::GpuDevice {
    api::GpuDevice {
        address: device.address,
        role: map_role(device.role),
        vendor: device.vendor,
        model: device.model,
        driver: map_driver_binding(device.driver),
        power: map_power_state(device.power),
        boot_display_owner: device.boot_display_owner,
    }
}

fn map_output(output: domain::DisplayOutput) -> api::DisplayOutput {
    api::DisplayOutput {
        name: output.name,
        kind: map_output_kind(output.kind),
        owner: map_role(output.owner),
        state: map_output_state(output.state),
        enabled: output.enabled,
    }
}

fn map_driver_status(status: domain::DriverStatus) -> api::DriverStatus {
    api::DriverStatus {
        modules_loaded: status.modules_loaded,
        blocked_at_boot: status.blocked_at_boot,
    }
}

fn map_discrete_driver_binding(
    binding: domain::DiscreteDriverBinding,
) -> api::DiscreteDriverBinding {
    match binding {
        domain::DiscreteDriverBinding::Nvidia => api::DiscreteDriverBinding::Nvidia,
        domain::DiscreteDriverBinding::Unbound => api::DiscreteDriverBinding::Unbound,
        domain::DiscreteDriverBinding::Foreign => api::DiscreteDriverBinding::Foreign,
        domain::DiscreteDriverBinding::Unknown => api::DiscreteDriverBinding::Unknown,
    }
}

fn map_recovery_state(state: domain::DiscreteRecoveryState) -> api::DiscreteRecoveryState {
    api::DiscreteRecoveryState {
        observation_complete: state.observation_complete,
        firmware_mode: state.firmware_mode.map(map_mode),
        managed_boot_blacklisted: state.managed_boot_blacklisted,
        foreign_boot_blacklisted: state.foreign_boot_blacklisted,
        pending_mode: state.pending_mode.map(map_mode),
        boot_blacklisted: state.boot_blacklisted,
        modules_loaded: state.modules_loaded,
        binding: map_discrete_driver_binding(state.binding),
        nvidia_drm_available: state.nvidia_drm_available,
        enabled_now: state.enabled_now,
        recovery_required: state.recovery_required,
        can_enable_discrete_graphics: state.can_enable_discrete_graphics,
    }
}

fn map_consumer(consumer: GpuConsumer) -> api::GpuConsumer {
    api::GpuConsumer {
        pid: consumer.pid,
        name: consumer.name,
        system_owned: consumer.system_owned,
    }
}

fn map_expectation(expectation: ModeExpectation) -> api::ModeExpectation {
    api::ModeExpectation {
        mode: map_mode(expectation.mode),
        boot_id: expectation.boot_id,
    }
}

fn map_driver_removal_block(block: DriverRemovalBlock) -> api::DriverRemovalBlock {
    match block {
        DriverRemovalBlock::DrivesOutput { outputs } => {
            api::DriverRemovalBlock::DrivesOutput { outputs }
        }
        DriverRemovalBlock::NoIntegratedPanel => api::DriverRemovalBlock::NoIntegratedPanel,
        DriverRemovalBlock::Held { holders } => api::DriverRemovalBlock::Held { holders },
        DriverRemovalBlock::BindingUnknown => api::DriverRemovalBlock::BindingUnknown,
        DriverRemovalBlock::HoldersUnverified => api::DriverRemovalBlock::HoldersUnverified,
    }
}

fn map_advisory(advisory: domain::Advisory) -> api::Advisory {
    match advisory {
        domain::Advisory::RebootRequiredForMode { mode } => api::Advisory::RebootRequiredForMode {
            mode: map_mode(mode),
        },
        domain::Advisory::DriverUnbound => api::Advisory::DriverUnbound,
        domain::Advisory::DiscreteOffByPolicy { mode } => api::Advisory::DiscreteOffByPolicy {
            mode: map_mode(mode),
        },
        domain::Advisory::HdmiOnDiscrete => api::Advisory::HdmiOnDiscrete,
        domain::Advisory::DesktopOnDiscrete => api::Advisory::DesktopOnDiscrete,
        domain::Advisory::BlacklistConflictsWithMode { mode } => {
            api::Advisory::BlacklistConflictsWithMode {
                mode: map_mode(mode),
            }
        }
        domain::Advisory::NvidiaFramebufferRecommended => {
            api::Advisory::NvidiaFramebufferRecommended
        }
        domain::Advisory::StaleOutputHoldsDiscrete { outputs } => {
            api::Advisory::StaleOutputHoldsDiscrete { outputs }
        }
        domain::Advisory::ExpectationUnmet { requested, actual } => {
            api::Advisory::ExpectationUnmet {
                requested: map_mode(requested),
                actual: map_mode(actual),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use legionix_api::gpu::GPU_STATE_V1_VERSION;

    fn representative_snapshot() -> domain::GpuSnapshot {
        domain::GpuSnapshot {
            supported_modes: domain::GpuMode::ALL.to_vec(),
            active_mode: Some(domain::GpuMode::Auto),
            deactivation_supported: true,
            devices: vec![domain::GpuDevice {
                address: "0000:01:00.0".into(),
                role: domain::GpuRole::Discrete,
                vendor: "10de".into(),
                model: Some("GeForce RTX".into()),
                driver: domain::DriverBinding::Bound,
                power: domain::PowerState::Suspended,
                boot_display_owner: true,
            }],
            outputs: vec![domain::DisplayOutput {
                name: "HDMI-A-1".into(),
                kind: domain::OutputKind::Hdmi,
                owner: domain::GpuRole::Discrete,
                state: domain::OutputState::Disconnected,
                enabled: Some(false),
            }],
            driver: domain::DriverStatus {
                modules_loaded: vec!["nvidia".into(), "nvidia_drm".into()],
                blocked_at_boot: true,
            },
            consumers: vec![GpuConsumer {
                pid: 4242,
                name: "renderer".into(),
                system_owned: false,
            }],
            consumers_scanned: true,
            framebuffer_boot_vga_only: true,
            discrete_recovery: Some(domain::DiscreteRecoveryState {
                observation_complete: true,
                firmware_mode: Some(domain::GpuMode::Hybrid),
                managed_boot_blacklisted: true,
                foreign_boot_blacklisted: false,
                pending_mode: Some(domain::GpuMode::IGpuOnly),
                boot_blacklisted: true,
                modules_loaded: vec!["nvidia".into()],
                binding: domain::DiscreteDriverBinding::Nvidia,
                nvidia_drm_available: true,
                enabled_now: false,
                recovery_required: true,
                can_enable_discrete_graphics: true,
            }),
            expectation: Some(ModeExpectation {
                mode: domain::GpuMode::DGpuOnly,
                boot_id: "boot-id".into(),
            }),
            driver_removal_block: Some(DriverRemovalBlock::Held {
                holders: vec!["renderer".into()],
            }),
            advisories: vec![domain::Advisory::StaleOutputHoldsDiscrete {
                outputs: vec!["HDMI-A-1".into()],
            }],
        }
    }

    #[test]
    fn maps_complete_snapshot_without_losing_data() {
        let response = gpu_state_response(representative_snapshot());

        assert_eq!(response.api_version, GPU_STATE_V1_VERSION);
        assert_eq!(response.snapshot.supported_modes.len(), 4);
        assert_eq!(response.snapshot.active_mode, Some(api::GpuMode::Auto));
        assert!(response.snapshot.deactivation_supported);
        assert_eq!(response.snapshot.devices[0].address, "0000:01:00.0");
        assert_eq!(
            response.snapshot.devices[0].model.as_deref(),
            Some("GeForce RTX")
        );
        assert!(response.snapshot.devices[0].boot_display_owner);
        assert_eq!(response.snapshot.outputs[0].enabled, Some(false));
        assert_eq!(
            response.snapshot.driver.modules_loaded,
            ["nvidia", "nvidia_drm"]
        );
        assert!(response.snapshot.driver.blocked_at_boot);
        assert_eq!(response.snapshot.consumers[0].pid, 4242);
        assert!(response.snapshot.consumers_scanned);
        assert!(response.snapshot.framebuffer_boot_vga_only);
        let recovery = response.snapshot.discrete_recovery.expect("recovery state");
        assert_eq!(recovery.pending_mode, Some(api::GpuMode::IGpuOnly));
        assert_eq!(recovery.binding, api::DiscreteDriverBinding::Nvidia);
        assert!(recovery.can_enable_discrete_graphics);
        assert_eq!(
            response.snapshot.expectation.expect("expectation").boot_id,
            "boot-id"
        );
        assert!(response.snapshot.driver_removal_observed);
        assert!(matches!(
            response.snapshot.driver_removal_block,
            Some(api::DriverRemovalBlock::Held { ref holders }) if holders == &["renderer"]
        ));
        assert!(matches!(
            response.snapshot.advisories.as_slice(),
            [api::Advisory::StaleOutputHoldsDiscrete { outputs }] if outputs == &["HDMI-A-1"]
        ));
    }

    #[test]
    fn cheap_holder_observation_stays_explicitly_blocked_on_the_wire() {
        let mut snapshot = representative_snapshot();
        snapshot.consumers_scanned = false;
        snapshot.driver_removal_block = Some(DriverRemovalBlock::HoldersUnverified);

        let response = gpu_state_response(snapshot);
        assert!(response.snapshot.driver_removal_observed);
        assert!(matches!(
            response.snapshot.driver_removal_block.as_ref(),
            Some(api::DriverRemovalBlock::HoldersUnverified)
        ));

        let payload = serde_json::to_string(&response).expect("serialize typed GPU response");
        let decoded: api::GpuStateResponse =
            serde_json::from_str(&payload).expect("decode typed GPU response");
        assert!(!decoded.snapshot.consumers_scanned);
        assert!(decoded.snapshot.driver_removal_observed);
        assert!(matches!(
            decoded.snapshot.driver_removal_block,
            Some(api::DriverRemovalBlock::HoldersUnverified)
        ));
    }

    #[test]
    fn maps_every_enum_variant_explicitly() {
        for (domain, api) in [
            (domain::GpuMode::Hybrid, api::GpuMode::Hybrid),
            (domain::GpuMode::IGpuOnly, api::GpuMode::IGpuOnly),
            (domain::GpuMode::Auto, api::GpuMode::Auto),
            (domain::GpuMode::DGpuOnly, api::GpuMode::DGpuOnly),
        ] {
            assert_eq!(map_mode(domain), api);
        }
        assert_eq!(
            map_role(domain::GpuRole::Integrated),
            api::GpuRole::Integrated
        );
        assert_eq!(map_role(domain::GpuRole::Discrete), api::GpuRole::Discrete);

        for (domain, api) in [
            (domain::DriverBinding::Bound, api::DriverBinding::Bound),
            (domain::DriverBinding::Unbound, api::DriverBinding::Unbound),
            (domain::DriverBinding::Unknown, api::DriverBinding::Unknown),
        ] {
            assert_eq!(map_driver_binding(domain), api);
        }
        for (domain, api) in [
            (domain::PowerState::Active, api::PowerState::Active),
            (domain::PowerState::Suspended, api::PowerState::Suspended),
            (domain::PowerState::Unknown, api::PowerState::Unknown),
        ] {
            assert_eq!(map_power_state(domain), api);
        }
        for (domain, api) in [
            (domain::OutputKind::Internal, api::OutputKind::Internal),
            (domain::OutputKind::Hdmi, api::OutputKind::Hdmi),
            (
                domain::OutputKind::DisplayPort,
                api::OutputKind::DisplayPort,
            ),
            (domain::OutputKind::Other, api::OutputKind::Other),
        ] {
            assert_eq!(map_output_kind(domain), api);
        }
        for (domain, api) in [
            (domain::OutputState::Connected, api::OutputState::Connected),
            (
                domain::OutputState::Disconnected,
                api::OutputState::Disconnected,
            ),
            (domain::OutputState::Unknown, api::OutputState::Unknown),
        ] {
            assert_eq!(map_output_state(domain), api);
        }
        for (domain, api) in [
            (
                domain::DiscreteDriverBinding::Nvidia,
                api::DiscreteDriverBinding::Nvidia,
            ),
            (
                domain::DiscreteDriverBinding::Unbound,
                api::DiscreteDriverBinding::Unbound,
            ),
            (
                domain::DiscreteDriverBinding::Foreign,
                api::DiscreteDriverBinding::Foreign,
            ),
            (
                domain::DiscreteDriverBinding::Unknown,
                api::DiscreteDriverBinding::Unknown,
            ),
        ] {
            assert_eq!(map_discrete_driver_binding(domain), api);
        }
    }

    #[test]
    fn maps_every_advisory_variant() {
        let advisories = vec![
            domain::Advisory::RebootRequiredForMode {
                mode: domain::GpuMode::Hybrid,
            },
            domain::Advisory::DriverUnbound,
            domain::Advisory::DiscreteOffByPolicy {
                mode: domain::GpuMode::IGpuOnly,
            },
            domain::Advisory::HdmiOnDiscrete,
            domain::Advisory::DesktopOnDiscrete,
            domain::Advisory::BlacklistConflictsWithMode {
                mode: domain::GpuMode::Auto,
            },
            domain::Advisory::NvidiaFramebufferRecommended,
            domain::Advisory::StaleOutputHoldsDiscrete {
                outputs: vec!["DP-1".into()],
            },
            domain::Advisory::ExpectationUnmet {
                requested: domain::GpuMode::DGpuOnly,
                actual: domain::GpuMode::Hybrid,
            },
        ];

        let mapped: Vec<_> = advisories.into_iter().map(map_advisory).collect();
        assert_eq!(mapped.len(), 9);
        assert!(matches!(
            mapped[0],
            api::Advisory::RebootRequiredForMode {
                mode: api::GpuMode::Hybrid
            }
        ));
        assert!(matches!(mapped[1], api::Advisory::DriverUnbound));
        assert!(matches!(
            mapped[2],
            api::Advisory::DiscreteOffByPolicy {
                mode: api::GpuMode::IGpuOnly
            }
        ));
        assert!(matches!(mapped[3], api::Advisory::HdmiOnDiscrete));
        assert!(matches!(mapped[4], api::Advisory::DesktopOnDiscrete));
        assert!(matches!(
            mapped[5],
            api::Advisory::BlacklistConflictsWithMode {
                mode: api::GpuMode::Auto
            }
        ));
        assert!(matches!(
            mapped[6],
            api::Advisory::NvidiaFramebufferRecommended
        ));
        assert!(
            matches!(mapped[7], api::Advisory::StaleOutputHoldsDiscrete { ref outputs } if outputs == &["DP-1"])
        );
        assert!(matches!(
            mapped[8],
            api::Advisory::ExpectationUnmet {
                requested: api::GpuMode::DGpuOnly,
                actual: api::GpuMode::Hybrid
            }
        ));
    }

    #[test]
    fn maps_every_driver_removal_block_variant() {
        let cases = [
            DriverRemovalBlock::DrivesOutput {
                outputs: vec!["HDMI-A-1".into()],
            },
            DriverRemovalBlock::NoIntegratedPanel,
            DriverRemovalBlock::Held {
                holders: vec!["renderer".into()],
            },
            DriverRemovalBlock::BindingUnknown,
            DriverRemovalBlock::HoldersUnverified,
        ];
        let mapped: Vec<_> = cases.into_iter().map(map_driver_removal_block).collect();
        assert!(
            matches!(mapped[0], api::DriverRemovalBlock::DrivesOutput { ref outputs } if outputs == &["HDMI-A-1"])
        );
        assert!(matches!(
            mapped[1],
            api::DriverRemovalBlock::NoIntegratedPanel
        ));
        assert!(
            matches!(mapped[2], api::DriverRemovalBlock::Held { ref holders } if holders == &["renderer"])
        );
        assert!(matches!(mapped[3], api::DriverRemovalBlock::BindingUnknown));
        assert!(matches!(
            mapped[4],
            api::DriverRemovalBlock::HoldersUnverified
        ));
    }
}
