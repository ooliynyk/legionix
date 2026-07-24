//! Small persisted GUI preferences (range offsets), separate from tunable
//! presets. Stored in `~/.config/legionix/gui.json`.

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
    /// Platform profile to apply when running on battery; "" disables.
    #[serde(default)]
    pub profile_on_battery: String,
    /// Process-triggered profile rules, first match wins. Evaluated by the
    /// tray against `/proc/*/comm` names (kernel-truncated to 15 chars, so
    /// patterns match case-insensitive substrings).
    #[serde(default)]
    pub app_profile_rules: Vec<AppProfileRule>,
}

/// One "when this app runs, use this profile" automation rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppProfileRule {
    pub pattern: String,
    pub profile: String,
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

const CURRENT_UPDATE_INTERVAL_REVISION: u8 = 1;

impl GuiConfig {
    pub fn effective_update_interval_min(&self) -> i32 {
        self.update_check_interval_min
            .clamp(MIN_UPDATE_INTERVAL_MIN, MAX_UPDATE_INTERVAL_MIN)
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
            update_interval_revision: CURRENT_UPDATE_INTERVAL_REVISION,
            verified_custom_fan_curve: None,
            tray_icon_style: default_tray_icon_style(),
            profile_on_ac: String::new(),
            profile_on_battery: String::new(),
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
    /// A valid 10-point firmware fan curve, if the user explicitly applied
    /// one before. Invalid hand-edited config is ignored safely.
    pub fn verified_custom_fan_curve(&self) -> Option<[u8; 10]> {
        let levels = self.verified_custom_fan_curve.as_ref()?;
        let array: [u8; 10] = levels.clone().try_into().ok()?;
        (array.iter().all(|level| (1..=10).contains(level))
            && array.windows(2).all(|pair| pair[0] <= pair[1]))
        .then_some(array)
    }

    /// Persist a curve only after daemon/HAL read-back has confirmed it.
    pub fn remember_verified_custom_fan_curve(&mut self, levels: &[u8]) -> bool {
        if levels.len() != 10
            || !levels.iter().all(|level| (1..=10).contains(level))
            || !levels.windows(2).all(|pair| pair[0] <= pair[1])
        {
            log::warn!("gui_config: refusing invalid fan curve: {levels:?}");
            return false;
        }
        self.verified_custom_fan_curve = Some(levels.to_vec());
        true
    }

    pub fn load() -> Self {
        let p = path();
        let raw = match std::fs::read_to_string(&p) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                log::warn!("gui_config: read {p:?} failed: {e}");
                return Self::default();
            }
        };
        let mut config = serde_json::from_str(&raw).unwrap_or_else(|e| {
            log::warn!("gui_config: parse {p:?} failed: {e}");
            Self::default()
        });
        if config.migrate() {
            config.save();
        }
        config
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            log::warn!("gui_config: mkdir {dir:?} failed: {e}");
        }
        match serde_json::to_string_pretty(self) {
            Ok(raw) => {
                // Atomic write: tmp file + rename. Concurrent readers (the
                // must not see a half-written blob.
                let tmp = p.with_extension("json.tmp");
                if let Err(e) = std::fs::write(&tmp, &raw) {
                    log::warn!("gui_config: write {tmp:?} failed: {e}");
                } else if let Err(e) = std::fs::rename(&tmp, &p) {
                    log::warn!("gui_config: rename {tmp:?} -> {p:?} failed: {e}");
                }
            }
            Err(e) => log::warn!("gui_config: serialize failed: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::GuiConfig;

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
    fn saved_fan_curves_must_be_nondecreasing() {
        let mut config = GuiConfig::default();
        assert!(config.remember_verified_custom_fan_curve(&[1, 2, 2, 4, 5, 6, 7, 8, 9, 10]));
        assert_eq!(
            config.verified_custom_fan_curve(),
            Some([1, 2, 2, 4, 5, 6, 7, 8, 9, 10])
        );
        assert!(!config.remember_verified_custom_fan_curve(&[1, 2, 3, 4, 3, 6, 7, 8, 9, 10]));
    }
}
