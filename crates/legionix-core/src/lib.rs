//! legionix-core — sysfs access layer for Lenovo Legion laptops.
//!
//! Talks only to the in-tree `lenovo-wmi-*` kernel drivers (platform profiles,
//! firmware attributes) and standard hwmon/power_supply interfaces. It never
//! touches the EC directly and never writes the WMI fan table: on the APH8
//! generation that path hard-kills the machine (verified the hard way).

pub mod attributes;
pub mod battery;
#[cfg(feature = "client")]
pub mod client;
pub mod error;
pub mod i18n;
pub mod labels;
pub mod llt;
pub mod preset;
pub mod profile;
pub mod sensors;
pub mod system;

pub use error::{Error, Result};
