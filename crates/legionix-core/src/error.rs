//! Re-exports the shared sysfs error type so downstream code can keep the
//! historical `legionix_core::Error` path.

pub use legionix_sysfs::{Error, Result, read_i64, read_trimmed, write_str};
