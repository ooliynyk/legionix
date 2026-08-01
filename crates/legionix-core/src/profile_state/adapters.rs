use std::collections::BTreeMap;

use crate::{attributes, preset, profile::ProfileInterface, sensors, wmi_bridge};

use super::{AttributeState, ProfileStatePort, TunableOutcome, TunableStatus};

pub struct SystemProfileStatePort {
    profile: ProfileInterface,
}

impl SystemProfileStatePort {
    pub fn discover() -> Result<Self, String> {
        Ok(Self {
            profile: ProfileInterface::discover().map_err(|error| error.to_string())?,
        })
    }
}

impl ProfileStatePort for SystemProfileStatePort {
    fn current_profile(&mut self) -> Result<String, String> {
        self.profile.current().map_err(|error| error.to_string())
    }

    fn set_profile(&mut self, profile: &str) -> Result<(), String> {
        self.profile.set(profile).map_err(|error| error.to_string())
    }

    fn ac_online(&mut self) -> Result<Option<bool>, String> {
        sensors::snapshot()
            .map(|snapshot| snapshot.ac_online)
            .map_err(|error| error.to_string())
    }

    fn list_attributes(&mut self) -> Result<Vec<AttributeState>, String> {
        attributes::list()
            .map(|attributes| {
                attributes
                    .into_iter()
                    .map(|attribute| AttributeState {
                        name: attribute.name,
                        current: attribute.current,
                        min: attribute.min,
                        max: attribute.max,
                        increment: attribute.increment,
                    })
                    .collect()
            })
            .map_err(|error| error.to_string())
    }

    fn apply_tunables(&mut self, tunables: BTreeMap<String, i64>) -> Vec<TunableOutcome> {
        let request = preset::Preset {
            name: String::new(),
            attrs: tunables,
            fan_table: None,
            fan_full_speed: None,
            tray_color: None,
        };
        preset::apply(&request)
            .into_iter()
            .map(|outcome| {
                let (status, detail) = match outcome.status {
                    preset::ApplyStatus::Applied => (TunableStatus::Applied, String::new()),
                    preset::ApplyStatus::Clamped(value) => {
                        (TunableStatus::Clamped, value.to_string())
                    }
                    preset::ApplyStatus::Skipped(reason) => (TunableStatus::Skipped, reason),
                    preset::ApplyStatus::Failed(error) => (TunableStatus::Failed, error),
                };
                TunableOutcome {
                    attr: outcome.attr,
                    value: outcome.value,
                    status,
                    detail,
                }
            })
            .collect()
    }

    fn get_fan_curve(&mut self) -> Result<[u8; 10], String> {
        wmi_bridge::get_fan_curve().map_err(|error| error.to_string())
    }

    fn set_fan_curve(&mut self, curve: &[u8; 10]) -> Result<(), String> {
        wmi_bridge::set_fan_curve(curve).map_err(|error| error.to_string())
    }
}
