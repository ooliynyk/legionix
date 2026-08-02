//! Read-only platform-profile transport models.
//!
//! Profile names remain firmware-advertised identifiers. This module owns
//! only their stable transport shape; discovery and policy stay in the
//! domain/server adapters.

use serde::{Deserialize, Serialize};

/// Wire-schema version of the `PlatformProfileStateV1` endpoint.
///
/// Endpoint-specific versioning prevents an unrelated API evolution from
/// silently changing the contract promised by this method.
pub const PLATFORM_PROFILE_STATE_V1_VERSION: u16 = 1;

/// One coherent observation of the active profile and advertised choices.
///
/// Both fields are required on the wire. An older or malformed peer cannot
/// deserialize to an apparently usable empty capability set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformProfileSnapshot {
    pub active: String,
    pub choices: Vec<String>,
}

/// Versioned envelope around a platform-profile observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformProfileStateResponse {
    pub api_version: u16,
    pub snapshot: PlatformProfileSnapshot,
}

impl PlatformProfileStateResponse {
    pub fn new(snapshot: PlatformProfileSnapshot) -> Self {
        Self {
            api_version: PLATFORM_PROFILE_STATE_V1_VERSION,
            snapshot,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_the_versioned_snapshot() {
        let response = PlatformProfileStateResponse::new(PlatformProfileSnapshot {
            active: "balanced".into(),
            choices: vec!["low-power".into(), "balanced".into(), "performance".into()],
        });

        let encoded = serde_json::to_string(&response).expect("serialize profile state");
        let decoded: PlatformProfileStateResponse =
            serde_json::from_str(&encoded).expect("deserialize profile state");
        assert_eq!(decoded, response);
        assert_eq!(decoded.api_version, PLATFORM_PROFILE_STATE_V1_VERSION);
    }

    #[test]
    fn required_snapshot_fields_cannot_silently_default() {
        let missing_active = format!(
            r#"{{"api_version":{PLATFORM_PROFILE_STATE_V1_VERSION},"snapshot":{{"choices":["balanced"]}}}}"#
        );
        let missing_choices = format!(
            r#"{{"api_version":{PLATFORM_PROFILE_STATE_V1_VERSION},"snapshot":{{"active":"balanced"}}}}"#
        );

        assert!(serde_json::from_str::<PlatformProfileStateResponse>(&missing_active).is_err());
        assert!(serde_json::from_str::<PlatformProfileStateResponse>(&missing_choices).is_err());
    }
}
