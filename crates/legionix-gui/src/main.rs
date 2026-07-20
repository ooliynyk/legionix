//! legionix-gui — desktop app (Slint window + StatusNotifierItem tray).
//! Reads state directly from sysfs; all writes go through legionixd (polkit).

mod app;
mod autostart;
mod gui_config;
mod i18n;
mod segdigits;
mod service;
mod single_instance;
mod strings;
mod theme;
mod tray;

use std::time::Duration;

use slint::Timer;

legionix_core::init!();
slint::include_modules!();

/// Whether a StatusNotifierItem host is present (KDE natively; GNOME only with
/// the AppIndicator extension). When absent, closing the window must quit —
/// otherwise it would vanish with no tray icon to bring it back.
fn has_tray_host() -> bool {
    use zbus::blocking::{fdo::DBusProxy, Connection};
    (|| -> zbus::Result<bool> {
        let conn = Connection::session()?;
        let dbus = DBusProxy::new(&conn)?;
        Ok(dbus.name_has_owner("org.kde.StatusNotifierWatcher".try_into()?)?)
    })()
    .unwrap_or(false)
}

fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|d| d.to_uppercase().contains("GNOME"))
        .unwrap_or(false)
}

fn main() -> Result<(), slint::PlatformError> {
    let listener = single_instance::acquire();
    if listener.is_none() {
        return Ok(());
    }

    let app = AppWindow::new()?;
    let state = app::AppState::new(app.as_weak());
    state.wire_callbacks(&app);
    state.refresh_all(&app);
    theme::init(&app);

    let timer = Timer::default();
    {
        let weak = app.as_weak();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(2),
            move || {
                if let Some(app) = weak.upgrade() {
                    service::refresh_sensors(&app);
                }
            },
        );
    }

    tray::spawn(state.show_window_fn(), Box::new(quit));
    if let Some(listener) = listener {
        let show = state.show_window_fn();
        single_instance::serve(listener, show);
    }

    let tray_host = has_tray_host();
    app.set_tray_available(tray_host);
    if !tray_host {
        app.set_tray_warning(strings::tray_warning(i18n::effective_lang(), is_gnome()).into());
    }
    app.window().on_close_requested(move || {
        if tray_host {
            slint::CloseRequestResponse::HideWindow
        } else {
            let _ = slint::quit_event_loop();
            slint::CloseRequestResponse::KeepWindowShown
        }
    });

    app.show()?;
    slint::run_event_loop_until_quit()
}

fn quit() {
    let _ = slint::invoke_from_event_loop(|| {
        let _ = slint::quit_event_loop();
    });
}
