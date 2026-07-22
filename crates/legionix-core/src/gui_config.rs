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
    /// When switching the platform profile to Custom, automatically re-apply
    /// the currently active preset. Firmware sometimes drops the tunables
    /// while a non-Custom profile is engaged; this restores them without
    /// requiring a manual Apply. Off by default because it triggers a
    /// polkit-authorised write on every profile change.
    #[serde(default)]
    pub auto_apply_preset_on_custom: bool,
    /// Last fan curve explicitly applied by the user and verified by the
    /// firmware. Passive telemetry never populates this: a stock curve from
    /// Balanced/Quiet must not become a custom override.
    #[serde(default)]
    pub verified_custom_fan_curve: Option<Vec<u8>>,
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

/// Bounds keep the update-check polite even if someone hand-edits gui.json.
pub const MIN_UPDATE_INTERVAL_MIN: i32 = 15;
pub const MAX_UPDATE_INTERVAL_MIN: i32 = 24 * 60;

fn default_update_interval_min() -> i32 {
    30
}

impl GuiConfig {
    pub fn effective_update_interval_min(&self) -> i32 {
        self.update_check_interval_min
            .clamp(MIN_UPDATE_INTERVAL_MIN, MAX_UPDATE_INTERVAL_MIN)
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
            auto_apply_preset_on_custom: false,
            verified_custom_fan_curve: None,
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
        array
            .iter()
            .all(|level| (1..=10).contains(level))
            .then_some(array)
    }

    /// Persist a curve only after daemon/HAL read-back has confirmed it.
    pub fn remember_verified_custom_fan_curve(&mut self, levels: &[u8]) -> bool {
        if levels.len() != 10 || !levels.iter().all(|level| (1..=10).contains(level)) {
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
        serde_json::from_str(&raw).unwrap_or_else(|e| {
            log::warn!("gui_config: parse {p:?} failed: {e}");
            Self::default()
        })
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
                // tray polls this file for `auto_apply_preset_on_custom`)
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
