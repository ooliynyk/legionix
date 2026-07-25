//! Small persisted GUI preferences (range offsets), separate from tunable
//! presets. Stored in `~/.config/legionix/gui.json`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiConfig {
    /// "auto" | "en" | "uk"
    #[serde(default = "default_language")]
    pub language: String,
    /// "auto" | "dark" | "light"
    #[serde(default = "default_theme")]
    pub theme_preference: String,
    /// 0.9 | 1.0 | 1.15 | 1.3
    #[serde(default = "default_font_scale")]
    pub font_scale: f32,
    /// Whether to check for updates automatically on startup and daily.
    #[serde(default = "default_auto_update")]
    pub auto_update_check: bool,
    /// How often (minutes) to poll the update endpoint. Clamped to
    /// `MIN_UPDATE_INTERVAL_MIN..=MAX_UPDATE_INTERVAL_MIN` at read time.
    #[serde(default = "default_update_interval_min")]
    pub update_check_interval_min: i32,
    /// Dashboard telemetry refresh interval in milliseconds. Only values
    /// exposed by Settings are accepted at read time.
    #[serde(default = "default_dashboard_refresh_interval_ms")]
    pub dashboard_refresh_interval_ms: i32,
    /// Capability verdicts learned from verified user actions. Read probes
    /// cannot always distinguish a readable switch from firmware that ignores
    /// writes, so keep those stable verdicts across GUI restarts.
    #[serde(default)]
    pub learned_capabilities: BTreeMap<String, bool>,
    /// One-time preference migrations. Revision 1 replaces the pre-release
    /// interval choice with the new daily default; later choices persist.
    #[serde(default)]
    pub update_interval_revision: u8,
    /// Last fan curve explicitly applied by the user and verified by the
    /// firmware. Passive telemetry never populates this: a stock curve from
    /// Balanced/Quiet must not become a custom override.
    #[serde(default)]
    pub verified_custom_fan_curve: Option<Vec<u8>>,
    /// Tray icon artwork: "digits" (full-height temperature, fan underline)
    /// or "dial" (temperature inside a fan-speed ring). Unknown values fall
    /// back to "digits" at the render site.
    #[serde(default = "default_tray_icon_style")]
    pub tray_icon_style: String,
    /// Platform profile to apply when AC is plugged in; "" disables the
    /// automation. Applied by the tray on the transition, not continuously,
    /// so manual switches always stick until the next plug/unplug.
    #[serde(default)]
    pub profile_on_ac: String,
    /// Exact named preset to apply with `profile_on_ac` when it is Custom.
    /// Empty preserves the legacy "current active preset" behavior.
    #[serde(default)]
    pub preset_on_ac: String,
    /// Platform profile to apply when running on battery; "" disables.
    #[serde(default)]
    pub profile_on_battery: String,
    /// Exact named preset to apply with `profile_on_battery` when it is Custom.
    #[serde(default)]
    pub preset_on_battery: String,
    /// Process-triggered profile rules, first match wins. The tray matches
    /// case-insensitive substrings against stable same-UID `/proc` snapshots:
    /// full `exe` basename first, argv[0] fallback, plus `comm` as an alias.
    #[serde(default)]
    pub app_profile_rules: Vec<AppProfileRule>,
}

/// One "when this app runs, use this profile" automation rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppProfileRule {
    pub pattern: String,
    pub profile: String,
    /// Exact named preset for a Custom target. Empty keeps legacy rules valid.
    #[serde(default)]
    pub preset: String,
}

/// One automation destination. Presets are meaningful only for exact Custom;
/// callers must reject invalid or missing names before changing hardware.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileTarget {
    pub profile: String,
    pub preset: String,
}

impl ProfileTarget {
    pub fn new(profile: impl Into<String>, preset: impl Into<String>) -> Self {
        let profile = profile.into();
        Self {
            preset: if profile == "custom" {
                preset.into()
            } else {
                String::new()
            },
            profile,
        }
    }

    pub fn is_enabled(&self) -> bool {
        !self.profile.is_empty()
    }
}

impl From<&str> for ProfileTarget {
    fn from(profile: &str) -> Self {
        Self::new(profile, "")
    }
}

impl From<String> for ProfileTarget {
    fn from(profile: String) -> Self {
        Self::new(profile, "")
    }
}

impl AppProfileRule {
    pub fn target(&self) -> ProfileTarget {
        ProfileTarget::new(self.profile.clone(), self.preset.clone())
    }
}

fn default_language() -> String {
    "auto".to_string()
}

fn default_theme() -> String {
    "auto".to_string()
}

fn default_font_scale() -> f32 {
    1.0
}

fn default_auto_update() -> bool {
    true
}

fn default_tray_icon_style() -> String {
    "digits".to_string()
}

/// Bounds keep the update-check polite even if someone hand-edits gui.json.
pub const MIN_UPDATE_INTERVAL_MIN: i32 = 15;
pub const MAX_UPDATE_INTERVAL_MIN: i32 = 24 * 60;

fn default_update_interval_min() -> i32 {
    24 * 60
}

pub const DASHBOARD_REFRESH_INTERVALS_MS: [i32; 5] = [1_000, 2_000, 3_000, 5_000, 10_000];

fn default_dashboard_refresh_interval_ms() -> i32 {
    2_000
}

const CURRENT_UPDATE_INTERVAL_REVISION: u8 = 1;

impl GuiConfig {
    pub fn effective_update_interval_min(&self) -> i32 {
        self.update_check_interval_min
            .clamp(MIN_UPDATE_INTERVAL_MIN, MAX_UPDATE_INTERVAL_MIN)
    }

    pub fn effective_dashboard_refresh_interval_ms(&self) -> i32 {
        DASHBOARD_REFRESH_INTERVALS_MS
            .contains(&self.dashboard_refresh_interval_ms)
            .then_some(self.dashboard_refresh_interval_ms)
            .unwrap_or_else(default_dashboard_refresh_interval_ms)
    }

    fn migrate(&mut self) -> bool {
        if self.update_interval_revision >= CURRENT_UPDATE_INTERVAL_REVISION {
            return false;
        }
        self.update_check_interval_min = default_update_interval_min();
        self.update_interval_revision = CURRENT_UPDATE_INTERVAL_REVISION;
        true
    }
}

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            language: default_language(),
            theme_preference: default_theme(),
            font_scale: default_font_scale(),
            auto_update_check: default_auto_update(),
            update_check_interval_min: default_update_interval_min(),
            dashboard_refresh_interval_ms: default_dashboard_refresh_interval_ms(),
            learned_capabilities: BTreeMap::new(),
            update_interval_revision: CURRENT_UPDATE_INTERVAL_REVISION,
            verified_custom_fan_curve: None,
            tray_icon_style: default_tray_icon_style(),
            profile_on_ac: String::new(),
            preset_on_ac: String::new(),
            profile_on_battery: String::new(),
            preset_on_battery: String::new(),
            app_profile_rules: Vec::new(),
        }
    }
}

fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("legionix").join("gui.json")
}

// The impl above already provided `effective_update_interval_min` — keep
// the file I/O impl separate so the type stays easy to scan.
impl GuiConfig {
    pub fn learned_capability(&self, name: &str) -> Option<bool> {
        self.learned_capabilities.get(name).copied()
    }

    pub fn remember_capability(&mut self, name: impl Into<String>, supported: bool) {
        self.learned_capabilities.insert(name.into(), supported);
    }

    pub fn profile_on_ac_target(&self) -> ProfileTarget {
        ProfileTarget::new(self.profile_on_ac.clone(), self.preset_on_ac.clone())
    }

    pub fn profile_on_battery_target(&self) -> ProfileTarget {
        ProfileTarget::new(
            self.profile_on_battery.clone(),
            self.preset_on_battery.clone(),
        )
    }

    /// A valid 10-point firmware fan curve, if the user explicitly applied
    /// one before. Invalid hand-edited config is ignored safely.
    pub fn verified_custom_fan_curve(&self) -> Option<[u8; 10]> {
        valid_custom_fan_curve(self.verified_custom_fan_curve.as_deref()?)
    }

    /// Persist a curve only after daemon/HAL read-back has confirmed it.
    pub fn remember_verified_custom_fan_curve(&mut self, levels: &[u8]) -> bool {
        if valid_custom_fan_curve(levels).is_none() {
            log::warn!("gui_config: refusing invalid fan curve: {levels:?}");
            return false;
        }
        self.verified_custom_fan_curve = Some(levels.to_vec());
        true
    }

    fn load_unlocked(p: &std::path::Path) -> (Self, bool) {
        let raw = match std::fs::read_to_string(p) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return (Self::default(), false);
            }
            Err(e) => {
                log::warn!("gui_config: read {p:?} failed: {e}");
                return (Self::default(), false);
            }
        };
        let mut config = serde_json::from_str(&raw).unwrap_or_else(|e| {
            log::warn!("gui_config: parse {p:?} failed: {e}");
            Self::default()
        });
        let migrated = config.migrate();
        (config, migrated)
    }

    fn save_unlocked(&self, p: &std::path::Path) -> Result<(), String> {
        static TEMP_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let raw = serde_json::to_string_pretty(self)
            .map_err(|error| format!("serialize failed: {error}"))?;
        let sequence = TEMP_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = p.with_extension(format!("json.{}.{sequence}.tmp", std::process::id()));
        std::fs::write(&tmp, &raw).map_err(|error| format!("write {tmp:?} failed: {error}"))?;
        std::fs::rename(&tmp, p).map_err(|error| {
            let _ = std::fs::remove_file(&tmp);
            format!("rename {tmp:?} -> {p:?} failed: {error}")
        })
    }

    fn lock_for(p: &std::path::Path) -> Result<std::fs::File, String> {
        let lock_path = p.with_extension("json.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|error| format!("open lock {lock_path:?} failed: {error}"))?;
        file.lock()
            .map_err(|error| format!("lock {lock_path:?} failed: {error}"))?;
        Ok(file)
    }

    fn ensure_parent(p: &std::path::Path) -> Result<(), String> {
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|error| format!("mkdir {dir:?} failed: {error}"))?;
        }
        Ok(())
    }

    pub fn load() -> Self {
        let p = path();
        let (config, migrated) = Self::load_unlocked(&p);
        if !migrated {
            return config;
        }
        // Migration is a read-modify-write too. Acquire the lock and re-read
        // so a concurrent update cannot be overwritten by the stale snapshot.
        let persisted = (|| -> Result<Self, String> {
            Self::ensure_parent(&p)?;
            let _lock = Self::lock_for(&p)?;
            let (latest, needs_persist) = Self::load_unlocked(&p);
            if needs_persist {
                latest.save_unlocked(&p)?;
            }
            Ok(latest)
        })();
        match persisted {
            Ok(config) => config,
            Err(error) => {
                log::warn!("gui_config: migration persistence failed: {error}");
                config
            }
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let p = path();
        Self::ensure_parent(&p)?;
        let _lock = Self::lock_for(&p)?;
        self.save_unlocked(&p)
    }

    /// Cross-process read-modify-write. GUI and tray share this file, so
    /// mutation callbacks must use this instead of loading a stale copy and
    /// calling `save`.
    pub fn update(mutator: impl FnOnce(&mut Self)) -> Result<Self, String> {
        let p = path();
        Self::ensure_parent(&p)?;
        let _lock = Self::lock_for(&p)?;
        let (mut config, _) = Self::load_unlocked(&p);
        mutator(&mut config);
        config.save_unlocked(&p)?;
        Ok(config)
    }
}

/// Validate the one portable writable fan-curve transport shared by config,
/// named presets, GUI, tray, and daemon requests.
pub fn valid_custom_fan_curve(levels: &[u8]) -> Option<[u8; 10]> {
    let array: [u8; 10] = levels.try_into().ok()?;
    (array.iter().all(|level| (1..=10).contains(level))
        && array.windows(2).all(|pair| pair[0] <= pair[1]))
    .then_some(array)
}

#[cfg(test)]
mod tests {
    use super::{GuiConfig, ProfileTarget};

    #[test]
    fn new_and_legacy_configs_default_to_daily_update_checks() {
        assert_eq!(
            GuiConfig::default().effective_update_interval_min(),
            24 * 60
        );

        let mut legacy: GuiConfig = serde_json::from_str(
            r#"{
                "language": "auto",
                "theme_preference": "auto",
                "font_scale": 1.0,
                "auto_update_check": true
            }"#,
        )
        .expect("deserialize config without interval");
        assert!(legacy.migrate());
        assert_eq!(legacy.effective_update_interval_min(), 24 * 60);

        let mut pre_release_choice: GuiConfig = serde_json::from_str(
            r#"{
                "language": "uk",
                "theme_preference": "auto",
                "font_scale": 1.0,
                "auto_update_check": true,
                "update_check_interval_min": 15
            }"#,
        )
        .expect("deserialize pre-release saved interval");
        assert!(pre_release_choice.migrate());
        assert_eq!(pre_release_choice.effective_update_interval_min(), 24 * 60);
        assert!(!pre_release_choice.migrate());
    }

    #[test]
    fn dashboard_refresh_uses_supported_intervals_only() {
        let mut config = GuiConfig::default();
        assert_eq!(config.effective_dashboard_refresh_interval_ms(), 2_000);
        for interval in super::DASHBOARD_REFRESH_INTERVALS_MS {
            config.dashboard_refresh_interval_ms = interval;
            assert_eq!(config.effective_dashboard_refresh_interval_ms(), interval);
        }
        config.dashboard_refresh_interval_ms = 17;
        assert_eq!(config.effective_dashboard_refresh_interval_ms(), 2_000);

        let legacy: GuiConfig = serde_json::from_str(r#"{"language":"uk"}"#)
            .expect("legacy config without dashboard interval");
        assert_eq!(legacy.effective_dashboard_refresh_interval_ms(), 2_000);
    }

    #[test]
    fn learned_capabilities_survive_serialization_and_legacy_configs() {
        let mut config = GuiConfig::default();
        assert_eq!(config.learned_capability("camera_power_write"), None);
        config.remember_capability("camera_power_write", false);
        let raw = serde_json::to_string(&config).unwrap();
        let loaded: GuiConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(loaded.learned_capability("camera_power_write"), Some(false));

        let legacy: GuiConfig = serde_json::from_str(r#"{"language":"uk"}"#).unwrap();
        assert_eq!(legacy.learned_capability("camera_power_write"), None);
    }

    #[test]
    fn saved_fan_curves_must_be_nondecreasing() {
        let mut config = GuiConfig::default();
        assert!(config.remember_verified_custom_fan_curve(&[1, 2, 2, 4, 5, 6, 7, 8, 9, 10]));
        assert_eq!(
            config.verified_custom_fan_curve(),
            Some([1, 2, 2, 4, 5, 6, 7, 8, 9, 10])
        );
        assert!(!config.remember_verified_custom_fan_curve(&[1, 2, 3, 4, 3, 6, 7, 8, 9, 10]));
    }

    #[test]
    fn legacy_automation_config_loads_without_presets() {
        let config: GuiConfig = serde_json::from_str(
            r#"{
                "profile_on_ac": "custom",
                "profile_on_battery": "low-power",
                "app_profile_rules": [
                    {"pattern":"steam","profile":"custom"}
                ]
            }"#,
        )
        .expect("legacy automation config");

        assert_eq!(
            config.profile_on_ac_target(),
            ProfileTarget::new("custom", "")
        );
        assert_eq!(
            config.profile_on_battery_target(),
            ProfileTarget::new("low-power", "")
        );
        assert_eq!(
            config.app_profile_rules[0].target(),
            ProfileTarget::new("custom", "")
        );
    }

    #[test]
    fn presets_are_discarded_for_non_custom_targets() {
        assert_eq!(
            ProfileTarget::new("balanced", "Gaming"),
            ProfileTarget::new("balanced", "")
        );
        assert_eq!(ProfileTarget::new("custom", "Gaming").preset, "Gaming");
    }
}
