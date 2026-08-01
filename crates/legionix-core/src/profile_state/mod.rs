//! Atomic platform-profile application policy.
//!
//! The application service in this module owns validation, authoritative
//! read-back and rollback. Transports provide a serialized mutation boundary;
//! mechanical hardware access is supplied through [`ProfileStatePort`].

mod adapters;
mod model;
mod ports;
mod service;

pub use adapters::SystemProfileStatePort;
pub use model::{
    ApplyProfileStateRequest, ApplyProfileStateResult, FanCurveStatus, ProfileStateError,
    TunableOutcome, TunableStatus,
};
pub use ports::{AttributeState, ProfileStatePort};
pub use service::ProfileStateService;

#[cfg(test)]
mod tests;
