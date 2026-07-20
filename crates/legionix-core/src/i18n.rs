//! Locale for translated strings served by the crate's YAML bundles.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Uk,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Uk => "uk",
        }
    }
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

/// Update the global rust-i18n locale so bare `t!(key)` calls resolve there.
pub fn set(lang: Lang) {
    rust_i18n::set_locale(lang.code());
}
