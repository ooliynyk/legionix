//! Battery conservation mode (charge cap for AC-mostly usage), exposed by the
//! `ideapad_laptop` platform driver.

use std::path::PathBuf;

use crate::error::{read_i64, write_str, Error, Result};

fn node() -> Result<PathBuf> {
    let path = PathBuf::from("/sys/bus/platform/devices/VPC2004:00/conservation_mode");
    if path.exists() {
        Ok(path)
    } else {
        Err(Error::NotFound("conservation_mode (ideapad_laptop)"))
    }
}

pub fn conservation() -> Result<bool> {
    Ok(read_i64(&node()?)? == 1)
}

/// Requires root.
pub fn set_conservation(enabled: bool) -> Result<()> {
    write_str(&node()?, if enabled { "1" } else { "0" })
}
