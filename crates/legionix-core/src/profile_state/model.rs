use std::collections::BTreeMap;

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyProfileStateRequest {
    pub profile: String,
    pub tunables: BTreeMap<String, i64>,
    pub fan_curve: Option<[u8; 10]>,
}

impl ApplyProfileStateRequest {
    pub fn validate(
        profile: String,
        tunables: BTreeMap<String, i64>,
        fan_curve: Vec<u8>,
    ) -> Result<Self, ProfileStateError> {
        if !tunables.is_empty() && !crate::profile::allows_attribute_writes(&profile) {
            return Err(ProfileStateError::InvalidArgument(format!(
                "tunables require custom target (requested: {profile})"
            )));
        }
        if !fan_curve.is_empty() && profile != "custom" {
            return Err(ProfileStateError::InvalidArgument(format!(
                "fan curve requires exact custom target (requested: {profile})"
            )));
        }
        let fan_curve = if fan_curve.is_empty() {
            None
        } else {
            if fan_curve.len() != crate::wmi_bridge::FAN_CURVE_POINTS {
                return Err(ProfileStateError::InvalidArgument(format!(
                    "fan_curve needs {} points, got {}",
                    crate::wmi_bridge::FAN_CURVE_POINTS,
                    fan_curve.len()
                )));
            }
            let mut curve = [0; crate::wmi_bridge::FAN_CURVE_POINTS];
            curve.copy_from_slice(&fan_curve);
            crate::wmi_bridge::validate_fan_curve(&curve)
                .map_err(|error| ProfileStateError::InvalidArgument(error.to_string()))?;
            Some(curve)
        };
        Ok(Self {
            profile,
            tunables,
            fan_curve,
        })
    }

    #[cfg(test)]
    pub(super) fn trusted(
        profile: impl Into<String>,
        tunables: BTreeMap<String, i64>,
        fan_curve: Option<[u8; 10]>,
    ) -> Self {
        Self {
            profile: profile.into(),
            tunables,
            fan_curve,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileStateError {
    InvalidArgument(String),
    Failed(String),
}

impl std::fmt::Display for ProfileStateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArgument(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ProfileStateError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TunableStatus {
    Applied,
    Clamped,
    Skipped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TunableOutcome {
    pub attr: String,
    pub value: i64,
    pub status: TunableStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FanCurveStatus {
    Applied,
    NotAttempted,
    NotRequested,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplyProfileStateResult {
    pub applied: bool,
    pub profile: String,
    pub profile_changed: bool,
    pub observed_profile: Option<String>,
    pub tunables: Vec<TunableOutcome>,
    pub fan_curve: FanCurveStatus,
    pub error: Option<String>,
    pub rollback: Vec<String>,
}
