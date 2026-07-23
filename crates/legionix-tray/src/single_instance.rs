//! Single-instance guards for `legionix-tray`.
//!
//! The session D-Bus name is the authoritative guard: a StatusNotifierItem
//! is visible on that bus, so two processes using different `XDG_RUNTIME_DIR`
//! values must still not register two icons. The Unix socket is retained as a
//! fallback for sessions without a usable D-Bus connection.

use std::os::unix::net::UnixListener;
use std::path::PathBuf;

/// Private, stable ownership name used only to serialize Legionix tray
/// instances. It deliberately is not an SNI name: ksni owns the latter.
pub const SESSION_BUS_NAME: &str = "dev.legionix.Tray";

/// Claim the session-wide tray guard.
///
/// Keeping the returned connection alive retains the name for the lifetime
/// of the tray. `Ok(None)` means another Legionix tray is already alive on
/// this session bus; callers should exit without attempting SNI registration.
pub fn acquire_session_bus_name() -> Result<Option<zbus::blocking::Connection>, zbus::Error> {
    let connection = zbus::blocking::Connection::session()?;
    // `Connection::request_name()` is deliberately *not* used here. In
    // zbus 5 its default bitflags include AllowReplacement and
    // ReplaceExisting, which lets a second tray briefly steal this guard.
    // A singleton must only claim an unowned name and must never queue or
    // replace the existing owner, including across nested runtimes.
    match connection.request_name_with_flags(
        SESSION_BUS_NAME,
        zbus::fdo::RequestNameFlags::DoNotQueue.into(),
    ) {
        Ok(
            zbus::fdo::RequestNameReply::PrimaryOwner | zbus::fdo::RequestNameReply::AlreadyOwner,
        ) => Ok(Some(connection)),
        Ok(zbus::fdo::RequestNameReply::Exists | zbus::fdo::RequestNameReply::InQueue)
        | Err(zbus::Error::NameTaken) => Ok(None),
        Err(error) => Err(error),
    }
}

fn socket_path() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("legionix-tray.sock")
}

/// Return `Some(listener)` when we're the sole tray for this session, or
/// `None` when another instance is already alive.
///
/// The listener is intentionally never `.accept()`ed — we just hold it
/// bound for the lifetime of the process. On our exit the kernel closes
/// the fd (which unlinks the bind but not the file); the next launch
/// probes with `connect()` first, so a stale socket file is fine — no
/// live listener means we're free to reclaim it.
pub fn acquire() -> Option<UnixListener> {
    let path = socket_path();
    if std::os::unix::net::UnixStream::connect(&path).is_ok() {
        return None; // live listener already there
    }
    let _ = std::fs::remove_file(&path);
    UnixListener::bind(&path).ok()
}
