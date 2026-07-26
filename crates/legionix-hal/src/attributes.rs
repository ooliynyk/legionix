//! Firmware tunables exposed by `lenovo-wmi-other` through the standard
//! firmware-attributes class: temperature limits, power limits, GPU cTGP etc.
//! The firmware applies them while the `custom` platform profile is active.

use std::{
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use crate::error::{Error, Result, read_i64, read_trimmed, write_str};
use serde::Serialize;

const ATTR_CLASS: &str = "/sys/class/firmware-attributes";

/// Performance tunables whose ABI is implemented by `lenovo-wmi-other`.
/// Keep this list deliberately closed: firmware-attributes may grow unrelated
/// writable endpoints which must not automatically become root D-Bus methods.
pub const SAFE_TUNABLES: &[&str] = &[
    "cpu_temp",
    "gpu_nv_ac_offset",
    "gpu_nv_ctgp",
    "gpu_nv_ppab",
    "gpu_temp",
    "ppt_cpu_cl",
    "ppt_pl1_spl",
    "ppt_pl2_sppt",
    "ppt_pl3_fppt",
];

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

pub fn is_safe_tunable(name: &str) -> bool {
    SAFE_TUNABLES.contains(&name)
}

fn find_attr_dir_in(class: &Path) -> Result<PathBuf> {
    let entries = std::fs::read_dir(class).map_err(|source| Error::Read {
        path: class.to_path_buf(),
        source,
    })?;
    let mut candidates = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("lenovo-wmi-other-")
        })
        .map(|entry| entry.path().join("attributes"))
        .filter(|dir| {
            std::fs::read_dir(dir).is_ok_and(|attrs| {
                attrs
                    .flatten()
                    .any(|attr| attr.path().join("current_value").exists())
            })
        })
        .collect::<Vec<_>>();
    candidates.sort();
    match candidates.as_slice() {
        [dir] => Ok(dir.clone()),
        [] => Err(Error::NotFound("firmware-attributes (lenovo-wmi-other)")),
        _ => Err(Error::NotSupported(format!(
            "ambiguous firmware-attributes instances: {}",
            candidates
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

pub fn attr_dir() -> Result<PathBuf> {
    find_attr_dir_in(Path::new(ATTR_CLASS))
}

fn list_in(dir: &Path, safe_only: bool) -> Result<Vec<Attribute>> {
    let mut attrs = Vec::new();
    for entry in std::fs::read_dir(dir)
        .map_err(|source| Error::Read {
            path: dir.to_path_buf(),
            source,
        })?
        .flatten()
    {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if (safe_only && !is_safe_tunable(&name)) || !path.join("current_value").exists() {
            continue;
        }
        attrs.push(Attribute {
            name,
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

pub fn list() -> Result<Vec<Attribute>> {
    let dir = attr_dir()?;
    list_in(&dir, true)
}

/// Read-only complete inventory for diagnostics. Mutation still goes through
/// the closed [`SAFE_TUNABLES`] allowlist.
pub fn list_all() -> Result<Vec<Attribute>> {
    let dir = attr_dir()?;
    list_in(&dir, false)
}

pub fn get(name: &str) -> Result<Attribute> {
    if !is_safe_tunable(name) {
        return Err(Error::UnknownAttribute(name.to_string()));
    }
    let dir = attr_dir()?;
    list_in(&dir, true)?
        .into_iter()
        .find(|a| a.name == name)
        .ok_or_else(|| Error::UnknownAttribute(name.to_string()))
}

/// Set an attribute. Requires root; only writable in the `custom` platform
/// profile (the driver returns EBUSY otherwise).
///
pub fn set(name: &str, value: i64) -> Result<()> {
    log::info!("firmware attribute write requested: {name}={value}");
    if !is_safe_tunable(name) {
        return Err(Error::UnknownAttribute(name.to_string()));
    }
    let dir = attr_dir()?;
    let attr = list_in(&dir, true)?
        .into_iter()
        .find(|attribute| attribute.name == name)
        .ok_or_else(|| Error::UnknownAttribute(name.to_string()))?;
    if !(attr.min..=attr.max).contains(&value) {
        return Err(Error::OutOfRange {
            name: name.to_string(),
            value,
            min: attr.min,
            max: attr.max,
        });
    }
    if let Some(increment) = attr.increment
        && (value - attr.min).rem_euclid(increment) != 0
    {
        return Err(Error::NotSupported(format!(
            "attribute '{name}' value {value} is not aligned to increment {increment} from {}",
            attr.min
        )));
    }
    let path = dir.join(name).join("current_value");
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

    fn fixture() -> PathBuf {
        let unique = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "legionix-attributes-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn add_attr(root: &Path, instance: &str, name: &str) {
        let dir = root.join(instance).join("attributes").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, value) in [
            ("current_value", "80"),
            ("display_name", "CPU temperature"),
            ("min_value", "75"),
            ("max_value", "95"),
            ("default_value", "85"),
            ("scalar_increment", "5"),
        ] {
            std::fs::write(dir.join(file), value).unwrap();
        }
    }

    #[test]
    fn discovers_instance_without_assuming_zero_suffix() {
        let root = fixture();
        add_attr(&root, "lenovo-wmi-other-3", "cpu_temp");
        assert_eq!(
            find_attr_dir_in(&root).unwrap(),
            root.join("lenovo-wmi-other-3/attributes")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_ambiguous_instances() {
        let root = fixture();
        add_attr(&root, "lenovo-wmi-other-0", "cpu_temp");
        add_attr(&root, "lenovo-wmi-other-1", "cpu_temp");
        assert!(matches!(
            find_attr_dir_in(&root),
            Err(Error::NotSupported(_))
        ));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inventory_exposes_only_closed_allowlist() {
        let root = fixture();
        add_attr(&root, "lenovo-wmi-other-4", "cpu_temp");
        add_attr(&root, "lenovo-wmi-other-4", "future_dangerous_knob");
        let dir = find_attr_dir_in(&root).unwrap();
        let attrs = list_in(&dir, true).unwrap();
        assert_eq!(attrs.len(), 1);
        assert_eq!(attrs[0].name, "cpu_temp");
        assert!(!is_safe_tunable("future_dangerous_knob"));
        assert_eq!(list_in(&dir, false).unwrap().len(), 2);
        std::fs::remove_dir_all(root).unwrap();
    }
}
