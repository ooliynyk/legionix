use std::collections::BTreeMap;

use super::{
    ApplyProfileStateRequest, AttributeState, FanCurveStatus, ProfileStateError, ProfileStatePort,
    ProfileStateService, TunableOutcome, TunableStatus,
};

const OLD_CURVE: [u8; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
const NEW_CURVE: [u8; 10] = [2, 3, 4, 5, 6, 7, 8, 9, 10, 10];

struct MemoryPort {
    profile: String,
    ac_online: Option<bool>,
    attrs: BTreeMap<String, i64>,
    curve: [u8; 10],
    events: Vec<String>,
    fail_profile_once: bool,
    fail_tunable_once: bool,
    corrupt_curve_write_once: bool,
}

impl MemoryPort {
    fn balanced() -> Self {
        Self {
            profile: "balanced".into(),
            ac_online: Some(true),
            attrs: BTreeMap::from([("ppt_pl1_spl".into(), 45)]),
            curve: OLD_CURVE,
            events: Vec::new(),
            fail_profile_once: false,
            fail_tunable_once: false,
            corrupt_curve_write_once: false,
        }
    }
}

impl ProfileStatePort for MemoryPort {
    fn current_profile(&mut self) -> Result<String, String> {
        self.events.push("read_profile".into());
        Ok(self.profile.clone())
    }

    fn set_profile(&mut self, profile: &str) -> Result<(), String> {
        self.events.push(format!("set_profile:{profile}"));
        if self.fail_profile_once {
            self.fail_profile_once = false;
            return Err("profile refused".into());
        }
        self.profile = profile.into();
        Ok(())
    }

    fn ac_online(&mut self) -> Result<Option<bool>, String> {
        self.events.push("read_ac".into());
        Ok(self.ac_online)
    }

    fn list_attributes(&mut self) -> Result<Vec<AttributeState>, String> {
        self.events.push("read_attrs".into());
        Ok(self
            .attrs
            .iter()
            .map(|(name, current)| AttributeState {
                name: name.clone(),
                current: *current,
                min: 10,
                max: 100,
                increment: Some(5),
            })
            .collect())
    }

    fn apply_tunables(&mut self, tunables: BTreeMap<String, i64>) -> Vec<TunableOutcome> {
        self.events.push(format!(
            "apply_tunables:{}",
            tunables
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect::<Vec<_>>()
                .join(",")
        ));
        tunables
            .into_iter()
            .map(|(attr, value)| {
                let status = if self.fail_tunable_once {
                    self.fail_tunable_once = false;
                    TunableStatus::Failed
                } else {
                    self.attrs.insert(attr.clone(), value);
                    TunableStatus::Applied
                };
                TunableOutcome {
                    attr,
                    value,
                    status,
                    detail: String::new(),
                }
            })
            .collect()
    }

    fn get_fan_curve(&mut self) -> Result<[u8; 10], String> {
        self.events.push("read_curve".into());
        Ok(self.curve)
    }

    fn set_fan_curve(&mut self, curve: &[u8; 10]) -> Result<(), String> {
        self.events.push(format!("set_curve:{}", curve[0]));
        if self.corrupt_curve_write_once {
            self.corrupt_curve_write_once = false;
            self.curve = [1; 10];
        } else {
            self.curve = *curve;
        }
        Ok(())
    }
}

#[test]
fn applies_and_verifies_one_coherent_custom_state() {
    let port = MemoryPort::balanced();
    let mut service = ProfileStateService::new(port);
    let result = service
        .apply(ApplyProfileStateRequest::trusted(
            "custom",
            BTreeMap::from([("ppt_pl1_spl".into(), 60)]),
            Some(NEW_CURVE),
        ))
        .expect("request applies");

    assert!(result.applied);
    assert!(result.profile_changed);
    assert_eq!(result.observed_profile.as_deref(), Some("custom"));
    assert_eq!(result.fan_curve, FanCurveStatus::Applied);
    assert!(result.rollback.is_empty());
}

#[test]
fn snapshots_custom_curve_after_transition_before_any_payload_write() {
    let port = MemoryPort::balanced();
    let mut service = ProfileStateService::new(port);
    let _ = service
        .apply(ApplyProfileStateRequest::trusted(
            "custom",
            BTreeMap::from([("ppt_pl1_spl".into(), 60)]),
            Some(NEW_CURVE),
        ))
        .unwrap();

    let events = &service.port.events;
    let profile = events
        .iter()
        .position(|event| event == "set_profile:custom")
        .unwrap();
    let curve_snapshot = events
        .iter()
        .position(|event| event == "read_curve")
        .unwrap();
    let tunables = events
        .iter()
        .position(|event| event.starts_with("apply_tunables:"))
        .unwrap();
    assert!(profile < curve_snapshot && curve_snapshot < tunables);
}

#[test]
fn incomplete_tunables_skip_curve_and_restore_tunables_then_profile() {
    let mut port = MemoryPort::balanced();
    port.fail_tunable_once = true;
    let mut service = ProfileStateService::new(port);
    let result = service
        .apply(ApplyProfileStateRequest::trusted(
            "custom",
            BTreeMap::from([("ppt_pl1_spl".into(), 60)]),
            Some(NEW_CURVE),
        ))
        .unwrap();

    assert!(!result.applied);
    assert_eq!(result.fan_curve, FanCurveStatus::NotAttempted);
    assert_eq!(result.rollback, ["tunables", "profile:balanced"]);
    assert!(
        !service
            .port
            .events
            .iter()
            .any(|event| event == "set_curve:2")
    );
    let restore_tunables = service
        .port
        .events
        .iter()
        .rposition(|event| event == "apply_tunables:ppt_pl1_spl=45")
        .unwrap();
    let restore_profile = service
        .port
        .events
        .iter()
        .position(|event| event == "set_profile:balanced")
        .unwrap();
    assert!(restore_tunables < restore_profile);
}

#[test]
fn failed_curve_readback_restores_curve_before_profile() {
    let mut port = MemoryPort::balanced();
    port.corrupt_curve_write_once = true;
    let mut service = ProfileStateService::new(port);
    let result = service
        .apply(ApplyProfileStateRequest::trusted(
            "custom",
            BTreeMap::from([("ppt_pl1_spl".into(), 60)]),
            Some(NEW_CURVE),
        ))
        .unwrap();

    assert!(!result.applied);
    assert_eq!(
        result.rollback,
        ["tunables", "fan_curve", "profile:balanced"]
    );
    let restore_curve = service
        .port
        .events
        .iter()
        .position(|event| event == "set_curve:1")
        .unwrap();
    let restore_profile = service
        .port
        .events
        .iter()
        .position(|event| event == "set_profile:balanced")
        .unwrap();
    assert!(restore_curve < restore_profile);
}

#[test]
fn profile_refusal_is_a_structured_result_without_payload_writes() {
    let mut port = MemoryPort::balanced();
    port.fail_profile_once = true;
    let mut service = ProfileStateService::new(port);
    let result = service
        .apply(ApplyProfileStateRequest::trusted(
            "custom",
            BTreeMap::new(),
            None,
        ))
        .unwrap();

    assert!(!result.applied);
    assert_eq!(result.error.as_deref(), Some("profile refused"));
    assert_eq!(result.fan_curve, FanCurveStatus::NotRequested);
    assert!(
        !service
            .port
            .events
            .iter()
            .any(|event| event.starts_with("apply_tunables:"))
    );
}

#[test]
fn custom_requires_confirmed_ac_before_any_state_read_or_write() {
    let mut port = MemoryPort::balanced();
    port.ac_online = None;
    let mut service = ProfileStateService::new(port);
    let error = service
        .apply(ApplyProfileStateRequest::trusted(
            "custom",
            BTreeMap::new(),
            None,
        ))
        .unwrap_err();

    assert!(error.to_string().contains("LEGIONIX_AC_STATE_UNKNOWN"));
    assert_eq!(service.port.events, ["read_ac"]);
}

#[test]
fn request_validation_keeps_payloads_bound_to_exact_custom_profile() {
    let tunables = BTreeMap::from([("ppt_pl1_spl".into(), 45)]);
    assert!(matches!(
        ApplyProfileStateRequest::validate("performance".into(), tunables, Vec::new()),
        Err(ProfileStateError::InvalidArgument(_))
    ));
    assert!(matches!(
        ApplyProfileStateRequest::validate("max-power".into(), BTreeMap::new(), NEW_CURVE.to_vec()),
        Err(ProfileStateError::InvalidArgument(_))
    ));
    assert!(
        ApplyProfileStateRequest::validate("custom".into(), BTreeMap::new(), NEW_CURVE.to_vec())
            .is_ok()
    );
}

#[test]
fn rejects_out_of_range_and_unaligned_tunables_before_profile_write() {
    for value in [46, 105] {
        let port = MemoryPort::balanced();
        let mut service = ProfileStateService::new(port);
        let error = service
            .apply(ApplyProfileStateRequest::trusted(
                "custom",
                BTreeMap::from([("ppt_pl1_spl".into(), value)]),
                None,
            ))
            .unwrap_err();
        assert!(matches!(error, ProfileStateError::InvalidArgument(_)));
        assert!(
            !service
                .port
                .events
                .iter()
                .any(|event| event.starts_with("set_profile:"))
        );
    }
}
