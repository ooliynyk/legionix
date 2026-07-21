//! legionix-gui — desktop app (Slint window + StatusNotifierItem tray).
//! Reads state directly from sysfs; all writes go through legionixd (polkit).

mod app;
mod autostart;
mod background;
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

/// Structured logging with rotation.
///
/// Sink: `$XDG_STATE_HOME/legionix/legionix-gui.log` (falls back to
/// `~/.local/state/legionix/…`). Rotates when the file crosses 2 MiB, keeps
/// the last 5 archives, gzip-free (plain `.log` on disk). Same messages
/// also mirror to stderr so `journalctl --user _COMM=legionix-gui` and
/// `RUST_LOG=debug legionix-gui` still work.
fn init_logging() {
    use flexi_logger::{Cleanup, Criterion, Duplicate, FileSpec, Logger, Naming, WriteMode};

    let dir = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".local/state")
        })
        .join("legionix");

    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("legionix-gui: cannot create log dir {}: {e}", dir.display());
    }

    let spec = std::env::var("RUST_LOG").unwrap_or_else(|_| "info,zbus=warn,tracing=warn".into());
    let logger = Logger::try_with_str(&spec).and_then(|l| {
        l.log_to_file(
            FileSpec::default()
                .directory(&dir)
                .basename("legionix-gui")
                .suppress_timestamp(),
        )
        .rotate(
            Criterion::Size(2 * 1024 * 1024),
            Naming::NumbersDirect,
            Cleanup::KeepLogFiles(5),
        )
        .duplicate_to_stderr(Duplicate::Warn)
        .write_mode(WriteMode::Direct)
        .format(flexi_logger::detailed_format)
        .start()
    });
    match logger {
        Ok(_) => log::info!("logging to {}", dir.display()),
        Err(e) => eprintln!("legionix-gui: failed to init logger ({e}); falling back to stderr"),
    }
}

fn main() -> Result<(), slint::PlatformError> {
    // Structured logging via `log` + `env_logger`. Level default is `info`;
    // override with `RUST_LOG=debug legionix-gui` etc. Format includes the
    // module path so it's easy to find where a message came from.
    init_logging();

    let listener = single_instance::acquire();
    if listener.is_none() {
        log::info!("another instance is already running, exiting");
        return Ok(());
    }
    log::info!("legionix-gui v{} starting", env!("CARGO_PKG_VERSION"));

    // Pick the default Slint backend first so `set_xdg_app_id` finds an
    // initialised platform (it stores into thread-local platform state).
    // Then set the Wayland xdg-toplevel app_id / X11 WM_CLASS so the
    // compositor can match our windows to
    // `/usr/share/applications/legionix-gui.desktop` and show our icon in
    // taskbar, alt-tab and dock. Must run BEFORE the first Window is built.
    slint::BackendSelector::new().select()?;
    if let Err(e) = slint::set_xdg_app_id("legionix-gui") {
        log::warn!("set_xdg_app_id failed: {e}");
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

    let update_check_timer = Rc::new(Timer::default());
    let restart_update_timer = {
        let timer = update_check_timer.clone();
        let weak = app.as_weak();
        Rc::new(move |minutes: i32| {
            let weak = weak.clone();
            timer.start(
                slint::TimerMode::Repeated,
                Duration::from_secs((minutes as u64) * 60),
                move || {
                    if let Some(app) = weak.upgrade()
                        && crate::gui_config::GuiConfig::load().auto_update_check
                    {
                        crate::app::run_update_check(app.as_weak(), false);
                    }
                },
            );
        })
    };
    let cfg = crate::gui_config::GuiConfig::load();
    app.set_update_check_interval_min(cfg.effective_update_interval_min());
    restart_update_timer(cfg.effective_update_interval_min());
    {
        let restart = restart_update_timer.clone();
        app.on_set_update_check_interval(move |minutes| {
            let mut cfg = crate::gui_config::GuiConfig::load();
            cfg.update_check_interval_min = minutes;
            cfg.save();
            restart(cfg.effective_update_interval_min());
        });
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

    // xdg-desktop-portal is a cross-DE standard (GNOME's Background Apps,
    // KDE's portal, etc.); calling SetStatus is a no-op wherever the portal
    // isn't reachable, so it stays DE-agnostic.
    std::thread::spawn(|| background::advertise("legionix running"));
    let portal_background = background::available();
    // Keep the process alive on close if we're reachable from the panel:
    // either an SNI tray host (KDE, LXQt, Cinnamon, GNOME+extension) is
    // present, or the xdg background portal is available (GNOME 44+, KDE
    // Plasma 6+). Otherwise there's no way to bring us back, so quit.
    let hide_on_close = tray_host || portal_background;
    app.window().on_close_requested(move || {
        if hide_on_close {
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
