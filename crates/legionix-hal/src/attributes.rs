//! Firmware tunables exposed by `lenovo-wmi-other` through the standard
//! firmware-attributes class: temperature limits, power limits, GPU cTGP etc.
//! The firmware applies them while the `custom` platform profile is active.

use std::{path::PathBuf, thread, time::Duration};

use crate::error::{Error, Result, read_i64, read_trimmed, write_str};
use serde::Serialize;

const ATTR_DIR: &str = "/sys/class/firmware-attributes/lenovo-wmi-other-0/attributes";

#[derive(Debug, Clone, Serialize)]
pub struct Attribute {
    pub name: String,
    pub display_name: String,
    pub current: i64,
    pub min: i64,
    pub max: i64,
    pub default: i64,
    pub increment: Option<i64>,
}

pub fn list() -> Result<Vec<Attribute>> {
    let dir = PathBuf::from(ATTR_DIR);
    if !dir.exists() {
        log::warn!(
            "firmware attributes unavailable: {} does not exist",
            dir.display()
        );
        return Err(Error::NotFound("firmware-attributes (lenovo-wmi-other)"));
    }
    let mut attrs = Vec::new();
    for entry in std::fs::read_dir(&dir)
        .map_err(|source| Error::Read {
            path: dir.clone(),
            source,
        })?
        .flatten()
    {
        let path = entry.path();
        if !path.join("current_value").exists() {
            continue;
        }
        attrs.push(Attribute {
            name: entry.file_name().to_string_lossy().to_string(),
            display_name: read_trimmed(&path.join("display_name")).unwrap_or_default(),
            current: read_i64(&path.join("current_value"))?,
            min: read_i64(&path.join("min_value"))?,
            max: read_i64(&path.join("max_value"))?,
            default: read_i64(&path.join("default_value"))?,
            increment: read_i64(&path.join("scalar_increment"))
                .ok()
                .filter(|&i| i > 0),
        });
    }
    attrs.sort_by(|a, b| a.name.cmp(&b.name));
    log::debug!(
        "firmware attribute inventory complete: {} attributes",
        attrs.len()
    );
    Ok(attrs)
}

pub fn get(name: &str) -> Result<Attribute> {
    list()?
        .into_iter()
        .find(|a| a.name == name)
        .ok_or_else(|| Error::UnknownAttribute(name.to_string()))
}

/// Set an attribute. Requires root; only writable in the `custom` platform
/// profile (the driver returns EBUSY otherwise).
///
/// No range pre-validation on purpose: the advertised bounds are advisory
/// (the firmware itself accepts values outside them in some states), so the
/// kernel driver is the authority. The range is attached to error messages.
pub fn set(name: &str, value: i64) -> Result<()> {
    log::info!("firmware attribute write requested: {name}={value}");
    let attr = get(name)?;
    let path = PathBuf::from(ATTR_DIR).join(name).join("current_value");
    let result = write_str(&path, &value.to_string()).map_err(|e| match e {
        Error::Write { path, source } => Error::Write {
            path,
            source: std::io::Error::new(
                source.kind(),
                format!("{source}; advertised range [{}..{}]", attr.min, attr.max),
            ),
        },
        other => other,
    });
    result?;

    const READBACK_ATTEMPTS: u8 = 8;
    const READBACK_DELAY: Duration = Duration::from_millis(125);
    let mut observed = read_i64(&path);
    for attempt in 1..=READBACK_ATTEMPTS {
        if observed.as_ref().is_ok_and(|got| *got == value) {
            log::info!(
                "firmware attribute verified: {name}={value}; attempt={attempt}/{READBACK_ATTEMPTS}"
            );
            return Ok(());
        }
        if attempt < READBACK_ATTEMPTS {
            log::debug!(
                "firmware attribute read-back pending: {name}={value}; attempt={attempt}/{READBACK_ATTEMPTS}; observed={observed:?}"
            );
            thread::sleep(READBACK_DELAY);
            observed = read_i64(&path);
        }
    }
    let detail = format!(
        "attribute={name}; requested={value}; read_back={observed:?}; attempts={READBACK_ATTEMPTS}"
    );
    log::warn!("firmware attribute write did not verify; {detail}");
    Err(Error::NotApplied(detail))
}
