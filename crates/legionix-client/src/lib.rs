//! Blocking transport adapter for the Legionix system daemon.
//!
//! This crate deliberately owns only the `dev.legionix.Manager1` D-Bus ABI.
//! It has no sysfs, hardware, policy, localization or UI knowledge. New
//! application clients use [`Client`] so JSON compatibility details end here;
//! the raw proxy remains temporarily for unmigrated call sites.

use legionix_api::gpu::{GPU_STATE_V1_VERSION, GpuStateQuery, GpuStateResponse};
use legionix_api::profile::{PLATFORM_PROFILE_STATE_V1_VERSION, PlatformProfileStateResponse};
use std::collections::BTreeSet;
use thiserror::Error;
use zbus::blocking::{Connection, fdo::DBusProxy};
use zbus::proxy;

#[proxy(
    interface = "dev.legionix.Manager1",
    default_service = "dev.legionix",
    default_path = "/dev/legionix"
)]
pub trait Manager {
    fn status(&self) -> zbus::Result<String>;
    fn telemetry(&self) -> zbus::Result<String>;
    fn platform_profile_state_v1(&self) -> zbus::Result<String>;
    fn set_profile(&self, profile: &str) -> zbus::Result<()>;
    fn apply_profile_state(
        &self,
        profile: &str,
        tunables_json: &str,
        fan_curve: Vec<u8>,
    ) -> zbus::Result<String>;
    fn profile_tunables(&self) -> zbus::Result<String>;
    fn apply_profile_tunables(&self, tunables_json: &str) -> zbus::Result<String>;
    fn set_attribute(&self, name: &str, value: i64) -> zbus::Result<()>;
    fn apply_tunables(&self, tunables_json: &str) -> zbus::Result<String>;
    fn set_battery_conservation(&self, enabled: bool) -> zbus::Result<()>;
    fn set_rapid_charge(&self, enabled: bool) -> zbus::Result<()>;
    fn set_fn_lock(&self, enabled: bool) -> zbus::Result<()>;
    fn set_camera_power(&self, enabled: bool) -> zbus::Result<()>;
    fn set_usb_charging(&self, enabled: bool) -> zbus::Result<()>;
    fn gpu_state(&self, scan_consumers: bool) -> zbus::Result<String>;
    fn gpu_state_v1(&self, scan_consumers: bool) -> zbus::Result<String>;
    fn detailed_dgpu_consumers(&self) -> zbus::Result<String>;
    fn terminate_dgpu_consumer(&self, identity_json: &str) -> zbus::Result<String>;
    fn terminate_dgpu_consumers(&self, identities_json: &str) -> zbus::Result<String>;
    fn request_gpu_mode(&self, mode: u32) -> zbus::Result<String>;
    fn enable_discrete_graphics(&self) -> zbus::Result<String>;
    fn reconcile_gpu(&self) -> zbus::Result<String>;
    fn reprobe_gpu_devices(&self) -> zbus::Result<String>;
    fn deactivate_dgpu(&self) -> zbus::Result<()>;
    fn unload_nvidia_modules(&self) -> zbus::Result<()>;
    fn load_nvidia_modules(&self) -> zbus::Result<()>;
    fn set_nvidia_boot_blacklisted(&self, enabled: bool) -> zbus::Result<()>;
    fn set_nvidia_framebuffer_boot_vga_only(&self, enabled: bool) -> zbus::Result<()>;
    fn set_fan_curve(&self, levels: Vec<u8>) -> zbus::Result<()>;
}

/// Classification exposed by the typed application client. It separates a
/// missing daemon from a transport failure, malformed compatibility payload or
/// a genuine API-version mismatch so callers never have to infer it from an
/// `Option` or a JSON parser error.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ClientError {
    #[error("legionixd is not available")]
    Unavailable,
    #[error("Legionix D-Bus transport failed during {operation}: {detail}")]
    Transport {
        operation: &'static str,
        detail: String,
    },
    #[error("Legionix GPU API payload is invalid: {detail}")]
    Protocol { detail: String },
    #[error("Legionix GPU API version {received} is unsupported (expected {expected})")]
    IncompatibleVersion { received: u16, expected: u16 },
    #[error("Legionix platform-profile API payload is invalid: {detail}")]
    PlatformProfileProtocol { detail: String },
    #[error(
        "Legionix platform-profile API version {received} is unsupported (expected {expected})"
    )]
    PlatformProfileIncompatibleVersion { received: u16, expected: u16 },
}

/// Typed application client. The legacy D-Bus `String` wire is an internal
/// compatibility detail until every shipped client has crossed this boundary.
pub struct Client {
    proxy: ManagerProxyBlocking<'static>,
}

impl Client {
    /// Query the authoritative GPU state without exposing D-Bus or JSON to a
    /// presenter, tray or CLI caller.
    pub fn gpu_state(&self, query: GpuStateQuery) -> Result<GpuStateResponse, ClientError> {
        let payload = self
            .proxy
            .gpu_state_v1(query.scan_consumers)
            .map_err(|error| ClientError::Transport {
                operation: "GpuStateV1",
                detail: error.to_string(),
            })?;
        decode_gpu_state_response(&payload)
    }

    /// Query the active platform profile and its firmware-advertised choices
    /// through one coherent application endpoint.
    pub fn platform_profile_state(&self) -> Result<PlatformProfileStateResponse, ClientError> {
        let payload =
            self.proxy
                .platform_profile_state_v1()
                .map_err(|error| ClientError::Transport {
                    operation: "PlatformProfileStateV1",
                    detail: error.to_string(),
                })?;
        decode_platform_profile_state_response(&payload)
    }
}

/// Connect through the typed application boundary. Unlike the legacy
/// [`connect`] helper, this tells callers whether the daemon is absent or a
/// bus/protocol operation actually failed.
pub fn connect_typed() -> Result<Client, ClientError> {
    Ok(Client {
        proxy: connect_proxy()?,
    })
}

fn connect_proxy() -> Result<ManagerProxyBlocking<'static>, ClientError> {
    let conn = Connection::system().map_err(|error| ClientError::Transport {
        operation: "connect to system bus",
        detail: error.to_string(),
    })?;
    // Do not probe `Status`: it builds a complete hardware snapshot and would
    // make every caller sample twice. `NameHasOwner` is a lightweight bus
    // daemon lookup.
    let dbus = DBusProxy::new(&conn).map_err(|error| ClientError::Transport {
        operation: "create D-Bus proxy",
        detail: error.to_string(),
    })?;
    let service = "dev.legionix"
        .try_into()
        .expect("the static Legionix service name is valid");
    let owned = dbus
        .name_has_owner(service)
        .map_err(|error| ClientError::Transport {
            operation: "check Legionix daemon owner",
            detail: error.to_string(),
        })?;
    if !owned {
        return Err(ClientError::Unavailable);
    }
    ManagerProxyBlocking::new(&conn).map_err(|error| ClientError::Transport {
        operation: "create Legionix manager proxy",
        detail: error.to_string(),
    })
}

fn decode_gpu_state_response(payload: &str) -> Result<GpuStateResponse, ClientError> {
    decode_gpu_api_version(payload)?;
    serde_json::from_str::<GpuStateResponse>(payload).map_err(|error| ClientError::Protocol {
        detail: error.to_string(),
    })
}

fn decode_platform_profile_state_response(
    payload: &str,
) -> Result<PlatformProfileStateResponse, ClientError> {
    decode_platform_profile_api_version(payload)?;
    let response =
        serde_json::from_str::<PlatformProfileStateResponse>(payload).map_err(|error| {
            ClientError::PlatformProfileProtocol {
                detail: error.to_string(),
            }
        })?;
    validate_platform_profile_snapshot(&response)?;
    Ok(response)
}

fn parse_api_version(payload: &str) -> Result<u16, serde_json::Error> {
    // Check the endpoint schema version before deserializing its full model.
    // A future peer can legitimately add values the current client does not
    // know; that is an incompatibility, not evidence of corrupt JSON.
    #[derive(serde::Deserialize)]
    struct VersionEnvelope {
        api_version: u16,
    }

    serde_json::from_str::<VersionEnvelope>(payload).map(|envelope| envelope.api_version)
}

fn decode_gpu_api_version(payload: &str) -> Result<(), ClientError> {
    let received = parse_api_version(payload).map_err(|error| ClientError::Protocol {
        detail: error.to_string(),
    })?;
    if received != GPU_STATE_V1_VERSION {
        return Err(ClientError::IncompatibleVersion {
            received,
            expected: GPU_STATE_V1_VERSION,
        });
    }
    Ok(())
}

fn decode_platform_profile_api_version(payload: &str) -> Result<(), ClientError> {
    let received =
        parse_api_version(payload).map_err(|error| ClientError::PlatformProfileProtocol {
            detail: error.to_string(),
        })?;
    if received != PLATFORM_PROFILE_STATE_V1_VERSION {
        return Err(ClientError::PlatformProfileIncompatibleVersion {
            received,
            expected: PLATFORM_PROFILE_STATE_V1_VERSION,
        });
    }
    Ok(())
}

fn validate_platform_profile_snapshot(
    response: &PlatformProfileStateResponse,
) -> Result<(), ClientError> {
    let snapshot = &response.snapshot;
    let invalid = if snapshot.active.is_empty() {
        Some("active profile is empty")
    } else if snapshot.choices.is_empty() {
        Some("advertised profile choices are empty")
    } else if snapshot.choices.iter().any(String::is_empty) {
        Some("an advertised profile choice is empty")
    } else if snapshot.choices.iter().collect::<BTreeSet<_>>().len() != snapshot.choices.len() {
        Some("advertised profile choices contain duplicates")
    } else if !snapshot
        .choices
        .iter()
        .any(|choice| choice == &snapshot.active)
    {
        Some("active profile is not advertised")
    } else {
        None
    };
    match invalid {
        Some(detail) => Err(ClientError::PlatformProfileProtocol {
            detail: detail.into(),
        }),
        None => Ok(()),
    }
}

/// Connect if the daemon owns its well-known name.  This intentionally keeps
/// the legacy `None` contract while callers migrate. New code must use
/// [`connect_typed`] instead.
pub fn connect() -> Option<ManagerProxyBlocking<'static>> {
    connect_proxy().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_current_gpu_state_response() {
        let payload = serde_json::json!({
            "api_version": GPU_STATE_V1_VERSION,
            "snapshot": {
                "supported_modes": ["hybrid"],
                "consumers_scanned": false,
            },
        })
        .to_string();

        let response = decode_gpu_state_response(&payload).expect("valid typed response");
        assert_eq!(response.api_version, GPU_STATE_V1_VERSION);
        assert_eq!(response.snapshot.supported_modes.len(), 1);
        assert!(!response.snapshot.consumers_scanned);
    }

    #[test]
    fn rejects_malformed_gpu_state_payload() {
        assert!(matches!(
            decode_gpu_state_response("not-json"),
            Err(ClientError::Protocol { .. })
        ));
    }

    #[test]
    fn rejects_a_gpu_state_payload_without_a_version() {
        assert!(matches!(
            decode_gpu_state_response(r#"{"snapshot":{}}"#),
            Err(ClientError::Protocol { .. })
        ));
    }

    #[test]
    fn rejects_a_future_gpu_api_version() {
        let payload = serde_json::json!({
            "api_version": GPU_STATE_V1_VERSION + 1,
            "snapshot": { "supported_modes": ["a_future_mode"] },
        })
        .to_string();

        assert_eq!(
            decode_gpu_state_response(&payload),
            Err(ClientError::IncompatibleVersion {
                received: GPU_STATE_V1_VERSION + 1,
                expected: GPU_STATE_V1_VERSION,
            })
        );
    }

    #[test]
    fn rejects_a_current_gpu_state_payload_without_a_snapshot() {
        assert!(matches!(
            decode_gpu_state_response(&format!(r#"{{"api_version":{GPU_STATE_V1_VERSION}}}"#)),
            Err(ClientError::Protocol { .. })
        ));
    }

    #[test]
    fn preserves_the_explicit_cheap_scan_unload_block() {
        let payload = serde_json::json!({
            "api_version": GPU_STATE_V1_VERSION,
            "snapshot": {
                "consumers_scanned": false,
                "driver_removal_observed": true,
                "driver_removal_block": { "reason": "holders_unverified" },
            },
        })
        .to_string();

        let response = decode_gpu_state_response(&payload).expect("valid blocked response");
        assert!(response.snapshot.driver_removal_observed);
        assert!(matches!(
            response.snapshot.driver_removal_block,
            Some(legionix_api::gpu::DriverRemovalBlock::HoldersUnverified)
        ));
    }

    #[test]
    fn decodes_a_current_platform_profile_state_response() {
        let payload = serde_json::json!({
            "api_version": PLATFORM_PROFILE_STATE_V1_VERSION,
            "snapshot": {
                "active": "balanced",
                "choices": ["low-power", "balanced", "performance"],
            },
        })
        .to_string();

        let response =
            decode_platform_profile_state_response(&payload).expect("valid typed response");
        assert_eq!(response.snapshot.active, "balanced");
        assert_eq!(response.snapshot.choices.len(), 3);
    }

    #[test]
    fn rejects_a_platform_profile_payload_without_required_state() {
        let missing_snapshot = format!(r#"{{"api_version":{PLATFORM_PROFILE_STATE_V1_VERSION}}}"#);
        let missing_choices = format!(
            r#"{{"api_version":{PLATFORM_PROFILE_STATE_V1_VERSION},"snapshot":{{"active":"balanced"}}}}"#
        );

        assert!(matches!(
            decode_platform_profile_state_response(&missing_snapshot),
            Err(ClientError::PlatformProfileProtocol { .. })
        ));
        assert!(matches!(
            decode_platform_profile_state_response(&missing_choices),
            Err(ClientError::PlatformProfileProtocol { .. })
        ));
    }

    #[test]
    fn rejects_a_future_platform_profile_api_before_full_decode() {
        let payload = serde_json::json!({
            "api_version": PLATFORM_PROFILE_STATE_V1_VERSION + 1,
            "snapshot": {
                "active": { "future_profile_shape": true },
                "choices": "future_capability_encoding",
            },
        })
        .to_string();

        assert_eq!(
            decode_platform_profile_state_response(&payload),
            Err(ClientError::PlatformProfileIncompatibleVersion {
                received: PLATFORM_PROFILE_STATE_V1_VERSION + 1,
                expected: PLATFORM_PROFILE_STATE_V1_VERSION,
            })
        );
    }

    #[test]
    fn rejects_an_incoherent_platform_profile_snapshot() {
        for choices in [
            serde_json::json!([]),
            serde_json::json!(["low-power", "performance"]),
            serde_json::json!(["balanced", "balanced"]),
        ] {
            let payload = serde_json::json!({
                "api_version": PLATFORM_PROFILE_STATE_V1_VERSION,
                "snapshot": {
                    "active": "balanced",
                    "choices": choices,
                },
            })
            .to_string();

            assert!(matches!(
                decode_platform_profile_state_response(&payload),
                Err(ClientError::PlatformProfileProtocol { .. })
            ));
        }
    }
}
