//! GPU domain: firmware working modes, device and display facts, and the
//! statements the product makes about them.
//!
//! Nothing in this module touches sysfs, spawns a process or knows a kernel
//! module name. All hardware access arrives through [`ports`], implemented by
//! adapters in `legionix-hal`. That is what makes the rules testable and what
//! keeps hardware reasoning out of the UI.

pub mod adapters;
pub mod advisor;
pub mod mode;
pub mod model;
pub mod ports;
pub mod service;

#[cfg(test)]
mod service_tests;

pub use adapters::{SystemGpuService, system_service};
pub use mode::GpuMode;
pub use model::{
    Advisory, ConsumerCaller, DgpuConsumerGroup, DgpuConsumerIdentity, DgpuConsumerInventory,
    DgpuConsumerProtection, DgpuHolderDetail, DgpuOpenNodeDetail, DiscreteDriverBinding,
    DiscreteRecoveryAction, DiscreteRecoveryActionResult, DiscreteRecoveryActionStatus,
    DiscreteRecoveryFailure, DiscreteRecoveryOutcome, DiscreteRecoveryResult,
    DiscreteRecoveryState, DisplayOutput, DriverBinding, DriverStatus, ExpectationVerdict,
    GpuDevice, GpuRole, GpuSnapshot, ModeRequest, OutputKind, OutputState, PowerState,
    ReconcileReport,
};
