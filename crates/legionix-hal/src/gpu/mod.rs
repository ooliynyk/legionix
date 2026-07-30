//! GPU hardware primitives.
//!
//! Every module here answers one mechanical question about one kernel or
//! firmware surface, and none of them decides anything: no safety gate, no
//! user-facing text, no policy. The domain layer in `legionix-core::gpu`
//! composes these into rules and statements.

pub mod consumers;
pub mod drm;
pub mod firmware;
pub mod hygiene;
pub mod modules;
pub mod pci;
pub mod telemetry;

pub use telemetry::{GpuKind, GpuTelemetry, discover, discover_with_nvidia_metrics};
