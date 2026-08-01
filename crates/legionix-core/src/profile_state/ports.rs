use std::collections::BTreeMap;

use super::TunableOutcome;

pub type PortResult<T> = Result<T, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeState {
    pub name: String,
    pub current: i64,
    pub min: i64,
    pub max: i64,
    pub increment: Option<i64>,
}

pub trait ProfileStatePort {
    fn current_profile(&mut self) -> PortResult<String>;
    fn set_profile(&mut self, profile: &str) -> PortResult<()>;
    fn ac_online(&mut self) -> PortResult<Option<bool>>;
    fn list_attributes(&mut self) -> PortResult<Vec<AttributeState>>;
    fn apply_tunables(&mut self, tunables: BTreeMap<String, i64>) -> Vec<TunableOutcome>;
    fn get_fan_curve(&mut self) -> PortResult<[u8; 10]>;
    fn set_fan_curve(&mut self, curve: &[u8; 10]) -> PortResult<()>;
}
