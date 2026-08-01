//! Read-only GPU transport models.
//!
//! This module mirrors the meaning of the GPU domain snapshot without making
//! the transport layer depend on the domain implementation.

use serde::{Deserialize, Serialize};

/// Wire-schema version of the `GpuStateV1` endpoint.
///
/// This is deliberately endpoint-specific: adding another application API
/// endpoint must not silently change the schema promised by an existing V1
/// method.
pub const GPU_STATE_V1_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuMode {
    #[serde(rename = "hybrid")]
    Hybrid,
    #[serde(rename = "igpu_only")]
    IGpuOnly,
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "dgpu_only")]
    DGpuOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuRole {
    Integrated,
    Discrete,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverBinding {
    Bound,
    Unbound,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    Active,
    Suspended,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputKind {
    Internal,
    Hdmi,
    DisplayPort,
    #[default]
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputState {
    Connected,
    Disconnected,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayOutput {
    pub name: String,
    #[serde(default)]
    pub kind: OutputKind,
    pub owner: GpuRole,
    #[serde(default)]
    pub state: OutputState,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuDevice {
    pub address: String,
    pub role: GpuRole,
    pub vendor: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub driver: DriverBinding,
    #[serde(default)]
    pub power: PowerState,
    #[serde(default)]
    pub boot_display_owner: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverStatus {
    #[serde(default)]
    pub modules_loaded: Vec<String>,
    #[serde(default)]
    pub blocked_at_boot: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscreteDriverBinding {
    Nvidia,
    Unbound,
    Foreign,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscreteRecoveryState {
    #[serde(default)]
    pub observation_complete: bool,
    #[serde(default)]
    pub firmware_mode: Option<GpuMode>,
    #[serde(default)]
    pub managed_boot_blacklisted: bool,
    #[serde(default)]
    pub foreign_boot_blacklisted: bool,
    #[serde(default)]
    pub pending_mode: Option<GpuMode>,
    #[serde(default)]
    pub boot_blacklisted: bool,
    #[serde(default)]
    pub modules_loaded: Vec<String>,
    #[serde(default)]
    pub binding: DiscreteDriverBinding,
    #[serde(default)]
    pub nvidia_drm_available: bool,
    #[serde(default)]
    pub enabled_now: bool,
    #[serde(default)]
    pub recovery_required: bool,
    #[serde(default)]
    pub can_enable_discrete_graphics: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuConsumer {
    pub pid: u32,
    pub name: String,
    #[serde(default)]
    pub system_owned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeExpectation {
    pub mode: GpuMode,
    pub boot_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Advisory {
    RebootRequiredForMode { mode: GpuMode },
    DriverUnbound,
    DiscreteOffByPolicy { mode: GpuMode },
    HdmiOnDiscrete,
    DesktopOnDiscrete,
    BlacklistConflictsWithMode { mode: GpuMode },
    NvidiaFramebufferRecommended,
    StaleOutputHoldsDiscrete { outputs: Vec<String> },
    ExpectationUnmet { requested: GpuMode, actual: GpuMode },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum DriverRemovalBlock {
    DrivesOutput { outputs: Vec<String> },
    NoIntegratedPanel,
    Held { holders: Vec<String> },
    BindingUnknown,
    HoldersUnverified,
}

/// Complete read-only GPU state returned by the application API.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuSnapshot {
    #[serde(default)]
    pub supported_modes: Vec<GpuMode>,
    #[serde(default)]
    pub active_mode: Option<GpuMode>,
    #[serde(default)]
    pub deactivation_supported: bool,
    #[serde(default)]
    pub devices: Vec<GpuDevice>,
    #[serde(default)]
    pub outputs: Vec<DisplayOutput>,
    #[serde(default)]
    pub driver: DriverStatus,
    #[serde(default)]
    pub consumers: Vec<GpuConsumer>,
    #[serde(default)]
    pub consumers_scanned: bool,
    #[serde(default)]
    pub framebuffer_boot_vga_only: bool,
    #[serde(default)]
    pub discrete_recovery: Option<DiscreteRecoveryState>,
    #[serde(default)]
    pub expectation: Option<ModeExpectation>,
    /// True only when the daemon performed the authoritative driver-removal
    /// gate. A missing/older field must fail closed in clients rather than
    /// making an unload action appear safe merely because no block was sent.
    #[serde(default)]
    pub driver_removal_observed: bool,
    #[serde(default)]
    pub driver_removal_block: Option<DriverRemovalBlock>,
    #[serde(default)]
    pub advisories: Vec<Advisory>,
}

/// Parameters for an authoritative GPU state observation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuStateQuery {
    #[serde(default)]
    pub scan_consumers: bool,
}

/// Versioned envelope around a GPU state observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuStateResponse {
    pub api_version: u16,
    pub snapshot: GpuSnapshot,
}

impl Default for GpuStateResponse {
    fn default() -> Self {
        Self::new(GpuSnapshot::default())
    }
}

impl GpuStateResponse {
    pub fn new(snapshot: GpuSnapshot) -> Self {
        Self {
            api_version: GPU_STATE_V1_VERSION,
            snapshot,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn representative_snapshot() -> GpuSnapshot {
        GpuSnapshot {
            supported_modes: vec![GpuMode::Hybrid, GpuMode::IGpuOnly],
            active_mode: Some(GpuMode::Hybrid),
            deactivation_supported: true,
            devices: vec![GpuDevice {
                address: "0000:01:00.0".into(),
                role: GpuRole::Discrete,
                vendor: "NVIDIA".into(),
                model: Some("GeForce RTX".into()),
                driver: DriverBinding::Bound,
                power: PowerState::Active,
                boot_display_owner: false,
            }],
            outputs: vec![DisplayOutput {
                name: "HDMI-A-1".into(),
                kind: OutputKind::Hdmi,
                owner: GpuRole::Discrete,
                state: OutputState::Disconnected,
                enabled: Some(false),
            }],
            driver: DriverStatus {
                modules_loaded: vec!["nvidia".into(), "nvidia_drm".into()],
                blocked_at_boot: false,
            },
            consumers: vec![GpuConsumer {
                pid: 4242,
                name: "example".into(),
                system_owned: false,
            }],
            consumers_scanned: true,
            framebuffer_boot_vga_only: true,
            discrete_recovery: Some(DiscreteRecoveryState {
                observation_complete: true,
                firmware_mode: Some(GpuMode::Hybrid),
                modules_loaded: vec!["nvidia".into()],
                binding: DiscreteDriverBinding::Nvidia,
                nvidia_drm_available: true,
                enabled_now: true,
                ..DiscreteRecoveryState::default()
            }),
            expectation: Some(ModeExpectation {
                mode: GpuMode::IGpuOnly,
                boot_id: "boot-id".into(),
            }),
            driver_removal_observed: true,
            driver_removal_block: Some(DriverRemovalBlock::Held {
                holders: vec!["example".into()],
            }),
            advisories: vec![Advisory::StaleOutputHoldsDiscrete {
                outputs: vec!["HDMI-A-1".into()],
            }],
        }
    }

    #[test]
    fn gpu_state_response_round_trips_through_compact_json() {
        let response = GpuStateResponse::new(representative_snapshot());
        let json = serde_json::to_string(&response).expect("serialize response");
        assert!(!json.contains('\n'));
        assert_eq!(
            serde_json::from_str::<GpuStateResponse>(&json).expect("deserialize response"),
            response
        );
    }

    #[test]
    fn additive_fields_default_in_the_fail_closed_direction() {
        let response: GpuStateResponse = serde_json::from_str(&format!(
            r#"{{"api_version":{GPU_STATE_V1_VERSION},"snapshot":{{}}}}"#
        ))
        .expect("deserialize minimal response");

        assert!(!response.snapshot.consumers_scanned);
        assert!(response.snapshot.consumers.is_empty());
        assert!(response.snapshot.discrete_recovery.is_none());
        assert!(!response.snapshot.driver_removal_observed);
        assert!(response.snapshot.driver_removal_block.is_none());
    }

    #[test]
    fn response_requires_an_explicit_api_version() {
        assert!(serde_json::from_str::<GpuStateResponse>(r#"{"snapshot":{}}"#).is_err());
    }

    #[test]
    fn response_requires_an_explicit_snapshot() {
        assert!(
            serde_json::from_str::<GpuStateResponse>(&format!(
                r#"{{"api_version":{GPU_STATE_V1_VERSION}}}"#
            ))
            .is_err()
        );
    }

    #[test]
    fn query_uses_the_legacy_field_name_and_defaults_to_a_cheap_scan() {
        assert_eq!(
            serde_json::to_string(&GpuStateQuery {
                scan_consumers: true
            })
            .expect("serialize query"),
            r#"{"scan_consumers":true}"#
        );
        assert!(
            !serde_json::from_str::<GpuStateQuery>("{}")
                .expect("deserialize default query")
                .scan_consumers
        );
    }

    #[test]
    fn gpu_mode_names_match_the_existing_wire_contract() {
        assert_eq!(
            serde_json::to_string(&[
                GpuMode::Hybrid,
                GpuMode::IGpuOnly,
                GpuMode::Auto,
                GpuMode::DGpuOnly,
            ])
            .expect("serialize modes"),
            r#"["hybrid","igpu_only","auto","dgpu_only"]"#
        );
        assert_eq!(
            GpuStateResponse::default().api_version,
            GPU_STATE_V1_VERSION
        );
    }
}
