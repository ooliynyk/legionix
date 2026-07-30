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
    /// Stable tray artwork identifier. Existing "digits" and "dial" values
    /// remain valid; unknown or retired values fall back to the temperature
    /// dial at the read site.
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
    /// Last profile explicitly selected through the Legionix GUI or tray and
    /// confirmed by daemon read-back. Passive firmware observations never
    /// populate this intent.
    #[serde(default)]
    pub last_manual_profile: String,
    /// Exact Custom preset confirmed with `last_manual_profile`. Non-Custom
    /// targets always normalize this to empty.
    #[serde(default)]
    pub last_manual_preset: String,
    /// Linux boot in which the persisted manual target was last confirmed or
    /// its one-shot restore was attempted. This prevents tray restarts and
    /// external Fn+Q changes from becoming a continuous enforcement loop.
    #[serde(default)]
    pub last_profile_restore_boot_id: String,
    /// Whether to clear a wedged display session without asking.
    ///
    /// Off by default because the recovery briefly switches the seat to another
    /// virtual console and back, which makes the vendor driver drop and
    /// re-acquire DRM master. It never runs on a guess: the compositor is asked
    /// to re-apply a configuration it already has, and only a refusal — the one
    /// state no kernel, DRM or logind surface reports — triggers it.
    #[serde(default)]
    pub auto_recover_display: bool,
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
    DEFAULT_TRAY_ICON_STYLE.to_string()
}

pub const DEFAULT_TRAY_ICON_STYLE: &str = "dial";

/// Stable persisted values in the same order used by the GUI selector.
///
/// Persist the stable string, never the index. Explicitly retired artwork is
/// removed from this visible list and resolves through the default fallback.
pub const TRAY_ICON_STYLE_VALUES: [&str; 4] = ["dial", "digits", "cyberdeck", "industrial-stencil"];

/// Resolve a persisted value for UI selection. Hand-edited unknown and
/// explicitly retired strings degrade to the temperature dial.
pub fn tray_icon_style_index(value: &str) -> usize {
    TRAY_ICON_STYLE_VALUES
        .iter()
        .position(|candidate| *candidate == value)
        .unwrap_or_else(|| {
            TRAY_ICON_STYLE_VALUES
                .iter()
                .position(|candidate| *candidate == DEFAULT_TRAY_ICON_STYLE)
                .expect("default tray icon style belongs to the visible inventory")
        })
}

/// Resolve a UI selection for persistence. Out-of-range indices degrade to
/// the temperature dial, matching config parsing in the tray.
pub fn tray_icon_style_value(index: usize) -> &'static str {
    TRAY_ICON_STYLE_VALUES
        .get(index)
        .copied()
        .unwrap_or(DEFAULT_TRAY_ICON_STYLE)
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
        let mut changed = false;
        if self.update_interval_revision < CURRENT_UPDATE_INTERVAL_REVISION {
            self.update_check_interval_min = default_update_interval_min();
            self.update_interval_revision = CURRENT_UPDATE_INTERVAL_REVISION;
            changed = true;
        }
        if !TRAY_ICON_STYLE_VALUES.contains(&self.tray_icon_style.as_str()) {
            self.tray_icon_style = default_tray_icon_style();
            changed = true;
        }
        changed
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
            last_manual_profile: String::new(),
            last_manual_preset: String::new(),
            last_profile_restore_boot_id: String::new(),
            auto_recover_display: false,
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

    pub fn last_manual_profile_target(&self) -> ProfileTarget {
        ProfileTarget::new(
            self.last_manual_profile.clone(),
            self.last_manual_preset.clone(),
        )
    }

    /// Persist only a caller-confirmed Legionix action. Marking the current
    /// boot at the same time means a later tray restart in this session does
    /// not reinterpret an external profile change as startup drift.
    pub fn remember_manual_profile_target(&mut self, target: &ProfileTarget, boot_id: &str) {
        let target = ProfileTarget::new(target.profile.clone(), target.preset.clone());
        self.last_manual_profile = target.profile;
        self.last_manual_preset = target.preset;
        self.last_profile_restore_boot_id = boot_id.to_owned();
    }

    pub fn mark_profile_restore_attempted(&mut self, boot_id: &str) {
        self.last_profile_restore_boot_id = boot_id.to_owned();
    }

    pub fn profile_restore_target_for_boot(&self, boot_id: &str) -> Option<ProfileTarget> {
        let target = self.last_manual_profile_target();
        (target.is_enabled() && self.last_profile_restore_boot_id != boot_id).then_some(target)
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
        Self::update_at(&p, mutator)
    }

    fn update_at(p: &std::path::Path, mutator: impl FnOnce(&mut Self)) -> Result<Self, String> {
        Self::ensure_parent(&p)?;
        let _lock = Self::lock_for(&p)?;
        let (mut config, _) = Self::load_unlocked(&p);
        mutator(&mut config);
        config.save_unlocked(&p)?;
        Ok(config)
    }
}

pub fn persist_manual_profile_target(target: &ProfileTarget) -> Result<(), String> {
    let boot_id = current_boot_id().unwrap_or_default();
    GuiConfig::update(|config| config.remember_manual_profile_target(target, &boot_id)).map(|_| ())
}

pub fn persist_profile_restore_attempt(boot_id: &str) -> Result<(), String> {
    GuiConfig::update(|config| config.mark_profile_restore_attempted(boot_id)).map(|_| ())
}

/// Stable identity of the running Linux boot. Callers treat absence as
/// "process-local once" and never use it as permission for repeated writes.
pub fn current_boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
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
    use super::{
        DEFAULT_TRAY_ICON_STYLE, GuiConfig, ProfileTarget, TRAY_ICON_STYLE_VALUES,
        tray_icon_style_index, tray_icon_style_value,
    };

    #[test]
    fn tray_icon_style_values_round_trip_without_silent_fallback() {
        for (index, value) in TRAY_ICON_STYLE_VALUES.into_iter().enumerate() {
            assert_eq!(tray_icon_style_index(value), index);
            assert_eq!(tray_icon_style_value(index), value);
        }
        assert_eq!(tray_icon_style_index("hand-edited-unknown"), 0);
        assert_eq!(tray_icon_style_index("mecha-crest"), 0);
        assert_eq!(tray_icon_style_index("soulshot-crystal"), 0);
        assert_eq!(tray_icon_style_index("brasswork"), 0);
        assert_eq!(tray_icon_style_index("zone-detector"), 0);
        assert_eq!(tray_icon_style_index("reactor-hex"), 0);
        assert_eq!(tray_icon_style_index("clockwork-chronometer"), 0);
        assert_eq!(tray_icon_style_index("overheated-tux"), 0);
        assert_eq!(tray_icon_style_value(usize::MAX), DEFAULT_TRAY_ICON_STYLE);
        assert_eq!(GuiConfig::default().tray_icon_style, "dial");
        let missing: GuiConfig =
            serde_json::from_str("{}").expect("config without tray artwork field");
        assert_eq!(missing.tray_icon_style, "dial");

        let legacy: GuiConfig =
            serde_json::from_str(r#"{"tray_icon_style":"dial"}"#).expect("legacy dial config");
        assert_eq!(legacy.tray_icon_style, "dial");
        assert_eq!(tray_icon_style_index(&legacy.tray_icon_style), 0);

        let mut retired: GuiConfig = serde_json::from_str(
            r#"{"tray_icon_style":"mecha-crest","update_interval_revision":1}"#,
        )
        .expect("retired tray artwork config");
        assert!(retired.migrate());
        assert_eq!(retired.tray_icon_style, "dial");
        assert!(!retired.migrate());
    }

    #[test]
    fn tray_icon_style_survives_unrelated_atomic_updates() {
        let unique = format!(
            "legionix-gui-config-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("test clock after Unix epoch")
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        let path = dir.join("gui.json");

        GuiConfig::update_at(&path, |config| {
            config.language = "uk".to_string();
            config.tray_icon_style = "industrial-stencil".to_string();
        })
        .expect("persist tray style");
        GuiConfig::update_at(&path, |config| {
            config.dashboard_refresh_interval_ms = 5_000;
        })
        .expect("persist an unrelated preference");

        let (loaded, migrated) = GuiConfig::load_unlocked(&path);
        assert!(!migrated);
        assert_eq!(loaded.language, "uk");
        assert_eq!(loaded.tray_icon_style, "industrial-stencil");
        assert_eq!(loaded.dashboard_refresh_interval_ms, 5_000);

        std::fs::remove_file(&path).expect("remove test config");
        std::fs::remove_file(path.with_extension("json.lock")).expect("remove test lock");
        std::fs::remove_dir(&dir).expect("remove empty test directory");
    }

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

    #[test]
    fn confirmed_manual_profile_intent_is_boot_scoped_and_normalized() {
        let mut config = GuiConfig::default();
        config.remember_manual_profile_target(
            &ProfileTarget::new("balanced", "must-be-discarded"),
            "boot-a",
        );

        assert_eq!(
            config.last_manual_profile_target(),
            ProfileTarget::new("balanced", "")
        );
        assert!(config.profile_restore_target_for_boot("boot-a").is_none());
        assert_eq!(
            config.profile_restore_target_for_boot("boot-b"),
            Some(ProfileTarget::new("balanced", ""))
        );

        config.remember_manual_profile_target(&ProfileTarget::new("custom", "Gaming"), "boot-b");
        assert_eq!(
            config.profile_restore_target_for_boot("boot-c"),
            Some(ProfileTarget::new("custom", "Gaming"))
        );
        config.mark_profile_restore_attempted("boot-c");
        assert!(config.profile_restore_target_for_boot("boot-c").is_none());
    }

    #[test]
    fn legacy_config_has_no_inferred_profile_restore_intent() {
        let config: GuiConfig = serde_json::from_str(r#"{"profile_on_ac":"performance"}"#).unwrap();
        assert!(!config.last_manual_profile_target().is_enabled());
        assert!(config.profile_restore_target_for_boot("boot-a").is_none());
    }
}
