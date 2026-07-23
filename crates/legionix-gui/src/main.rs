//! legionix-gui — desktop app (Slint window + StatusNotifierItem tray).
//! Reads state directly from sysfs; all writes go through legionixd (polkit).

mod app;
mod autostart;
mod background;
mod i18n;
mod notify;
mod service;
mod single_instance;
mod strings;
mod theme;
mod update;

use std::rc::Rc;
use std::time::Duration;

use slint::Timer;

legionix_core::init!();
slint::include_modules!();

/// True when legionix-tray owns an SNI icon on the session bus. Requires
/// both an SNI host (KDE natively, GNOME with AppIndicator extension, etc.)
/// AND legionix-tray running. We probe the standard StatusNotifierWatcher
/// bus name — if it's absent the panel wouldn't show our icon anyway.
fn tray_daemon_running() -> bool {
    use zbus::blocking::{Connection, fdo::DBusProxy};
    (|| -> zbus::Result<bool> {
        let conn = Connection::session()?;
        let dbus = DBusProxy::new(&conn)?;
        Ok(dbus.name_has_owner("org.kde.StatusNotifierWatcher".try_into()?)?)
    })()
    .unwrap_or(false)
}

/// True when the tray process owns its session-wide guard. This is separate
/// from the StatusNotifierWatcher: the watcher is the panel host, whereas
/// this name tells us that *our* tray already exists even if it was launched
/// from a different runtime directory.
fn tray_singleton_running() -> bool {
    use zbus::blocking::{Connection, fdo::DBusProxy};
    (|| -> zbus::Result<bool> {
        let conn = Connection::session()?;
        let dbus = DBusProxy::new(&conn)?;
        Ok(dbus.name_has_owner(legionix_tray_bus_name().try_into()?)?)
    })()
    .unwrap_or(false)
}

// Kept here rather than importing the tray crate (which is a binary crate).
const fn legionix_tray_bus_name() -> &'static str {
    "dev.legionix.Tray"
}

fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .map(|d| d.to_uppercase().contains("GNOME"))
        .unwrap_or(false)
}

/// Spawn `legionix-tray` if it's not already running under this user. The
/// tray is a separate process (autostart via /etc/xdg/autostart on login);
/// launching the GUI cold before a re-login is the other common entry
/// point, so we bootstrap the tray here too.
///
/// Path resolution: an explicitly supplied companion binary wins (used by
/// the E2E launcher after building the matching debug tray); otherwise prefer
/// a `legionix-tray` binary next to the current executable (out-of-tree
/// installs), then fall back to PATH for /usr/local/bin/, /usr/bin/, or
/// whatever the packaging chose.
fn ensure_tray_running() {
    if tray_singleton_running() {
        log::debug!("legionix-tray already owns the session D-Bus guard");
        return;
    }

    let bin = std::env::var_os("LEGIONIX_TRAY_BIN")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("legionix-tray")))
                .filter(|p| p.is_file())
        })
        .map(|p| p.into_os_string())
        .unwrap_or_else(|| "legionix-tray".into());
    // Always spawn — the tray's own single-instance socket guard exits
    // the duplicate cleanly if another is already alive. This avoids a
    // race after in-app updates where `pgrep` briefly sees the old
    // (dying) tray and we skip the respawn, leaving the user with none.
    // `setsid --fork` gives the new tray a fresh session AND detaches
    // it via a mid-fork so the GUI dying (SIGHUP / process-group signal)
    // never reaches the tray.
    for attempt in 1..=4 {
        match std::process::Command::new("setsid")
            .args(["--fork", "--"])
            .arg(&bin)
            .spawn()
        {
            Ok(_) => log::info!(
                "spawned {} via setsid --fork (attempt {attempt})",
                bin.to_string_lossy()
            ),
            Err(e) => log::warn!("spawn {} (attempt {attempt}): {e}", bin.to_string_lossy()),
        }
        std::thread::sleep(Duration::from_millis(180));
        if tray_singleton_running() {
            return;
        }
    }
    log::error!("tray did not claim its session singleton after restart attempts");
}

/// Structured logging with rotation.
///
/// Sink: `$XDG_STATE_HOME/legionix/legionix*.log` (falls back to
/// `~/.local/state/legionix/…`). System-side WMI and firmware outcomes live
/// separately in `/var/log/legionix/legionixd*.log`. Rotates at 2 MiB and
/// keeps five archives; warnings also mirror to the user journal.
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
                .basename("legionix")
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
    legionix_core::diagnostics::log_startup_inventory("legionix-gui");
    log::info!("legionix-gui v{} starting", env!("CARGO_PKG_VERSION"));

    // Winit picks Wayland whenever WAYLAND_DISPLAY is set, but that env
    // var can survive a Wayland → X11 fallback login (SDDM doesn't clean
    // it), which then crashes us at BackendSelector::select() with
    // "Could not find wayland compositor". Probe the socket first — if
    // nothing answers, drop the stale value so winit takes the X11 path.
    if let Ok(display) = std::env::var("WAYLAND_DISPLAY")
        && !display.is_empty()
    {
        let sock = if display.starts_with('/') {
            std::path::PathBuf::from(&display)
        } else {
            std::path::PathBuf::from(
                std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into()),
            )
            .join(&display)
        };
        if std::os::unix::net::UnixStream::connect(&sock).is_err() {
            log::info!(
                "WAYLAND_DISPLAY={display} but socket {sock:?} is dead — unsetting so winit uses X11"
            );
            // SAFETY: single-threaded here (main hasn't started worker
            // threads yet), so remove_var is race-free.
            unsafe { std::env::remove_var("WAYLAND_DISPLAY") };
        }
    }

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
            if interval_ms == 0 {
                // 0 = "stop polling entirely" — Performance/System/Settings
                // pages read attrs once on entry (via `load_attrs` in the
                // handler above) and don't need periodic sensor refreshes.
                timer.stop();
                return;
            }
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
    restart_timer(1000);
    {
        let restart = restart_timer.clone();
        let weak = app.as_weak();
        app.on_set_page_hint(move |page| {
            // Only pages that render live sensor scalars need polling:
            // Dashboard (0, tight) and Battery (2, relaxed). Others stop
            // the timer — no reason to redraw scalar strings under a
            // static Performance / System / Settings screen.
            restart(match page {
                0 => 1000,
                2 => 2000,
                _ => 0,
            });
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
                        && legionix_core::GuiConfig::load().auto_update_check
                    {
                        crate::app::run_update_check(app.as_weak(), false);
                    }
                },
            );
        })
    };
    let cfg = legionix_core::GuiConfig::load();
    app.set_update_check_interval_min(cfg.effective_update_interval_min());
    restart_update_timer(cfg.effective_update_interval_min());
    {
        let restart = restart_update_timer.clone();
        app.on_set_update_check_interval(move |minutes| {
            let mut cfg = legionix_core::GuiConfig::load();
            cfg.update_check_interval_min = minutes;
            cfg.save();
            restart(cfg.effective_update_interval_min());
        });
    }

    if let Some(listener) = listener {
        let show = state.show_window_fn();
        single_instance::serve(listener, show);
    }

    // Tray runs as its own process. Autostart usually fires on login, but
    // when the GUI is launched cold (fresh install, no re-login yet) we
    // ensure the tray is up so the user has a persistent panel entry
    // without extra manual steps.
    ensure_tray_running();
    let tray_available = tray_daemon_running();
    app.set_tray_available(tray_available);
    if !tray_available {
        app.set_tray_warning(strings::tray_warning(i18n::effective_lang(), is_gnome()).into());
        app.set_tray_missing_gnome(is_gnome());
    }

    // Advertise via xdg-desktop-portal (DE-agnostic, cross-DE — GNOME +
    // KDE Plasma 6+ portals) so the app is discoverable from panel Quick
    // Settings even when no tray daemon is running.
    std::thread::spawn(|| background::advertise("legionix running"));

    // Close always quits — tray daemon (if any) keeps the app reachable
    // from the panel; if nothing does, the user simply relaunches from
    // the app menu. No hidden zombie process holding Slint in RAM.
    app.window().on_close_requested(|| {
        let _ = slint::quit_event_loop();
        slint::CloseRequestResponse::KeepWindowShown
    });

    app.show()?;
    slint::run_event_loop_until_quit()
}
