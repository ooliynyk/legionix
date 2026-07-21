//! Language selection + push of translated strings into the window.

use legionix_core::i18n::{self as core_i18n, Lang};

use crate::gui_config::GuiConfig;
use crate::{AppWindow, strings};

/// Language honoring the user's override, falling back to the system locale.
/// Applies it globally so bare `t!(key)` calls resolve here without repeating
/// `locale = …` at every call site.
pub fn effective_lang() -> Lang {
    let lang = match GuiConfig::load().language.as_str() {
        "uk" => Lang::Uk,
        "en" => Lang::En,
        _ => core_i18n::detect(),
    };
    core_i18n::set(lang);
    lang
}

pub fn refresh_text(app: &AppWindow) {
    app.set_t(strings::ui_text(effective_lang()));
}
