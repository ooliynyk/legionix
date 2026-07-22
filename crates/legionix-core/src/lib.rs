//! legionix-core — sysfs access layer for Lenovo Legion laptops.
//!
//! Talks only to the in-tree `lenovo-wmi-*` kernel drivers (platform profiles,
//! firmware attributes) and standard hwmon/power_supply interfaces. It never
//! touches the EC directly and never writes the WMI fan table: on the APH8
//! generation that path hard-kills the machine (verified the hard way).

use std::borrow::Cow;

use rust_i18n::Backend;

rust_i18n::i18n!("locales");

#[cfg(feature = "client")]
pub mod client;
pub mod diagnostics;
pub mod error;
pub mod firmware;
pub mod gui_config;
pub mod i18n;
pub mod labels;
pub mod presets;
pub mod telemetry;

pub use gui_config::GuiConfig;

pub use error::{Error, Result};

pub use firmware::attributes;
pub use firmware::battery;
pub use firmware::compositor;
pub use firmware::gpu;
pub use firmware::ideapad;
pub use firmware::profile;
pub use firmware::wmi_bridge;
pub use presets::llt;
pub use presets::preset;
pub use telemetry::sensors;
pub use telemetry::system;

pub use rust_i18n::{set_locale, t};

/// Wraps the bundle embedded in this crate so binary crates can plug into the
/// same translations via [`init!`] instead of embedding the YAML again.
pub struct I18nBackend;

impl Backend for I18nBackend {
    fn available_locales(&self) -> Vec<Cow<'_, str>> {
        _RUST_I18N_BACKEND.available_locales()
    }

    fn translate(&self, locale: &str, key: &str) -> Option<Cow<'_, str>> {
        _RUST_I18N_BACKEND
            .translate(locale, key)
            .or_else(|| _RUST_I18N_BACKEND.translate("en", key))
    }

    fn messages_for_locale(&self, locale: &str) -> Option<Vec<(Cow<'_, str>, Cow<'_, str>)>> {
        _RUST_I18N_BACKEND.messages_for_locale(locale)
    }
}

/// Wires the calling crate's `t!` macro to legionix-core's shared bundle.
/// Call once at the root of every binary crate that uses `t!`.
#[macro_export]
macro_rules! init {
    () => {
        ::rust_i18n::i18n!(backend = $crate::I18nBackend);
    };
}
