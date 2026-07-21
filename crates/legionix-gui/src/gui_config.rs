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
    /// When switching the platform profile to Custom, automatically re-apply
    /// the currently active preset. Firmware sometimes drops the tunables
    /// while a non-Custom profile is engaged; this restores them without
    /// requiring a manual Apply. Off by default because it triggers a
    /// polkit-authorised write on every profile change.
    #[serde(default)]
    pub auto_apply_preset_on_custom: bool,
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

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            language: default_language(),
            theme_preference: default_theme(),
            font_scale: default_font_scale(),
            auto_update_check: default_auto_update(),
            auto_apply_preset_on_custom: false,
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

impl GuiConfig {
    pub fn load() -> Self {
        std::fs::read_to_string(path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(raw) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, raw);
        }
    }
}
