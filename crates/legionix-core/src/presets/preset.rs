//! Presets: named sets of firmware tunables. Stored per-user in
//! `~/.config/legionix/presets.json`. A preset may carry a verified fan table.
//! It is applied only by the complete Custom profile transaction; the
//! low-level tunable-only helper never writes the curve independently.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::firmware::attributes::{self, Attribute};
use crate::presets::baseline::PerformanceDefaults;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    /// firmware attribute name -> value
    pub attrs: BTreeMap<String, i64>,
    /// Fan curve levels (1..10), not applied by the generic tunables path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_table: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_full_speed: Option<bool>,
    /// Optional per-preset tray accent as canonical `#RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tray_color: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Store {
    /// Last preset explicitly chosen by the user. This is desired state and
    /// survives profile switches; it is not proof that firmware still matches.
    #[serde(default)]
    pub active: Option<String>,
    /// Preset whose payload was last reconciled against authoritative live
    /// firmware state. UI/tray use this for the word "active".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_active: Option<String>,
    #[serde(default)]
    pub presets: Vec<Preset>,
}

#[derive(Debug)]
pub enum ApplyStatus {
    Applied,
    /// Requested value was outside the firmware range and clamped to `.0`.
    Clamped(i64),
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

fn normalized_target(value: i64, attribute: &Attribute) -> i64 {
    let clamped = value.clamp(attribute.min, attribute.max);
    let Some(increment) = attribute.increment.filter(|increment| *increment > 0) else {
        return clamped;
    };
    let offset = clamped - attribute.min;
    let max_steps = (attribute.max - attribute.min) / increment;
    let steps = ((offset + increment / 2) / increment).clamp(0, max_steps);
    attribute.min + steps * increment
}

/// Home of the invoking user: under `sudo` HOME points to /root, so prefer
/// SUDO_USER's real home from /etc/passwd — presets are per-user data.
fn user_home() -> PathBuf {
    if let Ok(sudo_user) = std::env::var("SUDO_USER")
        && let Ok(passwd) = std::fs::read_to_string("/etc/passwd")
    {
        for line in passwd.lines() {
            let fields: Vec<&str> = line.split(':').collect();
            if fields.first() == Some(&sudo_user.as_str())
                && let Some(home) = fields.get(5)
            {
                return PathBuf::from(home);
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
    fn load_unlocked(path: &std::path::Path) -> Result<Self> {
        let store = if path.exists() {
            let raw = std::fs::read_to_string(path).map_err(|source| Error::Read {
                path: path.to_path_buf(),
                source,
            })?;
            serde_json::from_str::<Self>(&raw).map_err(|e| Error::Parse {
                path: path.to_path_buf(),
                value: e.to_string(),
            })?
        } else {
            Self::default()
        };
        Ok(store)
    }

    fn ensure_parent(path: &std::path::Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|source| Error::Write {
                path: dir.to_path_buf(),
                source,
            })?;
        }
        Ok(())
    }

    fn lock_for(path: &std::path::Path) -> Result<std::fs::File> {
        let lock_path = path.with_extension("json.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|source| Error::Write {
                path: lock_path.clone(),
                source,
            })?;
        file.lock().map_err(|source| Error::Write {
            path: lock_path.clone(),
            source,
        })?;
        restore_ownership(&lock_path);
        Ok(file)
    }

    fn seed_if_empty(&mut self) -> bool {
        if !self.presets.is_empty() {
            return false;
        }
        // Seed and persist a Default preset whenever the list is empty (fresh
        // install, or the user cleared everything). Prefer a snapshot of the
        // current firmware attrs so a later apply preserves the running
        // limits. If inventory is temporarily unavailable, an empty neutral
        // preset is safer than guessing firmware defaults; it still gives the
        // tray a deterministic Custom target and can be edited later.
        let seed = from_current("Default").unwrap_or_else(|error| {
            log::warn!("cannot snapshot tunables for Default preset: {error}");
            Preset {
                name: "Default".into(),
                attrs: BTreeMap::new(),
                fan_table: None,
                fan_full_speed: None,
                tray_color: None,
            }
        });
        self.presets.push(seed);
        self.active = Some("Default".into());
        true
    }

    fn save_unlocked(&self, path: &std::path::Path) -> Result<()> {
        static TEMP_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let raw = serde_json::to_string_pretty(self).expect("presets serialize");
        let sequence = TEMP_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.{}.{sequence}.tmp", std::process::id()));
        std::fs::write(&tmp, raw).map_err(|source| Error::Write {
            path: tmp.clone(),
            source,
        })?;
        std::fs::rename(&tmp, path).map_err(|source| {
            let _ = std::fs::remove_file(&tmp);
            Error::Write {
                path: path.to_path_buf(),
                source,
            }
        })?;
        restore_ownership(path);
        Ok(())
    }

    pub fn load() -> Result<Self> {
        let path = store_path();
        let store = Self::load_unlocked(&path)?;
        if !store.presets.is_empty() {
            return Ok(store);
        }

        Self::ensure_parent(&path)?;
        let _lock = Self::lock_for(&path)?;
        let mut latest = Self::load_unlocked(&path)?;
        if latest.seed_if_empty() {
            latest.save_unlocked(&path)?;
        }
        Ok(latest)
    }

    pub fn save(&self) -> Result<()> {
        let path = store_path();
        Self::ensure_parent(&path)?;
        let _lock = Self::lock_for(&path)?;
        self.save_unlocked(&path)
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

    /// Deep-copy a preset under a new name. This is config-only: active
    /// selection and hardware state remain unchanged.
    pub fn clone_preset(&mut self, source: &str, new_name: &str) -> Result<()> {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err(Error::NotSupported("preset name cannot be empty".into()));
        }
        if self.presets.iter().any(|preset| preset.name == new_name) {
            return Err(Error::NotSupported(format!(
                "preset {new_name:?} already exists"
            )));
        }
        let mut cloned = self
            .find(source)
            .cloned()
            .ok_or_else(|| Error::NotSupported(format!("preset {source:?} does not exist")))?;
        cloned.name = new_name.to_owned();
        self.presets.push(cloned);
        Ok(())
    }

    /// Rename a preset without changing its payload or losing the explicit
    /// active marker. The GUI keeps editor/selection state separately, but
    /// the persisted active intent must follow the renamed preset.
    pub fn rename_preset(&mut self, old_name: &str, new_name: &str) -> Result<()> {
        let new_name = new_name.trim();
        if new_name.is_empty() {
            return Err(Error::NotSupported("preset name cannot be empty".into()));
        }
        if old_name != new_name && self.presets.iter().any(|preset| preset.name == new_name) {
            return Err(Error::NotSupported(format!(
                "preset {new_name:?} already exists"
            )));
        }
        let preset = self
            .presets
            .iter_mut()
            .find(|preset| preset.name == old_name)
            .ok_or_else(|| Error::NotSupported(format!("preset {old_name:?} does not exist")))?;
        preset.name = new_name.to_owned();
        if self.active.as_deref() == Some(old_name) {
            self.active = Some(new_name.to_owned());
        }
        if self.effective_active.as_deref() == Some(old_name) {
            self.effective_active = Some(new_name.to_owned());
        }
        Ok(())
    }

    /// Firmware-reconciled active preset. Desired selection remains available
    /// through [`Self::selected`] even when firmware no longer matches it.
    pub fn active(&self) -> Option<&Preset> {
        self.effective_active
            .as_deref()
            .and_then(|name| self.presets.iter().find(|p| p.name == name))
    }

    pub fn selected(&self) -> Option<&Preset> {
        self.active
            .as_deref()
            .and_then(|name| self.presets.iter().find(|p| p.name == name))
    }

    /// Which preset exactly matches current firmware-visible values.
    ///
    /// Each preset value is clamped to the attribute's firmware [min..max]
    /// and increment before exact comparison, matching the apply path.
    /// Unavailable attributes are not evidence either way. A stored fan curve
    /// participates when the bridge exposes a live curve.
    pub fn find_effective(&self, live: &[Attribute], fan_curve: Option<&[u8]>) -> Option<&Preset> {
        let mut best: Option<((bool, bool, usize), &Preset)> = None;
        for preset in &self.presets {
            let mut matched = 0usize;
            let mut exact = true;
            for (name, &want) in &preset.attrs {
                let Some(attribute) = live.iter().find(|attribute| attribute.name == *name) else {
                    continue;
                };
                if normalized_target(want, attribute) != attribute.current {
                    exact = false;
                    break;
                }
                matched += 1;
            }
            if !exact {
                continue;
            }
            if let (Some(want), Some(observed)) = (preset.fan_table.as_deref(), fan_curve) {
                if want != observed {
                    continue;
                }
                matched += 1;
            }
            if matched == 0 {
                continue;
            }
            let rank = (
                self.active.as_deref() == Some(preset.name.as_str()),
                self.effective_active.as_deref() == Some(preset.name.as_str()),
                matched,
            );
            if best.as_ref().is_none_or(|(best_rank, _)| rank > *best_rank) {
                best = Some((rank, preset));
            }
        }
        best.map(|(_, preset)| preset)
    }

    /// Refresh the persisted effective marker from real firmware state.
    /// Returns true only when the marker changed and should be saved.
    pub fn reconcile_effective(
        &mut self,
        profile: &str,
        live: &[Attribute],
        fan_curve: Option<&[u8]>,
    ) -> bool {
        let effective = if crate::profile::allows_attribute_writes(profile) {
            self.find_effective(live, fan_curve)
                .map(|preset| preset.name.clone())
        } else {
            None
        };
        if self.effective_active == effective {
            return false;
        }
        self.effective_active = effective;
        true
    }

    /// Cross-process firmware reconciliation. GUI and tray both call this,
    /// so re-read under the store lock and mutate only the effective marker.
    pub fn reconcile_effective_persisted(
        profile: &str,
        live: &[Attribute],
        fan_curve: Option<&[u8]>,
    ) -> Result<Self> {
        let path = store_path();
        Self::ensure_parent(&path)?;
        let _lock = Self::lock_for(&path)?;
        let mut latest = Self::load_unlocked(&path)?;
        let seeded = latest.seed_if_empty();
        let changed = latest.reconcile_effective(profile, live, fan_curve);
        if seeded || changed {
            latest.save_unlocked(&path)?;
        }
        Ok(latest)
    }

    /// Persist a user selection only after the complete daemon transaction
    /// has confirmed profile, tunables and optional fan-curve read-back.
    pub fn mark_applied_persisted(name: &str) -> Result<Self> {
        let path = store_path();
        Self::ensure_parent(&path)?;
        let _lock = Self::lock_for(&path)?;
        let mut latest = Self::load_unlocked(&path)?;
        latest.seed_if_empty();
        if latest.find(name).is_none() {
            return Err(Error::NotSupported(format!(
                "preset {name:?} does not exist"
            )));
        }
        latest.active = Some(name.to_owned());
        latest.effective_active = Some(name.to_owned());
        latest.save_unlocked(&path)?;
        Ok(latest)
    }

    /// Compatibility helper for callers that only have tunable read-back.
    pub fn find_active(&self, live: &[Attribute]) -> Option<&Preset> {
        self.find_effective(live, None)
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

/// Validate and canonicalize a user-supplied tray colour.
///
/// Imported or hand-edited presets may contain arbitrary strings, so every
/// read site must treat `None` as "use the profile default" rather than
/// assuming persisted data is valid.
pub fn normalize_tray_color(value: &str) -> Option<String> {
    let hex = value.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_uppercase()))
}

pub fn parse_tray_color(value: &str) -> Option<[u8; 3]> {
    let normalized = normalize_tray_color(value)?;
    Some([
        u8::from_str_radix(&normalized[1..3], 16).ok()?,
        u8::from_str_radix(&normalized[3..5], 16).ok()?,
        u8::from_str_radix(&normalized[5..7], 16).ok()?,
    ])
}

/// Create a mutable user preset from immutable firmware-declared defaults.
/// Fan-table baseline records are intentionally not converted: they are RPM
/// evidence, not writable method-5 curve levels.
pub fn from_performance_defaults(name: &str, source: &PerformanceDefaults) -> Result<Preset> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::NotSupported("preset name cannot be empty".into()));
    }
    if source.attrs.is_empty() {
        return Err(Error::NotSupported(format!(
            "profile {:?} has no known performance defaults",
            source.profile
        )));
    }
    Ok(Preset {
        name: name.to_owned(),
        attrs: source.attrs.clone(),
        fan_table: None,
        fan_full_speed: None,
        tray_color: None,
    })
}

/// Apply every attribute of the preset, continuing on individual failures.
/// Requires root; values take effect in the `custom` platform profile.
///
/// This deliberately writes even when `current_value` already matches the
/// target. Lenovo firmware can retain the value reported by the WMI getter
/// while resetting its *effective* custom-mode limit after a profile switch.
/// Re-sending SetFeature is therefore required to activate the preset; merely
/// treating a matching getter value as success leaves the CPU/GPU running the
/// previous profile's limits.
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
                    let target = normalized_target(value, &a);
                    if a.current == target {
                        log::info!(
                            "preset reapply: forcing firmware write for {attr}={target}; getter already matched but profile transitions may reset the effective limit"
                        );
                    }
                    match attributes::set(attr, target) {
                        Ok(()) if target != value => ApplyStatus::Clamped(target),
                        Ok(()) => ApplyStatus::Applied,
                        Err(e) => ApplyStatus::Failed(e.to_string()),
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
        tray_color: None,
    })
}

/// Preset seeded from the firmware-attributes provider's selected
/// `default_value` page. This is normally Custom or mode-independent data and
/// must not be presented as Quiet/Balanced/Performance. Stock per-mode
/// defaults live in the separate immutable baseline store.
pub fn from_defaults(name: &str) -> Result<Preset> {
    let attrs = attributes::list()?
        .into_iter()
        .map(|a| (a.name, a.default))
        .collect();
    Ok(Preset {
        name: name.to_string(),
        attrs,
        fan_table: None,
        fan_full_speed: None,
        tray_color: None,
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
            tray_color: None,
        }
    }
    fn live(attrs: &[(&str, i64, i64, i64)]) -> Vec<Attribute> {
        attrs
            .iter()
            .map(|(name, current, min, max)| Attribute {
                name: name.to_string(),
                display_name: name.to_string(),
                current: *current,
                min: *min,
                max: *max,
                default: *current,
                increment: None,
            })
            .collect()
    }

    #[test]
    fn exact_match_wins() {
        let store = Store {
            active: None,
            effective_active: None,
            presets: vec![
                preset("Quiet", &[("ppt_pl1_spl", 30)]),
                preset("Perf", &[("ppt_pl1_spl", 65)]),
            ],
        };
        let active = store.find_active(&live(&[("ppt_pl1_spl", 65, 0, 100)]));
        assert_eq!(active.map(|p| p.name.as_str()), Some("Perf"));
    }

    #[test]
    fn firmware_divergence_clears_effective_match_without_tolerance() {
        let store = Store {
            active: None,
            effective_active: None,
            presets: vec![preset("Perf", &[("ppt_pl1_spl", 65)])],
        };
        assert!(
            store
                .find_active(&live(&[("ppt_pl1_spl", 64, 0, 100)]))
                .is_none()
        );
        assert!(
            store
                .find_active(&live(&[("ppt_pl1_spl", 65, 0, 100)]))
                .is_some()
        );
    }

    #[test]
    fn reconciliation_tracks_firmware_without_losing_user_intent() {
        let mut store = Store {
            active: Some("Gaming".into()),
            effective_active: Some("Gaming".into()),
            presets: vec![
                preset("Quiet", &[("ppt_pl1_spl", 30)]),
                preset("Gaming", &[("ppt_pl1_spl", 65)]),
            ],
        };

        assert!(store.reconcile_effective("custom", &live(&[("ppt_pl1_spl", 30, 0, 100)]), None,));
        assert_eq!(
            store.selected().map(|preset| preset.name.as_str()),
            Some("Gaming")
        );
        assert_eq!(
            store.active().map(|preset| preset.name.as_str()),
            Some("Quiet")
        );

        assert!(store.reconcile_effective("custom", &live(&[("ppt_pl1_spl", 42, 0, 100)]), None,));
        assert_eq!(
            store.selected().map(|preset| preset.name.as_str()),
            Some("Gaming")
        );
        assert!(store.active().is_none());
    }

    #[test]
    fn non_custom_profile_clears_only_effective_preset() {
        let mut store = Store {
            active: Some("Gaming".into()),
            effective_active: Some("Gaming".into()),
            presets: vec![preset("Gaming", &[("ppt_pl1_spl", 65)])],
        };

        assert!(
            store.reconcile_effective("balanced", &live(&[("ppt_pl1_spl", 65, 0, 100)]), None,)
        );
        assert_eq!(
            store.selected().map(|preset| preset.name.as_str()),
            Some("Gaming")
        );
        assert!(store.active().is_none());
    }

    #[test]
    fn live_fan_curve_participates_in_effective_match() {
        let mut gaming = preset("Gaming", &[("ppt_pl1_spl", 65)]);
        gaming.fan_table = Some(vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        let store = Store {
            active: Some("Gaming".into()),
            effective_active: None,
            presets: vec![gaming],
        };
        let attrs = live(&[("ppt_pl1_spl", 65, 0, 100)]);

        assert!(
            store
                .find_effective(&attrs, Some(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 9]))
                .is_none()
        );
        assert_eq!(
            store
                .find_effective(&attrs, Some(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]))
                .map(|preset| preset.name.as_str()),
            Some("Gaming")
        );
    }

    #[test]
    fn legacy_store_without_effective_marker_still_loads() {
        let store: Store = serde_json::from_str(
            r#"{"active":"Gaming","presets":[{"name":"Gaming","attrs":{"ppt_pl1_spl":65}}]}"#,
        )
        .expect("legacy store");

        assert_eq!(
            store.selected().map(|preset| preset.name.as_str()),
            Some("Gaming")
        );
        assert!(store.active().is_none());
    }

    #[test]
    fn missing_attr_is_skipped_not_disqualifying() {
        // Preset declares two attrs but only one is exposed right now (dGPU
        // asleep, model without the knob, etc). The visible one matches, so
        // the preset is still considered active.
        let store = Store {
            active: None,
            effective_active: None,
            presets: vec![preset("Perf", &[("ppt_pl1_spl", 65), ("ppt_pl2_sppt", 80)])],
        };
        let active = store.find_active(&live(&[("ppt_pl1_spl", 65, 0, 100)]));
        assert_eq!(active.map(|p| p.name.as_str()), Some("Perf"));
    }

    #[test]
    fn preset_value_above_max_matches_clamped_live() {
        // Preset asks for 100 W but firmware caps at 60 W. On apply the
        // effective value is 60. The active check should still match.
        let store = Store {
            active: None,
            effective_active: None,
            presets: vec![preset("Beast", &[("ppt_pl1_spl", 100)])],
        };
        let active = store.find_active(&live(&[("ppt_pl1_spl", 60, 20, 60)]));
        assert_eq!(active.map(|p| p.name.as_str()), Some("Beast"));
    }

    #[test]
    fn target_aligns_to_firmware_scalar_increment() {
        let attribute = Attribute {
            name: "cpu_temp".into(),
            display_name: "CPU temperature".into(),
            current: 80,
            min: 75,
            max: 95,
            default: 85,
            increment: Some(5),
        };
        assert_eq!(normalized_target(81, &attribute), 80);
        assert_eq!(normalized_target(83, &attribute), 85);
        assert_eq!(normalized_target(100, &attribute), 95);

        let uneven_max = Attribute {
            min: 0,
            max: 99,
            increment: Some(10),
            ..attribute
        };
        assert_eq!(normalized_target(99, &uneven_max), 90);
    }

    #[test]
    fn clone_preserves_payload_without_changing_active() {
        let original = Preset {
            name: "Original".into(),
            attrs: [("ppt_pl1_spl".into(), 45)].into(),
            fan_table: Some(vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
            fan_full_speed: Some(false),
            tray_color: Some("#7C3AED".into()),
        };
        let mut store = Store {
            active: Some("Original".into()),
            effective_active: Some("Original".into()),
            presets: vec![original.clone()],
        };

        store.clone_preset("Original", "Copy").unwrap();

        assert_eq!(store.active.as_deref(), Some("Original"));
        let copy = store.find("Copy").unwrap();
        assert_eq!(copy.attrs, original.attrs);
        assert_eq!(copy.fan_table, original.fan_table);
        assert_eq!(copy.fan_full_speed, original.fan_full_speed);
        assert_eq!(copy.tray_color, original.tray_color);
        assert!(store.clone_preset("Original", "Copy").is_err());
    }

    #[test]
    fn rename_preserves_payload_and_moves_active_marker() {
        let original = Preset {
            name: "Original".into(),
            attrs: [("ppt_pl1_spl".into(), 45)].into(),
            fan_table: Some(vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
            fan_full_speed: Some(false),
            tray_color: Some("#00C2FF".into()),
        };
        let mut store = Store {
            active: Some("Original".into()),
            effective_active: Some("Original".into()),
            presets: vec![original.clone(), preset("Existing", &[])],
        };

        store.rename_preset("Original", "Renamed").unwrap();

        assert_eq!(store.active.as_deref(), Some("Renamed"));
        assert_eq!(store.effective_active.as_deref(), Some("Renamed"));
        let renamed = store.find("Renamed").unwrap();
        assert_eq!(renamed.attrs, original.attrs);
        assert_eq!(renamed.fan_table, original.fan_table);
        assert_eq!(renamed.fan_full_speed, original.fan_full_speed);
        assert_eq!(renamed.tray_color, original.tray_color);
        assert!(store.find("Original").is_none());
        assert!(store.rename_preset("Renamed", "Existing").is_err());
        assert!(store.rename_preset("Missing", "Other").is_err());
    }

    #[test]
    fn baseline_defaults_create_tunable_only_preset() {
        let source = PerformanceDefaults {
            profile: "balanced".into(),
            attrs: [("ppt_pl1_spl".into(), 45)].into(),
            complete: false,
        };

        let preset = from_performance_defaults("Balanced copy", &source).unwrap();

        assert_eq!(preset.attrs, source.attrs);
        assert!(preset.fan_table.is_none());
        assert!(preset.fan_full_speed.is_none());
        assert!(preset.tray_color.is_none());
    }

    #[test]
    fn tray_colour_is_canonical_and_invalid_values_fall_back() {
        assert_eq!(normalize_tray_color("#7c3aEd").as_deref(), Some("#7C3AED"));
        assert_eq!(parse_tray_color("#00C2FF"), Some([0x00, 0xC2, 0xFF]));
        assert!(normalize_tray_color("7C3AED").is_none());
        assert!(normalize_tray_color("#12345").is_none());
        assert!(normalize_tray_color("#nothex").is_none());
    }

    #[test]
    fn legacy_preset_without_tray_colour_still_loads() {
        let legacy: Preset = serde_json::from_str(
            r#"{"name":"Legacy","attrs":{"ppt_pl1_spl":45},"fan_full_speed":false}"#,
        )
        .expect("legacy preset");
        assert!(legacy.tray_color.is_none());
    }
}
