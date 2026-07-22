//! Re-export the shared HAL error type so downstream keeps the historical
//! `legionix_core::Error` path.

pub use legionix_hal::{Error, Result, read_i64, read_trimmed, write_str};
