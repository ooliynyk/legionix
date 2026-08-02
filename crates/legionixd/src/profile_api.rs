//! Adapter from the platform-profile domain observation to its wire contract.

use legionix_api::profile::{PlatformProfileSnapshot, PlatformProfileStateResponse};
use std::collections::BTreeSet;

pub(crate) fn platform_profile_state_response(
    active: String,
    choices: Vec<String>,
) -> Result<PlatformProfileStateResponse, String> {
    validate_snapshot(&active, &choices)?;
    Ok(PlatformProfileStateResponse::new(PlatformProfileSnapshot {
        active,
        choices,
    }))
}

/// Build a response only when the two bracketing firmware reads describe the
/// same capability set and active value.  Sysfs exposes those files
/// separately, so accepting a changed `choices` list here would silently
/// publish a mixed-time observation even when the active value happened not
/// to change.
pub(crate) fn coherent_platform_profile_state_response(
    active_before: String,
    choices_before: Vec<String>,
    active_after: String,
    choices_after: Vec<String>,
) -> Result<PlatformProfileStateResponse, String> {
    if active_before != active_after {
        return Err(format!(
            "platform profile changed during state read: before={active_before}; after={active_after}"
        ));
    }
    if choices_before != choices_after {
        return Err(format!(
            "platform profile choices changed during state read: before={choices_before:?}; after={choices_after:?}"
        ));
    }
    platform_profile_state_response(active_after, choices_after)
}

fn validate_snapshot(active: &str, choices: &[String]) -> Result<(), String> {
    if active.is_empty() {
        return Err("platform profile state has an empty active profile".into());
    }
    if choices.is_empty() {
        return Err("platform profile state has no advertised choices".into());
    }
    if choices.iter().any(String::is_empty) {
        return Err("platform profile state has an empty advertised choice".into());
    }
    let unique = choices.iter().collect::<BTreeSet<_>>();
    if unique.len() != choices.len() {
        return Err("platform profile state has duplicate advertised choices".into());
    }
    if !choices.iter().any(|choice| choice == active) {
        return Err(format!(
            "active platform profile {active:?} is not advertised"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use legionix_api::profile::PLATFORM_PROFILE_STATE_V1_VERSION;

    #[test]
    fn maps_a_coherent_domain_observation() {
        let response = platform_profile_state_response(
            "balanced".into(),
            vec!["low-power".into(), "balanced".into(), "performance".into()],
        )
        .expect("coherent state");

        assert_eq!(response.api_version, PLATFORM_PROFILE_STATE_V1_VERSION);
        assert_eq!(response.snapshot.active, "balanced");
        assert_eq!(response.snapshot.choices.len(), 3);
    }

    #[test]
    fn rejects_an_unadvertised_active_profile() {
        let error = platform_profile_state_response(
            "performance".into(),
            vec!["low-power".into(), "balanced".into()],
        )
        .expect_err("incoherent state must fail closed");

        assert!(error.contains("not advertised"));
    }

    #[test]
    fn rejects_empty_or_duplicate_capabilities() {
        assert!(platform_profile_state_response("balanced".into(), vec![]).is_err());
        assert!(
            platform_profile_state_response(
                "balanced".into(),
                vec!["balanced".into(), "balanced".into()],
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_a_capability_change_during_the_bracketed_read() {
        let error = coherent_platform_profile_state_response(
            "balanced".into(),
            vec!["low-power".into(), "balanced".into()],
            "balanced".into(),
            vec!["low-power".into(), "balanced".into(), "performance".into()],
        )
        .expect_err("mixed-time profile capabilities must not escape the daemon");

        assert!(error.contains("choices changed"));
    }
}
