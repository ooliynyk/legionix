//! Capability-gated editing of firmware's standard performance profiles.
//!
//! The kernel bridge is the write authority: it publishes only exact,
//! allowlisted Capability Data 01 records with VALID+GET+SET and owns
//! per-write read-back/rollback. This layer adds portable names and an atomic
//! multi-record transaction for D-Bus callers.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, profile::ProfileInterface, wmi_bridge};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileTunable {
    pub raw_id: u32,
    pub profile: String,
    pub name: String,
    pub current: u32,
    pub default: u32,
    pub step: u32,
    pub min: u32,
    pub max: u32,
}

fn profile_name(raw_mode: u8) -> Option<&'static str> {
    match raw_mode {
        0x01 => Some("low-power"),
        0x02 => Some("balanced"),
        0x03 => Some("performance"),
        0xe0 => Some("max-power"),
        _ => None,
    }
}

fn tunable_name(raw_id: u32) -> Option<&'static str> {
    match raw_id & 0xffff_00ff {
        0x0101_0000 => Some("ppt_pl2_sppt"),
        0x0102_0000 => Some("ppt_pl1_spl"),
        0x0103_0000 => Some("ppt_pl3_fppt"),
        0x0104_0000 => Some("cpu_temp"),
        0x0106_0000 => Some("ppt_cpu_cl"),
        0x0201_0000 => Some("gpu_nv_ppab"),
        0x0202_0000 => Some("gpu_nv_ctgp"),
        0x0203_0000 => Some("gpu_temp"),
        0x0204_0000 => Some("gpu_nv_ac_offset"),
        _ => None,
    }
}

fn map_records(records: Vec<wmi_bridge::ProfileTunable>) -> Result<Vec<ProfileTunable>> {
    let mut seen = BTreeSet::new();
    records
        .into_iter()
        .map(|record| {
            let profile = profile_name(((record.id >> 8) & 0xff) as u8).ok_or_else(|| {
                Error::NotSupported(format!(
                    "bridge returned non-standard profile tunable 0x{:08x}",
                    record.id
                ))
            })?;
            let name = tunable_name(record.id).ok_or_else(|| {
                Error::NotSupported(format!(
                    "bridge returned unknown profile tunable 0x{:08x}",
                    record.id
                ))
            })?;
            if !seen.insert(record.id) {
                return Err(Error::NotSupported(format!(
                    "bridge returned duplicate profile tunable 0x{:08x}",
                    record.id
                )));
            }
            Ok(ProfileTunable {
                raw_id: record.id,
                profile: profile.into(),
                name: name.into(),
                current: record.current,
                default: record.default,
                step: record.step,
                min: record.min,
                max: record.max,
            })
        })
        .collect()
}

fn filter_advertised(
    records: Vec<ProfileTunable>,
    provider: &str,
    choices: &[String],
) -> Result<Vec<ProfileTunable>> {
    if provider != "lenovo-wmi-gamezone" {
        return Err(Error::NotSupported(format!(
            "standard profile tuning requires lenovo-wmi-gamezone, found {}",
            provider
        )));
    }
    Ok(records
        .into_iter()
        .filter(|record| choices.contains(&record.profile))
        .collect())
}

pub fn list() -> Result<Vec<ProfileTunable>> {
    let interface = ProfileInterface::discover()?;
    filter_advertised(
        map_records(wmi_bridge::get_profile_tunables()?)?,
        interface.provider(),
        &interface.choices,
    )
}

fn rollback(before: &[ProfileTunable], applied: &[u32]) -> std::result::Result<(), Vec<String>> {
    let failures = applied
        .iter()
        .rev()
        .filter_map(|id| {
            let old = before
                .iter()
                .find(|record| record.raw_id == *id)
                .expect("applied IDs came from the validated snapshot");
            wmi_bridge::set_profile_tunable(*id, old.current)
                .err()
                .map(|error| format!("0x{id:08x}: {error}"))
        })
        .collect::<Vec<_>>();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}

pub fn apply(requested: BTreeMap<u32, u32>) -> Result<Vec<ProfileTunable>> {
    if requested.is_empty() {
        return Err(Error::NotSupported(
            "profile-tuning request is empty".into(),
        ));
    }
    let before = list()?;
    for (id, value) in &requested {
        let record = before
            .iter()
            .find(|record| record.raw_id == *id)
            .ok_or_else(|| {
                Error::NotSupported(format!("profile tunable 0x{id:08x} is unavailable"))
            })?;
        if !(record.min..=record.max).contains(value)
            || !(*value - record.min).is_multiple_of(record.step)
        {
            return Err(Error::OutOfRange {
                name: format!("{}.{}", record.profile, record.name),
                value: *value as i64,
                min: record.min as i64,
                max: record.max as i64,
            });
        }
    }

    let mut applied = Vec::new();
    for (id, value) in &requested {
        if let Err(error) = wmi_bridge::set_profile_tunable(*id, *value) {
            let rollback = rollback(&before, &applied);
            return Err(Error::NotApplied(format!(
                "profile-tuning batch failed at 0x{id:08x}: {error}; rollback={rollback:?}"
            )));
        }
        applied.push(*id);
    }

    let after = match list() {
        Ok(after) => after,
        Err(error) => {
            let rollback = rollback(&before, &applied);
            return Err(Error::NotApplied(format!(
                "profile-tuning final inventory failed: {error}; rollback={rollback:?}"
            )));
        }
    };
    for (id, expected) in &requested {
        let observed = after
            .iter()
            .find(|record| record.raw_id == *id)
            .map(|record| record.current);
        if observed != Some(*expected) {
            let rollback = rollback(&before, &applied);
            return Err(Error::NotApplied(format!(
                "profile tunable 0x{id:08x} final read-back={observed:?}, expected={expected}; rollback={rollback:?}"
            )));
        }
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_only_standard_known_records_and_rejects_duplicates() {
        let raw = wmi_bridge::ProfileTunable {
            id: 0x0101_0300,
            support: 7,
            current: 54,
            default: 60,
            step: 1,
            min: 20,
            max: 100,
        };
        let mapped = map_records(vec![raw.clone()]).unwrap();
        assert_eq!(mapped[0].profile, "performance");
        assert_eq!(mapped[0].name, "ppt_pl2_sppt");
        assert!(map_records(vec![raw.clone(), raw]).is_err());
    }

    #[test]
    fn custom_and_unknown_records_are_rejected_defensively() {
        let record = |id| wmi_bridge::ProfileTunable {
            id,
            support: 7,
            current: 50,
            default: 50,
            step: 1,
            min: 20,
            max: 100,
        };
        assert!(map_records(vec![record(0x0101_ff00)]).is_err());
        assert!(map_records(vec![record(0x0199_0300)]).is_err());
    }

    #[test]
    fn requires_gamezone_and_matching_advertised_choice() {
        let records = vec![ProfileTunable {
            raw_id: 0x0101_0300,
            profile: "performance".into(),
            name: "ppt_pl2_sppt".into(),
            current: 54,
            default: 60,
            step: 1,
            min: 20,
            max: 100,
        }];
        assert!(
            filter_advertised(
                records.clone(),
                "legacy-acpi-platform-profile",
                &["performance".into()]
            )
            .is_err()
        );
        assert!(
            filter_advertised(records.clone(), "lenovo-wmi-gamezone", &["balanced".into()])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            filter_advertised(records, "lenovo-wmi-gamezone", &["performance".into()])
                .unwrap()
                .len(),
            1
        );
    }
}
