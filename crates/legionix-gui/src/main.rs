//! legionix-gui — desktop app (Slint window + StatusNotifierItem tray).
//! Reads state directly from sysfs; all writes go through legionixd (polkit).

mod app;
mod autostart;
mod gui_config;
mod i18n;
mod notify;
mod segdigits;
mod service;
mod single_instance;
mod strings;
mod theme;
mod tray;
mod update;

use std::rc::Rc;
use std::time::Duration;

use slint::Timer;

legionix_core::init!();
slint::include_modules!();

/// Whether a StatusNotifierItem host is present (KDE natively; GNOME only with
/// the AppIndicator extension). When absent, closing the window must quit —
/// otherwise it would vanish with no tray icon to bring it back.
fn has_tray_host() -> bool {
    use zbus::blocking::{Connection, fdo::DBusProxy};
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

    // Pick the default Slint backend first so `set_xdg_app_id` finds an
    // initialised platform (it stores into thread-local platform state).
    // Then set the Wayland xdg-toplevel app_id / X11 WM_CLASS so the
    // compositor can match our windows to
    // `/usr/share/applications/legionix-gui.desktop` and show our icon in
    // taskbar, alt-tab and dock. Must run BEFORE the first Window is built.
    slint::BackendSelector::new().select()?;
    if let Err(e) = slint::set_xdg_app_id("legionix-gui") {
        eprintln!("set_xdg_app_id failed: {e}");
    }

    let app = AppWindow::new()?;
    let state = app::AppState::new(app.as_weak());
    state.wire_callbacks(&app);
    notify::spawn_state_watcher(app.as_weak());
    state.refresh_all(&app);
    theme::init(&app);

    let timer = Rc::new(Timer::default());
    let restart_timer = {
        let timer = timer.clone();
        let weak = app.as_weak();
        Rc::new(move |interval_ms: u64| {
            let weak = weak.clone();
            timer.start(
                slint::TimerMode::Repeated,
                Duration::from_millis(interval_ms),
                move || {
                    if let Some(app) = weak.upgrade() {
                        service::refresh_sensors(&app);
                    }
                },
            );
        })
    };
    restart_timer(2000);
    {
        let restart = restart_timer.clone();
        let weak = app.as_weak();
        app.on_set_page_hint(move |page| {
            restart(if page == 0 { 1000 } else { 2000 });
            // Clear the stale "up to date" / update-available banner when
            // navigating away from Settings (page 4) so it doesn't linger
            // across tab switches.
            if page != 4
                && let Some(app) = weak.upgrade()
            {
                app.set_update_info_text("".into());
            }
        });
    }

    let daily_check_timer = std::rc::Rc::new(Timer::default());
    {
        let weak = app.as_weak();
        daily_check_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(24 * 3600),
            move || {
                if let Some(app) = weak.upgrade()
                    && crate::gui_config::GuiConfig::load().auto_update_check
                {
                    crate::app::run_update_check(app.as_weak(), false);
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
        app.set_tray_missing_gnome(is_gnome());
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
