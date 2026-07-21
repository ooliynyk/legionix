//! Translated UI strings built via rust-i18n. `ui_text(lang)` is re-run whenever
//! the language changes so the whole struct is re-pushed to the window.

use legionix_core::i18n::Lang;
use legionix_core::t;
use slint::SharedString;

use crate::UiText;

fn s(key: impl AsRef<str>, lang: Lang) -> SharedString {
    t!(key.as_ref(), locale = lang.code()).as_ref().into()
}

/// Warning shown when no StatusNotifierItem host is running (no tray icon).
pub fn tray_warning(lang: Lang, gnome: bool) -> String {
    let key = if gnome {
        "tray.no_host_gnome"
    } else {
        "tray.no_host_generic"
    };
    t!(key, locale = lang.code()).into_owned()
}

pub fn ui_text(lang: Lang) -> UiText {
    UiText {
        dashboard: s("nav.dashboard", lang),
        performance: s("nav.performance", lang),
        battery: s("nav.battery", lang),
        system: s("nav.system", lang),
        settings: s("nav.settings", lang),
        cpu: s("card.cpu", lang),
        gpu: s("card.gpu", lang),
        nvme: s("card.nvme", lang),
        fan1: s("card.fan1", lang),
        fan2: s("card.fan2", lang),
        power: s("card.power", lang),
        platform_profile: s("card.platform_profile", lang),
        perf_hint: s("perf.hint", lang),
        apply_preset: s("perf.apply_preset", lang),
        apply_changes: s("perf.apply_changes", lang),
        charge: s("card.charge", lang),
        power_source: s("card.power_source", lang),
        conservation: s("battery.conservation", lang),
        conservation_desc: s("battery.conservation_desc", lang),
        rapid_charge: s("battery.rapid_charge", lang),
        rapid_charge_desc: s("battery.rapid_charge_desc", lang),
        language: s("settings.language", lang),
        language_desc: s("settings.language_desc", lang),
        automatic: s("settings.automatic", lang),
        start_on_login: s("settings.start_on_login", lang),
        start_desc: s("settings.start_desc", lang),
        about_desc: s("system.about_desc", lang),
        daemon_desc: s("system.daemon_desc", lang),
        fan_note: s("system.fan_note", lang),
        font_size: s("settings.font_size", lang),
        font_size_desc: s("settings.font_size_desc", lang),
        font_small: s("settings.font_small", lang),
        font_normal: s("settings.font_normal", lang),
        font_large: s("settings.font_large", lang),
        font_xl: s("settings.font_xl", lang),
        theme: s("settings.theme", lang),
        theme_desc: s("settings.theme_desc", lang),
        theme_auto: s("settings.theme_auto", lang),
        theme_dark: s("settings.theme_dark", lang),
        theme_light: s("settings.theme_light", lang),
        fn_lock: s("settings.fn_lock", lang),
        fn_lock_desc: s("settings.fn_lock_desc", lang),
        camera_privacy: s("settings.camera_privacy", lang),
        camera_privacy_desc: s("settings.camera_privacy_desc", lang),
        frequency: s("card.frequency", lang),
        utilization: s("card.utilization", lang), // TODO(C): wire utilization label on util cards
        power_w: s("card.power_w", lang),
        used: s("card.used", lang),
        total: s("card.total", lang),
        preset_conflict_title: s("preset.conflict_title", lang),
        preset_overwrite: s("preset.overwrite", lang),
        preset_rename: s("preset.rename", lang),
        preset_skip: s("preset.skip", lang),
        preset_export_all: s("preset.export_all", lang),
        preset_export_one: s("preset.export_one", lang),
        preset_import_file: s("preset.import_file", lang),
        preset_import_llt: s("preset.import_llt", lang),
        preset_delete: s("preset.delete", lang),
        updates: s("settings.updates", lang),
        updates_desc: s("settings.updates_desc", lang),
        auto_update: s("settings.auto_update", lang),
        check_now: s("settings.check_now", lang),
        update_none: s("settings.update_none", lang),
        apply_update: s("settings.apply_update", lang),
        tray_install_extension: s("tray.install_extension", lang),
    }
}
