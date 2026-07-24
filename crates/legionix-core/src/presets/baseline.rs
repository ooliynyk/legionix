//! Immutable, firmware-declared stock-profile baselines.
//!
//! Baselines are evidence, not requested mutations. They are stored separately
//! from user presets and never applied automatically. Capability Data 01 is the
//! only source used for stock performance defaults; the generic
//! `firmware-attributes/default_value` page must not be relabelled Performance.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::firmware::{profile::ProfileInterface, wmi_bridge};

const SCHEMA_VERSION: u32 = 1;
const SUPPORT_VALID: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttrBaseline {
    pub raw_id: u32,
    pub support: u32,
    pub default: u32,
    pub step: u32,
    pub min: u32,
    pub max: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FanTableBaseline {
    pub instance: u8,
    pub raw_mode: u8,
    pub raw_fan_id: u8,
    pub raw_sensor_id: u8,
    pub speeds_rpm: Vec<u32>,
    pub thresholds: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileBaseline {
    pub raw_mode: u8,
    /// Known portable tunable name -> firmware-declared mode default/range.
    pub attrs: BTreeMap<String, AttrBaseline>,
    /// Unknown capability records are retained for future driver support.
    pub unknown_attrs: Vec<AttrBaseline>,
    /// Association is by firmware raw mode only; thresholds remain in the
    /// controller's sensor domain and are not CPU-package temperatures.
    pub fan_tables: Vec<FanTableBaseline>,
    /// Every advertised record for this raw mode was valid, had a coherent
    /// default/range/step tuple, and was unique. This describes capture
    /// integrity; it does not claim that every Legion generation exposes the
    /// same conceptual set of tunables.
    pub performance_complete: bool,
    pub fan_curve_complete: bool,
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provenance {
    pub provider: String,
    pub provider_node: String,
    pub advertised_profiles: Vec<String>,
    pub observed_profile: String,
    pub kernel_release: String,
    pub bios_version: String,
    pub product_name: String,
    pub bridge_capabilities: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BaselineCapture {
    pub compatibility_key: String,
    pub captured_at_unix: u64,
    pub provenance: Provenance,
    pub profiles: BTreeMap<String, ProfileBaseline>,
    /// Raw modes not safely mappable to an advertised standard profile.
    pub unmapped_modes: BTreeMap<u8, ProfileBaseline>,
}

/// Validated firmware-declared performance defaults that can seed a user
/// preset without changing the active platform profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerformanceDefaults {
    pub profile: String,
    pub attrs: BTreeMap<String, i64>,
    /// False means the known attributes are safe to use, but the firmware
    /// capture also contained unknown or malformed records.
    pub complete: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BaselineStore {
    #[serde(default = "schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub captures: Vec<BaselineCapture>,
}

const fn schema_version() -> u32 {
    SCHEMA_VERSION
}

impl Default for BaselineStore {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            captures: Vec::new(),
        }
    }
}

fn read(path: &str) -> String {
    std::fs::read_to_string(path)
        .map(|value| value.trim().to_owned())
        .unwrap_or_default()
}

fn compatibility_key() -> Result<String> {
    let interface = ProfileInterface::discover()?;
    let product_name = read("/sys/class/dmi/id/product_name");
    let bios_version = read("/sys/class/dmi/id/bios_version");
    compatibility_key_from(interface.provider(), &product_name, &bios_version)
}

fn compatibility_key_from(
    provider: &str,
    product_name: &str,
    bios_version: &str,
) -> Result<String> {
    if provider.is_empty() || product_name.is_empty() || bios_version.is_empty() {
        return Err(Error::NotSupported(
            "firmware baseline identity requires provider, product and BIOS".into(),
        ));
    }
    Ok(format!("{provider}|{product_name}|{bios_version}"))
}

fn user_home() -> PathBuf {
    if let Ok(sudo_user) = std::env::var("SUDO_USER")
        && let Ok(passwd) = std::fs::read_to_string("/etc/passwd")
    {
        for line in passwd.lines() {
            let fields = line.split(':').collect::<Vec<_>>();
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
    base.join("legionix").join("baselines.json")
}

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

fn standard_profile(raw_mode: u8) -> Option<&'static str> {
    match raw_mode {
        0x01 => Some("low-power"),
        0x02 => Some("balanced"),
        0x03 => Some("performance"),
        0xe0 => Some("max-power"),
        0xff => Some("custom"),
        _ => None,
    }
}

fn tunable_name(raw_id: u32) -> Option<&'static str> {
    // Ignore only the mode byte. Device/feature/type are protocol IDs from the
    // upstream lenovo-wmi-other ABI, never DMI/model constants.
    match raw_id & 0xffff_00ff {
        0x0101_0000 => Some("ppt_pl2_sppt"),
        0x0102_0000 => Some("ppt_pl1_spl"),
        0x0103_0000 => Some("ppt_pl3_fppt"),
        0x0104_0000 => Some("cpu_temp"),
        0x0106_0000 => Some("ppt_cpu_cl"),
        0x0201_0000 => Some("gpu_nv_ppab"),
        0x0202_0000 => Some("gpu_nv_ctgp"),
        0x0203_0000 => Some("gpu_temp"),
        0x0204_0000 => Some("gpu_nv_ac_offset"),
        _ => None,
    }
}

fn blank_profile(raw_mode: u8) -> ProfileBaseline {
    ProfileBaseline {
        raw_mode,
        attrs: BTreeMap::new(),
        unknown_attrs: Vec::new(),
        fan_tables: Vec::new(),
        performance_complete: false,
        fan_curve_complete: false,
        missing: Vec::new(),
    }
}

fn capdata_shape_valid(record: &wmi_bridge::Capdata01) -> bool {
    record.min <= record.default
        && record.default <= record.max
        && record.step > 0
        && (record.default - record.min).is_multiple_of(record.step)
}

fn performance_capture_complete(
    profile: &ProfileBaseline,
    incomplete_performance: &BTreeSet<u8>,
) -> bool {
    !profile.attrs.is_empty()
        && profile.unknown_attrs.is_empty()
        && !incomplete_performance.contains(&profile.raw_mode)
}

pub fn capture() -> Result<BaselineCapture> {
    let interface = ProfileInterface::discover()?;
    let observed_before = interface.current()?;
    let capdata = wmi_bridge::get_capdata01()?;
    let fan_tables = wmi_bridge::get_fan_tables().unwrap_or_default();
    let observed_after = interface.current()?;

    let mut by_mode = BTreeMap::<u8, ProfileBaseline>::new();
    let mut incomplete_performance = BTreeSet::<u8>::new();
    for record in capdata {
        let mode = ((record.id >> 8) & 0xff) as u8;
        let baseline = AttrBaseline {
            raw_id: record.id,
            support: record.support,
            default: record.default,
            step: record.step,
            min: record.min,
            max: record.max,
        };
        let profile = by_mode.entry(mode).or_insert_with(|| blank_profile(mode));
        if record.support & SUPPORT_VALID == 0 {
            incomplete_performance.insert(mode);
            profile
                .missing
                .push(format!("capdata 0x{:08x} is not marked valid", record.id));
            profile.unknown_attrs.push(baseline);
        } else if !capdata_shape_valid(&record) {
            incomplete_performance.insert(mode);
            profile.missing.push(format!(
                "capdata 0x{:08x} has an invalid range/default/step tuple",
                record.id
            ));
            profile.unknown_attrs.push(baseline);
        } else if let Some(name) = tunable_name(record.id) {
            if profile.attrs.contains_key(name) {
                incomplete_performance.insert(mode);
                profile.missing.push(format!(
                    "duplicate capdata records map to performance attribute {name}"
                ));
                profile.unknown_attrs.push(baseline);
            } else {
                profile.attrs.insert(name.to_owned(), baseline);
            }
        } else {
            profile.unknown_attrs.push(baseline);
        }
    }

    for table in fan_tables {
        let profile = by_mode
            .entry(table.mode)
            .or_insert_with(|| blank_profile(table.mode));
        profile.fan_tables.push(FanTableBaseline {
            instance: table.instance,
            raw_mode: table.mode,
            raw_fan_id: table.fan_id,
            raw_sensor_id: table.sensor_id,
            speeds_rpm: table.speeds_rpm,
            thresholds: table.temps_c,
        });
    }

    for profile in by_mode.values_mut() {
        profile.performance_complete =
            performance_capture_complete(profile, &incomplete_performance);
        profile.fan_curve_complete = !profile.fan_tables.is_empty()
            && profile
                .fan_tables
                .iter()
                .all(|table| table.speeds_rpm.len() == 10 && table.thresholds.len() == 10);
        if profile.attrs.is_empty() {
            profile
                .missing
                .push("no known mode-specific performance defaults".into());
        } else if !profile.performance_complete {
            profile
                .missing
                .push("performance defaults contain unknown or invalid records".into());
        }
        if !profile.fan_curve_complete {
            profile
                .missing
                .push("no complete fan table for this raw mode".into());
        }
    }

    let mut profiles = BTreeMap::new();
    let mut unmapped_modes = BTreeMap::new();
    let portable_mode_mapping = interface.provider() == "lenovo-wmi-gamezone";
    for (raw_mode, profile) in by_mode {
        if portable_mode_mapping
            && let Some(label) = standard_profile(raw_mode)
            && interface.choices.iter().any(|choice| choice == label)
        {
            profiles.insert(label.to_owned(), profile);
        } else {
            unmapped_modes.insert(raw_mode, profile);
        }
    }
    if portable_mode_mapping {
        for (mode, label) in [
            (0x01, "low-power"),
            (0x02, "balanced"),
            (0x03, "performance"),
            (0xe0, "max-power"),
            (0xff, "custom"),
        ] {
            if interface.choices.iter().any(|choice| choice == label)
                && !profiles.contains_key(label)
            {
                let mut missing = blank_profile(mode);
                missing
                    .missing
                    .push("firmware exposed the profile but no capdata page".into());
                profiles.insert(label.to_owned(), missing);
            }
        }
    }

    if observed_before != observed_after {
        for profile in profiles.values_mut() {
            profile
                .missing
                .push("platform profile changed during read-only capture".into());
        }
    }

    let bios_version = read("/sys/class/dmi/id/bios_version");
    let product_name = read("/sys/class/dmi/id/product_name");
    let provider = interface.provider().to_owned();
    let compatibility_key = compatibility_key_from(&provider, &product_name, &bios_version)?;
    Ok(BaselineCapture {
        compatibility_key,
        captured_at_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        provenance: Provenance {
            provider,
            provider_node: interface.node().display().to_string(),
            advertised_profiles: interface.choices.clone(),
            observed_profile: observed_after,
            kernel_release: read("/proc/sys/kernel/osrelease"),
            bios_version,
            product_name,
            bridge_capabilities: wmi_bridge::capabilities().unwrap_or_default(),
        },
        profiles,
        unmapped_modes,
    })
}

impl BaselineStore {
    pub fn load() -> Result<Self> {
        let path = store_path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(&path).map_err(|source| Error::Read {
            path: path.clone(),
            source,
        })?;
        serde_json::from_str(&raw).map_err(|error| Error::Parse {
            path,
            value: error.to_string(),
        })
    }

    pub fn save(&self) -> Result<()> {
        let path = store_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|source| Error::Write {
                path: dir.to_owned(),
                source,
            })?;
        }
        let raw = serde_json::to_string_pretty(self).expect("baseline store serializes");
        std::fs::write(&path, raw).map_err(|source| Error::Write {
            path: path.clone(),
            source,
        })?;
        restore_ownership(&path);
        Ok(())
    }

    pub fn refresh(&mut self) -> Result<&BaselineCapture> {
        let capture = capture()?;
        let index = if let Some(index) = self
            .captures
            .iter()
            .position(|item| item.compatibility_key == capture.compatibility_key)
        {
            self.captures[index] = capture;
            index
        } else {
            self.captures.push(capture);
            self.captures.len() - 1
        };
        self.save()?;
        Ok(&self.captures[index])
    }

    /// Capture matching the currently booted provider, model and BIOS.
    /// Baselines from another machine or firmware revision must never seed
    /// presets on this one.
    pub fn current_capture(&self) -> Result<Option<&BaselineCapture>> {
        let key = compatibility_key()?;
        Ok(self
            .captures
            .iter()
            .find(|capture| capture.compatibility_key == key))
    }
}

impl BaselineCapture {
    /// Known per-mode defaults in stable platform-profile order. Partial
    /// captures remain useful when they contain validated known attributes;
    /// callers surface `complete=false` instead of hiding the evidence.
    pub fn performance_defaults(&self) -> Vec<PerformanceDefaults> {
        [
            "low-power",
            "quiet",
            "balanced",
            "performance",
            "max-power",
            "custom",
        ]
        .into_iter()
        .filter_map(|profile| {
            let baseline = self.profiles.get(profile)?;
            let attrs = baseline
                .attrs
                .iter()
                .map(|(name, attr)| (name.clone(), i64::from(attr.default)))
                .collect::<BTreeMap<_, _>>();
            (!attrs.is_empty()).then(|| PerformanceDefaults {
                profile: profile.to_owned(),
                attrs,
                complete: baseline.performance_complete,
            })
        })
        .collect()
    }
}

pub fn refresh_store() -> Result<BaselineStore> {
    let mut store = BaselineStore::load()?;
    let capture = capture()?;
    if let Some(existing) = store
        .captures
        .iter_mut()
        .find(|item| item.compatibility_key == capture.compatibility_key)
    {
        *existing = capture;
    } else {
        store.captures.push(capture);
    }
    store.save()?;
    Ok(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_modes_and_attributes_are_model_independent() {
        assert_eq!(standard_profile(1), Some("low-power"));
        assert_eq!(standard_profile(3), Some("performance"));
        assert_eq!(standard_profile(0x42), None);
        assert_eq!(tunable_name(0x0102_0300), Some("ppt_pl1_spl"));
        assert_eq!(tunable_name(0x0202_ff00), Some("gpu_nv_ctgp"));
    }

    #[test]
    fn capdata_defaults_must_fit_the_advertised_grid() {
        let mut record = wmi_bridge::Capdata01 {
            instance: 0,
            id: 0x0102_0200,
            support: SUPPORT_VALID,
            default: 45,
            step: 5,
            min: 20,
            max: 80,
        };
        assert!(capdata_shape_valid(&record));
        record.default = 44;
        assert!(!capdata_shape_valid(&record));
        record.default = 45;
        record.step = 0;
        assert!(!capdata_shape_valid(&record));
    }

    #[test]
    fn known_partial_profile_defaults_are_safe_preset_sources() {
        let mut profiles = BTreeMap::new();
        let mut balanced = blank_profile(0x02);
        balanced.attrs.insert(
            "ppt_pl1_spl".into(),
            AttrBaseline {
                raw_id: 0x0102_0200,
                support: SUPPORT_VALID,
                default: 45,
                step: 5,
                min: 20,
                max: 80,
            },
        );
        balanced.performance_complete = false;
        balanced.fan_tables.push(FanTableBaseline {
            instance: 0,
            raw_mode: 0x02,
            raw_fan_id: 0,
            raw_sensor_id: 0,
            speeds_rpm: vec![1000; 10],
            thresholds: vec![40; 10],
        });
        profiles.insert("balanced".into(), balanced);
        let capture = BaselineCapture {
            compatibility_key: "test".into(),
            captured_at_unix: 0,
            provenance: Provenance {
                provider: "lenovo-wmi-gamezone".into(),
                provider_node: "/test".into(),
                advertised_profiles: vec!["balanced".into()],
                observed_profile: "balanced".into(),
                kernel_release: String::new(),
                bios_version: String::new(),
                product_name: String::new(),
                bridge_capabilities: String::new(),
            },
            profiles,
            unmapped_modes: BTreeMap::new(),
        };

        let sources = capture.performance_defaults();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].profile, "balanced");
        assert_eq!(sources[0].attrs.get("ppt_pl1_spl"), Some(&45));
        assert!(!sources[0].complete);
        assert_eq!(sources[0].attrs.len(), 1, "fan evidence is never converted");
    }

    #[test]
    fn compatibility_identity_must_be_complete() {
        assert_eq!(
            compatibility_key_from("lenovo-wmi-gamezone", "82Y9", "M3CN49WW").unwrap(),
            "lenovo-wmi-gamezone|82Y9|M3CN49WW"
        );
        assert!(compatibility_key_from("lenovo-wmi-gamezone", "82Y9", "").is_err());
        assert!(compatibility_key_from("lenovo-wmi-gamezone", "", "M3CN49WW").is_err());
    }

    #[test]
    fn valid_unknown_capdata_keeps_a_source_partial() {
        let mut profile = blank_profile(0x02);
        profile.attrs.insert(
            "ppt_pl1_spl".into(),
            AttrBaseline {
                raw_id: 0x0102_0200,
                support: SUPPORT_VALID,
                default: 45,
                step: 5,
                min: 20,
                max: 80,
            },
        );
        assert!(performance_capture_complete(&profile, &BTreeSet::new()));
        profile.unknown_attrs.push(AttrBaseline {
            raw_id: 0x0199_0200,
            support: SUPPORT_VALID,
            default: 1,
            step: 1,
            min: 0,
            max: 2,
        });
        assert!(!performance_capture_complete(&profile, &BTreeSet::new()));
    }
}
