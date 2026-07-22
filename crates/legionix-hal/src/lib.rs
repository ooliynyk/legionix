//! Hardware abstraction layer for Lenovo Legion laptops on Linux.

pub mod attributes;
pub mod ec;
pub mod error;
pub mod gpu;
pub mod ideapad;

pub use error::{Error, Result, read_i64, read_trimmed, write_str};
