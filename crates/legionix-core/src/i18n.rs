//! Locale detection shared by the CLI and GUI. Kept tiny on purpose: the UI's
//! static strings are translated by Slint's gettext support, this only drives
//! the dynamic, data-derived labels.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Uk,
}

/// Language from the environment locale (`LC_ALL` / `LC_MESSAGES` / `LANG`).
pub fn detect() -> Lang {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            if val.to_ascii_lowercase().starts_with("uk") {
                return Lang::Uk;
            }
            if !val.is_empty() {
                break;
            }
        }
    }
    Lang::En
}
