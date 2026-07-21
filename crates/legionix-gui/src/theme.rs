//! xdg-desktop-portal color-scheme listener → Slint Theme.scheme.
//!
//! When user preference is "auto", we read the current color-scheme from
//! `org.freedesktop.portal.Settings` and reflect subsequent `SettingChanged`
//! signals. When preference is "dark" or "light", we fix the scheme and skip
//! the portal.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::{ComponentHandle, Weak};
use zbus::blocking::{Connection, Proxy};

use crate::gui_config::GuiConfig;
use crate::AppWindow;

/// Cancel flag for the currently active portal listener thread, if any.
static LISTENER_CANCEL: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

/// Current effective color scheme (0=dark, 1=light). Read from non-Slint
/// threads (e.g. the tray render loop) that need to render into the system
/// tray bg with correct contrast.
static CURRENT_SCHEME: AtomicI32 = AtomicI32::new(0);

pub fn current_scheme() -> i32 {
    CURRENT_SCHEME.load(Ordering::Relaxed)
}

fn set_scheme(app: &AppWindow, scheme: i32) {
    CURRENT_SCHEME.store(scheme, Ordering::Relaxed);
    app.set_theme_scheme(scheme);
}

const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

pub fn init(app: &AppWindow) {
    let cfg = GuiConfig::load();
    let scheme = match cfg.theme_preference.as_str() {
        "dark" => 0,
        "light" => 1,
        _ => portal_scheme_blocking().unwrap_or(0),
    };
    set_scheme(app, scheme);
    app.set_theme_index(match cfg.theme_preference.as_str() {
        "dark" => 1,
        "light" => 2,
        _ => 0,
    });
    if cfg.theme_preference == "auto" {
        arm_portal_listener(app.as_weak());
    }
}

pub fn apply_preference(app: &AppWindow, pref: &str) {
    let mut cfg = GuiConfig::load();
    cfg.theme_preference = pref.to_string();
    cfg.save();
    match pref {
        "dark" => set_scheme(app, 0),
        "light" => set_scheme(app, 1),
        _ => {
            if let Some(scheme) = portal_scheme_blocking() {
                set_scheme(app, scheme);
            }
            arm_portal_listener(app.as_weak());
        }
    }
}

/// Read the current `color-scheme` from xdg-desktop-portal, with a hard 500ms
/// timeout to keep startup snappy. Returns 0 for dark, 1 for light, None on
/// error/timeout/no-portal.
fn portal_scheme_blocking() -> Option<i32> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(portal_scheme_inner());
    });
    match rx.recv_timeout(Duration::from_millis(500)) {
        Ok(Some(s)) => Some(s),
        _ => None,
    }
}

fn portal_scheme_inner() -> Option<i32> {
    let conn = Connection::session().ok()?;
    let proxy = Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .ok()?;
    let variant: zbus::zvariant::OwnedValue = proxy.call("Read", &(NAMESPACE, KEY)).ok()?;
    map_color_scheme(&variant)
}

/// portal returns Variant<Variant<u32>>: 0=no-preference, 1=prefer-dark, 2=prefer-light.
/// Our internal scheme is 0=dark, 1=light. Map no-preference -> dark.
fn map_color_scheme(v: &zbus::zvariant::OwnedValue) -> Option<i32> {
    // Peel the outer Variant if present.
    let inner: zbus::zvariant::Value = v.try_clone().ok()?.into();
    let raw = match inner {
        zbus::zvariant::Value::Value(boxed) => *boxed,
        other => other,
    };
    let n: u32 = raw.try_into().ok()?;
    Some(match n {
        2 => 1, // prefer-light
        _ => 0, // prefer-dark or no-preference
    })
}

/// Cancel any existing listener thread and spawn a fresh one with a new cancel flag.
fn arm_portal_listener(weak: Weak<AppWindow>) {
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut guard = LISTENER_CANCEL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = guard.take() {
            old.store(true, Ordering::Relaxed);
        }
        *guard = Some(Arc::clone(&cancel));
    }
    spawn_portal_listener(weak, cancel);
}

fn spawn_portal_listener(weak: Weak<AppWindow>, cancel: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let Ok(conn) = Connection::session() else {
            return;
        };
        let Ok(proxy) = Proxy::new(
            &conn,
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
        ) else {
            return;
        };
        let iter = proxy.receive_signal("SettingChanged");
        let Ok(iter) = iter else { return };
        for signal in iter {
            // Exit at the next signal receipt if a newer listener has been armed.
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Ok((ns, key, value)): Result<(String, String, zbus::zvariant::OwnedValue), _> =
                signal.body().deserialize()
            else {
                continue;
            };
            if ns != NAMESPACE || key != KEY {
                continue;
            }
            let Some(scheme) = map_color_scheme(&value) else {
                continue;
            };
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(app) = weak.upgrade() {
                    // Only apply if preference is still "auto".
                    let pref = GuiConfig::load().theme_preference;
                    if pref == "auto" {
                        set_scheme(&app, scheme);
                    }
                }
            });
        }
    });
}
