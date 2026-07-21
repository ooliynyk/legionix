//! Presets: named sets of firmware tunables. Stored per-user in
//! `~/.config/legionix/presets.json`. A preset may carry an imported fan table
//! for reference, but legionix never writes fan tables.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::firmware::attributes;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    /// firmware attribute name -> value
    pub attrs: BTreeMap<String, i64>,
    /// Fan curve levels (1..10), kept for reference only — never applied
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_table: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_full_speed: Option<bool>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub active: Option<String>,
    #[serde(default)]
    pub presets: Vec<Preset>,
}

#[derive(Debug)]
pub enum ApplyStatus {
    Applied,
    /// Requested value was outside the firmware range and clamped to `.0`.
    Clamped(i64),
    /// Firmware already holds the effective value `.0` — no write needed.
    Unchanged(i64),
    /// Attribute not present in sysfs right now (e.g. dGPU asleep) — not an error.
    Skipped(String),
    Failed(String),
}

#[derive(Debug)]
pub struct ApplyOutcome {
    pub attr: String,
    pub value: i64,
    pub status: ApplyStatus,
}

/// Home of the invoking user: under `sudo` HOME points to /root, so prefer
/// SUDO_USER's real home from /etc/passwd — presets are per-user data.
fn user_home() -> PathBuf {
    if let Ok(sudo_user) = std::env::var("SUDO_USER") {
        if let Ok(passwd) = std::fs::read_to_string("/etc/passwd") {
            for line in passwd.lines() {
                let fields: Vec<&str> = line.split(':').collect();
                if fields.first() == Some(&sudo_user.as_str()) {
                    if let Some(home) = fields.get(5) {
                        return PathBuf::from(home);
                    }
                }
            }
        }
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn store_path() -> PathBuf {
    let base = match std::env::var_os("SUDO_USER") {
        Some(_) => user_home().join(".config"),
        None => std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| user_home().join(".config")),
    };
    base.join("legionix").join("presets.json")
}

/// If running under sudo, hand written files back to the invoking user.
fn restore_ownership(path: &std::path::Path) {
    let (Ok(uid), Ok(gid)) = (std::env::var("SUDO_UID"), std::env::var("SUDO_GID")) else {
        return;
    };
    let (Ok(uid), Ok(gid)) = (uid.parse::<u32>(), gid.parse::<u32>()) else {
        return;
    };
    let _ = std::os::unix::fs::chown(path, Some(uid), Some(gid));
    if let Some(dir) = path.parent() {
        let _ = std::os::unix::fs::chown(dir, Some(uid), Some(gid));
    }
}

impl Store {
    pub fn load() -> Result<Self> {
        let path = store_path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(&path).map_err(|source| Error::Read {
            path: path.clone(),
            source,
        })?;
        serde_json::from_str(&raw).map_err(|e| Error::Parse {
            path,
            value: e.to_string(),
        })
    }

    pub fn save(&self) -> Result<()> {
        let path = store_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|source| Error::Write {
                path: dir.to_path_buf(),
                source,
            })?;
        }
        let raw = serde_json::to_string_pretty(self).expect("presets serialize");
        std::fs::write(&path, raw).map_err(|source| Error::Write {
            path: path.clone(),
            source,
        })?;
        restore_ownership(&path);
        Ok(())
    }

    pub fn find(&self, name: &str) -> Option<&Preset> {
        self.presets.iter().find(|p| p.name == name)
    }

    /// Insert or replace a preset by name.
    pub fn upsert(&mut self, preset: Preset) {
        if let Some(existing) = self.presets.iter_mut().find(|p| p.name == preset.name) {
            *existing = preset;
        } else {
            self.presets.push(preset);
        }
    }

    /// Find the preset whose attrs best match the live snapshot. Returns None
    /// if no preset is within tolerance across the attrs it declares.
    ///
    /// Tolerance per attr: `|preset - live| <= max(1, preset / 20)` (5%).
    /// Presets whose attrs are all within tolerance qualify; the one with the
    /// most matched attrs wins, with the store's declaration order as a
    /// tiebreaker.
    pub fn find_active(&self, live: &BTreeMap<String, i64>) -> Option<&Preset> {
        let mut best: Option<(usize, &Preset)> = None;
        for p in &self.presets {
            let mut matched = 0usize;
            let mut all_ok = true;
            for (attr, &want) in &p.attrs {
                let Some(&got) = live.get(attr) else {
                    all_ok = false;
                    break;
                };
                let tolerance = std::cmp::max(1, (want.abs() / 20).max(1));
                if (want - got).abs() > tolerance {
                    all_ok = false;
                    break;
                }
                matched += 1;
            }
            if all_ok && matched > 0 && best.map(|(m, _)| matched > m).unwrap_or(true) {
                best = Some((matched, p));
            }
        }
        best.map(|(_, p)| p)
    }

    pub fn export_all(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(&self.presets)
    }

    pub fn export_one(&self, name: &str) -> Option<serde_json::Result<String>> {
        self.presets
            .iter()
            .find(|p| p.name == name)
            .map(|p| serde_json::to_string_pretty(&vec![p.clone()]))
    }

    /// Accepts either a `[Preset, …]` array or a single `Preset` object.
    /// The user-facing spec calls for arrays, but be robust to single-object files.
    pub fn parse_presets(json: &str) -> serde_json::Result<Vec<Preset>> {
        // Try array first, then single object.
        match serde_json::from_str::<Vec<Preset>>(json) {
            Ok(v) => Ok(v),
            Err(_) => serde_json::from_str::<Preset>(json).map(|p| vec![p]),
        }
    }
}

/// Apply every attribute of the preset, continuing on individual failures.
/// Requires root; values take effect in the `custom` platform profile.
pub fn apply(preset: &Preset) -> Vec<ApplyOutcome> {
    preset
        .attrs
        .iter()
        .map(|(attr, &value)| {
            let status = match attributes::get(attr) {
                // clamp to the firmware range: the driver rejects out-of-range
                // writes outright, so a clamped write is better than silently
                // doing nothing
                Ok(a) => {
                    let target = value.clamp(a.min, a.max);
                    if a.current == target {
                        ApplyStatus::Unchanged(target)
                    } else {
                        match attributes::set(attr, target) {
                            Ok(()) if target != value => ApplyStatus::Clamped(target),
                            Ok(()) => ApplyStatus::Applied,
                            Err(e) => ApplyStatus::Failed(e.to_string()),
                        }
                    }
                }
                Err(Error::UnknownAttribute(_)) => {
                    ApplyStatus::Skipped("attribute not present right now".into())
                }
                Err(e) => ApplyStatus::Failed(e.to_string()),
            };
            ApplyOutcome {
                attr: attr.clone(),
                value,
                status,
            }
        })
        .collect()
}

/// Snapshot the current firmware tunables into a named preset.
pub fn from_current(name: &str) -> Result<Preset> {
    let attrs = attributes::list()?
        .into_iter()
        .map(|a| (a.name, a.current))
        .collect();
    Ok(Preset {
        name: name.to_string(),
        attrs,
        fan_table: None,
        fan_full_speed: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(name: &str, attrs: &[(&str, i64)]) -> Preset {
        Preset {
            name: name.into(),
            attrs: attrs.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
            fan_table: None,
            fan_full_speed: None,
        }
    }
    fn live(attrs: &[(&str, i64)]) -> BTreeMap<String, i64> {
        attrs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    #[test]
    fn exact_match_wins() {
        let store = Store {
            active: None,
            presets: vec![
                preset("Quiet", &[("ppt_pl1_spl", 30)]),
                preset("Perf", &[("ppt_pl1_spl", 65)]),
            ],
        };
        let active = store.find_active(&live(&[("ppt_pl1_spl", 65)]));
        assert_eq!(active.map(|p| p.name.as_str()), Some("Perf"));
    }

    #[test]
    fn tolerance_5_percent() {
        let store = Store {
            active: None,
            presets: vec![preset("Perf", &[("ppt_pl1_spl", 65)])],
        };
        // 65 * 5% = 3.25, floored to 3.
        assert!(store.find_active(&live(&[("ppt_pl1_spl", 62)])).is_some());
        assert!(store.find_active(&live(&[("ppt_pl1_spl", 68)])).is_some());
        assert!(store.find_active(&live(&[("ppt_pl1_spl", 61)])).is_none());
    }

    #[test]
    fn missing_attr_disqualifies() {
        let store = Store {
            active: None,
            presets: vec![preset("Perf", &[("ppt_pl1_spl", 65), ("ppt_pl2_sppt", 80)])],
        };
        assert!(store.find_active(&live(&[("ppt_pl1_spl", 65)])).is_none());
    }
}
