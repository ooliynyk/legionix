//! All translatable UI strings, provided from Rust so switching language takes
//! effect immediately (the whole `UiText` struct is re-pushed to the window).

use legionix_core::i18n::Lang;

use crate::UiText;

/// Warning shown when no StatusNotifierItem host is running (no tray icon).
pub fn tray_warning(lang: Lang, gnome: bool) -> &'static str {
    match (lang, gnome) {
        (Lang::Uk, true) => "Системний трей не виявлено. Встановіть розширення GNOME «AppIndicator and KStatusNotifierItem Support», щоб бачити іконку в треї.",
        (Lang::En, true) => "No system tray detected. Install the GNOME “AppIndicator and KStatusNotifierItem Support” extension to get the tray icon.",
        (Lang::Uk, false) => "Системний трей не виявлено — іконка трею недоступна у цьому середовищі.",
        (Lang::En, false) => "No system tray detected — the tray icon is unavailable in this environment.",
    }
}

pub fn ui_text(lang: Lang) -> UiText {
    match lang {
        Lang::En => UiText {
            dashboard: "Dashboard".into(),
            performance: "Performance".into(),
            battery: "Battery".into(),
            system: "System".into(),
            settings: "Settings".into(),
            cpu: "CPU".into(),
            gpu: "GPU".into(),
            nvme: "NVMe".into(),
            fan1: "Fan 1".into(),
            fan2: "Fan 2".into(),
            power: "Power".into(),
            platform_profile: "Platform profile".into(),
            perf_hint: "Limits apply in the custom profile (AC power required); changes are applied with the button.".into(),
            apply_preset: "Apply preset".into(),
            apply_changes: "Apply changes".into(),
            charge: "Charge".into(),
            power_source: "Power source".into(),
            conservation: "Conservation mode".into(),
            conservation_desc: "Caps the charge (~80%) for mostly-plugged-in use to preserve battery health.".into(),
            language: "Language".into(),
            language_desc: "Interface language.".into(),
            automatic: "Automatic".into(),
            start_on_login: "Start on login".into(),
            start_desc: "Launch legionix automatically when you log in.".into(),
            about_desc: "Control Lenovo Legion laptops through the in-tree lenovo-wmi drivers.".into(),
            daemon_desc: "Daemon: dev.legionix (system D-Bus, polkit).".into(),
            fan_note: "Fan curve is intentionally unsupported — see README.".into(),
        },
        Lang::Uk => UiText {
            dashboard: "Огляд".into(),
            performance: "Продуктивність".into(),
            battery: "Батарея".into(),
            system: "Система".into(),
            settings: "Налаштування".into(),
            cpu: "ЦП".into(),
            gpu: "ГП".into(),
            nvme: "NVMe".into(),
            fan1: "Кулер 1".into(),
            fan2: "Кулер 2".into(),
            power: "Живлення".into(),
            platform_profile: "Профіль платформи".into(),
            perf_hint: "Ліміти діють у профілі custom (потрібна мережа); зміни застосовуються кнопкою.".into(),
            apply_preset: "Застосувати пресет".into(),
            apply_changes: "Застосувати зміни".into(),
            charge: "Заряд".into(),
            power_source: "Джерело живлення".into(),
            conservation: "Режим збереження".into(),
            conservation_desc: "Обмежує заряд (~80%) для роботи переважно від мережі, щоб зберегти батарею.".into(),
            language: "Мова".into(),
            language_desc: "Мова інтерфейсу.".into(),
            automatic: "Автоматично".into(),
            start_on_login: "Запуск при вході".into(),
            start_desc: "Запускати legionix автоматично при вході в систему.".into(),
            about_desc: "Керування ноутбуками Lenovo Legion через штатні драйвери lenovo-wmi.".into(),
            daemon_desc: "Демон: dev.legionix (системний D-Bus, polkit).".into(),
            fan_note: "Крива кулерів свідомо не підтримується — див. README.".into(),
        },
    }
}
