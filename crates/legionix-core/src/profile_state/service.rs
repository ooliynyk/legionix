use std::collections::{BTreeMap, BTreeSet};

use crate::error_codes::{AC_STATE_UNKNOWN, CUSTOM_PROFILE_REQUIRES_AC};

use super::{
    ApplyProfileStateRequest, ApplyProfileStateResult, AttributeState, FanCurveStatus,
    ProfileStateError, ProfileStatePort, TunableOutcome, TunableStatus,
};

pub struct ProfileStateService<P> {
    pub(super) port: P,
}

impl<P: ProfileStatePort> ProfileStateService<P> {
    pub fn new(port: P) -> Self {
        Self { port }
    }

    pub fn apply(
        &mut self,
        request: ApplyProfileStateRequest,
    ) -> Result<ApplyProfileStateResult, ProfileStateError> {
        if request.profile == "custom" {
            confirmed_ac_online(&mut self.port)?;
        }
        let before_profile = self
            .port
            .current_profile()
            .map_err(ProfileStateError::Failed)?;
        let before_attrs = snapshot_requested_attributes(&mut self.port, &request.tunables)?;
        let mut rollback_curve = if request.fan_curve.is_some() && before_profile == "custom" {
            Some(
                self.port
                    .get_fan_curve()
                    .map_err(ProfileStateError::Failed)?,
            )
        } else {
            None
        };
        let profile_changed = before_profile != request.profile;
        if profile_changed && let Err(error) = self.port.set_profile(&request.profile) {
            return Ok(profile_refused(
                &mut self.port,
                &request,
                &before_profile,
                error,
            ));
        }

        if request.fan_curve.is_some() && rollback_curve.is_none() {
            match self.port.get_fan_curve() {
                Ok(observed) => rollback_curve = Some(observed),
                Err(error) => {
                    let rollback =
                        rollback_profile(&mut self.port, profile_changed, &before_profile);
                    return Ok(ApplyProfileStateResult {
                        applied: false,
                        profile: request.profile,
                        profile_changed,
                        observed_profile: self.port.current_profile().ok(),
                        tunables: Vec::new(),
                        fan_curve: FanCurveStatus::NotAttempted,
                        error: Some(format!("cannot snapshot custom fan curve: {error}")),
                        rollback,
                    });
                }
            }
        }

        let outcomes = if request.tunables.is_empty() {
            Vec::new()
        } else {
            self.port.apply_tunables(request.tunables.clone())
        };
        let tunables_written =
            request.tunables.is_empty() || tunable_outcomes_complete(&request.tunables, &outcomes);
        let mut curve_attempted = false;
        let curve_result = if tunables_written {
            match request.fan_curve.as_ref() {
                Some(curve) => {
                    curve_attempted = true;
                    self.port.set_fan_curve(curve)
                }
                None => Ok(()),
            }
        } else {
            Ok(())
        };

        let mut verification_errors = Vec::new();
        if !tunables_written {
            verification_errors.push("one or more tunable writes were incomplete".to_owned());
        } else if !request.tunables.is_empty()
            && let Err(error) = exact_tunable_readback(&mut self.port, &request.tunables)
        {
            verification_errors.push(error);
        }
        if let Some(expected) = request.fan_curve.as_ref()
            && curve_result.is_ok()
        {
            match self.port.get_fan_curve() {
                Ok(observed) if &observed == expected => {}
                Ok(observed) => verification_errors.push(format!(
                    "fan curve final read-back is {observed:?}, expected {expected:?}"
                )),
                Err(error) => {
                    verification_errors.push(format!("fan curve final read-back failed: {error}"))
                }
            }
        }
        if let Err(error) = &curve_result {
            verification_errors.push(format!("fan curve write failed: {error}"));
        }
        if !self
            .port
            .current_profile()
            .is_ok_and(|current| current == request.profile)
        {
            verification_errors.push("target profile was not observed after writes".into());
        }
        if request.profile == "custom"
            && let Err(error) = confirmed_ac_online(&mut self.port)
        {
            verification_errors.push(error.to_string());
        }
        let applied = verification_errors.is_empty();

        let mut rollback = Vec::new();
        if !applied {
            if let Some(previous) = before_attrs {
                let restored = self.port.apply_tunables(previous.clone());
                if tunable_outcomes_complete(&previous, &restored)
                    && exact_tunable_readback(&mut self.port, &previous).is_ok()
                {
                    rollback.push("tunables".into());
                } else {
                    rollback.push("tunables_incomplete".into());
                }
            }
            if curve_attempted && let Some(previous) = rollback_curve {
                match self.port.set_fan_curve(&previous) {
                    Ok(()) if self.port.get_fan_curve().ok().as_ref() == Some(&previous) => {
                        rollback.push("fan_curve".into());
                    }
                    Ok(()) => rollback.push("fan_curve_incomplete".into()),
                    Err(error) => rollback.push(format!("fan_curve_failed:{error}")),
                }
            }
            rollback.extend(rollback_profile(
                &mut self.port,
                profile_changed,
                &before_profile,
            ));
        }

        let fan_curve = match &curve_result {
            Ok(()) if curve_attempted => FanCurveStatus::Applied,
            Ok(()) if request.fan_curve.is_some() => FanCurveStatus::NotAttempted,
            Ok(()) => FanCurveStatus::NotRequested,
            Err(_) => FanCurveStatus::Failed,
        };
        Ok(ApplyProfileStateResult {
            applied,
            profile: request.profile,
            profile_changed,
            observed_profile: self.port.current_profile().ok(),
            tunables: outcomes,
            fan_curve,
            error: (!verification_errors.is_empty()).then(|| verification_errors.join("; ")),
            rollback,
        })
    }
}

fn profile_refused<P: ProfileStatePort>(
    port: &mut P,
    request: &ApplyProfileStateRequest,
    before_profile: &str,
    error: String,
) -> ApplyProfileStateResult {
    let mut rollback = Vec::new();
    if port.current_profile().ok().as_deref() != Some(before_profile) {
        match port.set_profile(before_profile) {
            Ok(()) => rollback.push(format!("profile:{before_profile}")),
            Err(rollback_error) => rollback.push(format!("profile_failed:{rollback_error}")),
        }
    }
    ApplyProfileStateResult {
        applied: false,
        profile: request.profile.clone(),
        profile_changed: true,
        observed_profile: port.current_profile().ok(),
        tunables: Vec::new(),
        fan_curve: if request.fan_curve.is_some() {
            FanCurveStatus::NotAttempted
        } else {
            FanCurveStatus::NotRequested
        },
        error: Some(error),
        rollback,
    }
}

fn confirmed_ac_online<P: ProfileStatePort>(port: &mut P) -> Result<(), ProfileStateError> {
    match port.ac_online().map_err(ProfileStateError::Failed)? {
        Some(true) => Ok(()),
        Some(false) => Err(ProfileStateError::Failed(format!(
            "{CUSTOM_PROFILE_REQUIRES_AC}: custom profile requires AC power"
        ))),
        None => Err(ProfileStateError::Failed(format!(
            "{AC_STATE_UNKNOWN}: cannot confirm AC power for custom profile"
        ))),
    }
}

fn validate_requested_attribute(
    attribute: &AttributeState,
    requested: i64,
) -> Result<(), ProfileStateError> {
    if !(attribute.min..=attribute.max).contains(&requested) {
        return Err(ProfileStateError::InvalidArgument(format!(
            "{}={requested} is outside [{}, {}]",
            attribute.name, attribute.min, attribute.max
        )));
    }
    if let Some(increment) = attribute.increment.filter(|increment| *increment > 0)
        && (requested - attribute.min) % increment != 0
    {
        return Err(ProfileStateError::InvalidArgument(format!(
            "{}={requested} is not aligned to increment {increment} from {}",
            attribute.name, attribute.min
        )));
    }
    Ok(())
}

fn snapshot_requested_attributes<P: ProfileStatePort>(
    port: &mut P,
    requested: &BTreeMap<String, i64>,
) -> Result<Option<BTreeMap<String, i64>>, ProfileStateError> {
    if requested.is_empty() {
        return Ok(None);
    }
    let live = port.list_attributes().map_err(ProfileStateError::Failed)?;
    let mut snapshot = BTreeMap::new();
    for (name, value) in requested {
        let candidate = live
            .iter()
            .find(|candidate| candidate.name == *name)
            .ok_or_else(|| {
                ProfileStateError::Failed(format!(
                    "cannot snapshot requested tunable {name:?} before profile change"
                ))
            })?;
        validate_requested_attribute(candidate, *value)?;
        snapshot.insert(name.clone(), candidate.current);
    }
    Ok(Some(snapshot))
}

fn exact_tunable_readback<P: ProfileStatePort>(
    port: &mut P,
    requested: &BTreeMap<String, i64>,
) -> Result<(), String> {
    let observed = port.list_attributes()?;
    for (name, expected) in requested {
        let actual = observed
            .iter()
            .find(|attribute| attribute.name == *name)
            .ok_or_else(|| format!("{name:?} disappeared during final read-back"))?
            .current;
        if actual != *expected {
            return Err(format!(
                "{name:?} final read-back is {actual}, expected {expected}"
            ));
        }
    }
    Ok(())
}

fn tunable_outcomes_complete(
    requested: &BTreeMap<String, i64>,
    outcomes: &[TunableOutcome],
) -> bool {
    let mut seen = BTreeSet::new();
    !requested.is_empty()
        && outcomes.len() == requested.len()
        && outcomes.iter().all(|outcome| {
            requested.contains_key(&outcome.attr)
                && seen.insert(&outcome.attr)
                && outcome.status == TunableStatus::Applied
                && requested.get(&outcome.attr).copied() == Some(outcome.value)
        })
}

fn rollback_profile<P: ProfileStatePort>(
    port: &mut P,
    profile_changed: bool,
    before_profile: &str,
) -> Vec<String> {
    if !profile_changed {
        return Vec::new();
    }
    vec![match port.set_profile(before_profile) {
        Ok(()) if port.current_profile().ok().as_deref() == Some(before_profile) => {
            format!("profile:{before_profile}")
        }
        Ok(()) => "profile_incomplete".into(),
        Err(error) => format!("profile_failed:{error}"),
    }]
}
