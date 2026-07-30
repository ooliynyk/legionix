pub mod attributes;
pub mod cpufreq;
pub mod error;
pub mod gpu;
pub mod ideapad;
pub mod wmi_bridge;

pub use error::{Error, Result, read_i64, read_trimmed, write_str};
