//! Hardware abstraction layer for Lenovo Legion laptops on Linux.

pub mod attributes;
pub mod compositor;
pub mod cpufreq;
pub mod error;
pub mod gpu;
pub mod gpu_guard;
pub mod ideapad;
pub mod wmi_bridge;

pub use error::{Error, Result, read_i64, read_trimmed, write_str};
