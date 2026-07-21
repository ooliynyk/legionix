//! Optional toggles exposed by `ideapad_laptop`. All are probed at runtime;
//! missing sysfs entries return `None`.

use std::path::PathBuf;

use crate::error::{Result, read_i64, write_str};

const VPC: &str = "/sys/bus/platform/devices/VPC2004:00";

fn node(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(VPC).join(name);
    p.exists().then_some(p)
}

pub fn rapid_charge() -> Option<bool> {
    let p = node("rapid_charge")?;
    read_i64(&p).ok().map(|v| v == 1)
}

pub fn set_rapid_charge(enabled: bool) -> Result<()> {
    let p = node("rapid_charge").ok_or(crate::Error::NotFound("rapid_charge"))?;
    write_str(&p, if enabled { "1" } else { "0" })
}

pub fn fn_lock() -> Option<bool> {
    let p = node("fn_lock")?;
    read_i64(&p).ok().map(|v| v == 1)
}

pub fn set_fn_lock(enabled: bool) -> Result<()> {
    let p = node("fn_lock").ok_or(crate::Error::NotFound("fn_lock"))?;
    write_str(&p, if enabled { "1" } else { "0" })
}

pub fn camera_power() -> Option<bool> {
    let p = node("camera_power")?;
    read_i64(&p).ok().map(|v| v == 1)
}

pub fn set_camera_power(enabled: bool) -> Result<()> {
    let p = node("camera_power").ok_or(crate::Error::NotFound("camera_power"))?;
    let want = if enabled { 1 } else { 0 };
    write_str(&p, if enabled { "1" } else { "0" })?;
    // Some Legion generations (e.g. Slim 5 14APH8) expose the sysfs node as
    // writable but the firmware silently ignores the write. Read back so
    // callers surface an accurate error instead of a fake success.
    match read_i64(&p) {
        Ok(got) if got == want => Ok(()),
        Ok(_) => Err(crate::Error::NotFound(
            "camera_power (firmware ignores writes)",
        )),
        Err(_) => Ok(()),
    }
}
