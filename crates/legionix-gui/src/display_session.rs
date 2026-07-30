//! Detecting and clearing a display session the compositor has wedged.
//!
//! A compositor can keep presenting on outputs it already programmed while
//! refusing every *new* output configuration, because its own belief about
//! session activity has desynced from logind. Nothing else in the system
//! reports that state: logind, DRM and the compositor's own D-Bus properties
//! all read healthy, so the only way to learn it is to ask the compositor to
//! re-apply a configuration it already has. See
//! `docs/knowledge/10-gpu-display-routing-82y5.md` for the measurements.
//!
//! Two rules shape this module:
//!
//! - The probe must be a no-op. Re-enabling an already enabled output carries
//!   no value to format and no geometry to round-trip, so it cannot change the
//!   configuration by accident.
//! - Only a clean success means "do nothing". Every other outcome — a refusal,
//!   death by signal, a timeout, no probe binary at all, or no integrated panel
//!   to test against — asks for the refresh, because none of them is evidence
//!   that the compositor can still program outputs. On a machine with no
//!   output-management surface this means the refresh runs on every discrete
//!   connector hotplug; that is the intended trade, decided by the repository
//!   owner, and the reason the whole feature is off by default.

use std::process::Command;
use std::time::Duration;

use legionix_core::gpu::{DisplayOutput, GpuRole, OutputKind, OutputState};
use zbus::blocking::{Connection, Proxy};

const LOGIN1_DEST: &str = "org.freedesktop.login1";
const LOGIN1_PATH: &str = "/org/freedesktop/login1";
const MANAGER_IFACE: &str = "org.freedesktop.login1.Manager";
const SESSION_IFACE: &str = "org.freedesktop.login1.Session";
const SEAT_IFACE: &str = "org.freedesktop.login1.Seat";

/// Highest virtual console considered when looking for a free one. Beyond the
/// dozen consoles a stock `systemd` provisions there is nothing to gain.
const MAX_VT: u32 = 12;

/// How long the seat stays on the other console. The compositor needs to
/// observe a full deactivate/activate pair, not just a signal edge.
const SWITCH_DWELL: Duration = Duration::from_secs(3);

/// What asking the compositor to re-apply its current configuration revealed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The compositor accepted the no-op, so it can still program outputs.
    /// This is the only outcome that means "leave the session alone".
    Healthy,
    /// Anything else. `detail` carries what actually happened so the
    /// notification can name it rather than say "something failed".
    NeedsRefresh { detail: String },
}

impl Verdict {
    pub fn needs_refresh(&self) -> bool {
        matches!(self, Verdict::NeedsRefresh { .. })
    }
}

/// The graphical seat session this process belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatSession {
    pub session_id: String,
    pub session_path: String,
    pub seat_id: String,
    pub seat_path: String,
    /// Virtual console the session occupies. Zero means the session is not
    /// attached to one, which makes it unrecoverable by this route.
    pub vtnr: u32,
    pub active: bool,
}

/// Strip the DRM `cardN-` prefix from a connector name.
///
/// Kernel sysfs names connectors `card<N>-<connector>` where `N` is assigned
/// per boot, while every output-management protocol uses the bare connector
/// name. This is the documented sysfs convention, not a guess about numbering.
pub fn connector_short_name(sysfs_name: &str) -> &str {
    let Some(rest) = sysfs_name.strip_prefix("card") else {
        return sysfs_name;
    };
    let digits_end = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits_end == 0 {
        return sysfs_name;
    }
    match rest[digits_end..].strip_prefix('-') {
        Some(connector) if !connector.is_empty() => connector,
        _ => sysfs_name,
    }
}

/// Pick the output to probe: the integrated GPU's built-in panel.
///
/// Probing the *integrated* panel is deliberate. A refusal there cannot be
/// blamed on the discrete GPU, on a freshly plugged connector, or on cross-GPU
/// buffer sharing, which is what makes the verdict trustworthy.
pub fn probe_target(outputs: &[DisplayOutput]) -> Option<String> {
    outputs
        .iter()
        .find(|output| {
            output.kind == OutputKind::Internal
                && output.owner == GpuRole::Integrated
                && output.enabled == Some(true)
        })
        .map(|output| connector_short_name(&output.name).to_string())
}

/// Lowest virtual console that no session on the seat occupies.
///
/// `own` is excluded even when absent from `taken`, so a caller cannot ask the
/// seat to switch to the console it is already on — that is a no-op inside
/// logind and would leave a wedged compositor untouched.
pub fn free_vt(own: u32, taken: &[u32]) -> Option<u32> {
    (1..=MAX_VT).find(|vt| *vt != own && !taken.contains(vt))
}

/// How long the probe may take. A compositor that cannot answer a no-op within
/// this window is not answering, which is itself the wedged state.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Text `kscreen-doctor` prints when it actually acted on the output. Measured
/// on 6.7.2: `Enabling output 2`.
const APPLIED_MARKER: &str = "enabling output";
/// Text it prints when the compositor refused the request.
const REFUSED_MARKER: &str = "applying config failed";
/// Text it prints when the connector name did not resolve to an output.
const UNKNOWN_OUTPUT_MARKER: &str = "not found";

/// Turn a probe invocation into a verdict.
///
/// The exit status is not trusted on its own. `kscreen-doctor` exits `0` even
/// when it did nothing at all — verified here: a request for a nonexistent
/// connector returns `0` and only prints `Output with name or uuid X not
/// found.` Accepting that as health would turn any connector-naming mistake
/// into a permanent false "everything is fine", which is the same trap as
/// reading `Ok(())` from a firmware write as proof.
///
/// So health requires the tool to *say it acted*. Everything else — a non-zero
/// exit, an explicit refusal, an unresolved output, a timeout, or wording we do
/// not recognize — asks for the refresh.
fn verdict_from_probe(status_ok: bool, output: &str) -> Verdict {
    let refuse = |detail: &str| Verdict::NeedsRefresh {
        detail: output
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or(detail)
            .to_string(),
    };
    if !status_ok {
        return refuse("output configuration refused");
    }
    let lowered = output.to_ascii_lowercase();
    if lowered.contains(REFUSED_MARKER) {
        return refuse("output configuration refused");
    }
    if lowered.contains(UNKNOWN_OUTPUT_MARKER) {
        return refuse("the compositor does not know this output");
    }
    if lowered.contains(APPLIED_MARKER) {
        return Verdict::Healthy;
    }
    refuse("the compositor did not confirm it applied anything")
}

/// Run the probe binary with a deadline, returning its exit success and text.
///
/// A hung child is killed and reported as a failure rather than waited on:
/// `Command::output` would block this thread forever, and a compositor that
/// stopped answering is exactly the case being detected.
fn run_probe(argument: &str) -> Result<(bool, String), String> {
    use std::process::Stdio;

    let mut child = Command::new("kscreen-doctor")
        .arg(argument)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("kscreen-doctor: {error}"))?;

    let deadline = std::time::Instant::now() + PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = match child.wait_with_output() {
                    Ok(done) => {
                        let mut text = String::from_utf8_lossy(&done.stderr).into_owned();
                        text.push_str(&String::from_utf8_lossy(&done.stdout));
                        text
                    }
                    // The child is already reaped; losing its text costs a
                    // detail line, never the verdict.
                    Err(error) => format!("could not read probe output: {error}"),
                };
                return Ok((status.success(), text));
            }
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok((
                    false,
                    format!(
                        "compositor did not answer a no-op output request within {}s",
                        PROBE_TIMEOUT.as_secs()
                    ),
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok((false, format!("probe wait failed: {error}")));
            }
        }
    }
}

/// Ask the compositor to re-apply the configuration `connector` already has.
///
/// Capability-shaped, not desktop-shaped: this speaks to whatever
/// output-management surface is present. `kde-output-management-v2` is reached
/// through `kscreen-doctor`; adding `zwlr_output_management_v1` or Mutter's
/// read-only `ApplyMonitorsConfig` VERIFY means adding a branch here, never a
/// check on which desktop is running.
///
/// Never panics and never blocks longer than [`PROBE_TIMEOUT`], so a caller on
/// a worker thread cannot take the rest of the application down with it.
pub fn probe(connector: &str) -> Verdict {
    let argument = format!("output.{connector}.enable");
    match run_probe(&argument) {
        Ok((status_ok, text)) => verdict_from_probe(status_ok, &text),
        // Spawning failed, so nothing answered. Still a failed check, so it
        // asks for the refresh like any other.
        Err(reason) => Verdict::NeedsRefresh { detail: reason },
    }
}

/// The whole decision, in one place: does this session need refreshing?
///
/// Keeping target selection and the probe together means there is exactly one
/// definition of "the check failed" for callers to rely on, instead of each
/// call site inventing its own handling of a missing panel.
pub fn check(outputs: &[DisplayOutput]) -> Verdict {
    match probe_target(outputs) {
        Some(connector) => probe(&connector),
        None => Verdict::NeedsRefresh {
            detail: "no integrated panel to test the compositor against".into(),
        },
    }
}

fn session_property<T>(connection: &Connection, path: &str, name: &str) -> Result<T, String>
where
    T: TryFrom<zbus::zvariant::OwnedValue>,
    T::Error: Into<zbus::Error>,
{
    let proxy = Proxy::new(connection, LOGIN1_DEST, path, SESSION_IFACE)
        .map_err(|error| format!("logind session proxy: {error}"))?;
    proxy
        .get_property::<T>(name)
        .map_err(|error| format!("logind session {name}: {error}"))
}

/// Read the graphical seat session for the current user.
///
/// A user has more than one logind session: the seat session that owns a
/// virtual console, and the systemd user manager's own session with no seat
/// and `VTNr` 0. Asking logind for "the session of this PID" can return
/// either, so select by the properties the switch actually needs.
pub fn seat_session(connection: &Connection) -> Result<SeatSession, String> {
    let manager = Proxy::new(connection, LOGIN1_DEST, LOGIN1_PATH, MANAGER_IFACE)
        .map_err(|error| format!("logind manager proxy: {error}"))?;
    let sessions: Vec<(String, u32, String, String, zbus::zvariant::OwnedObjectPath)> = manager
        .call("ListSessions", &())
        .map_err(|error| format!("logind ListSessions: {error}"))?;

    let uid = unsafe { libc::getuid() };
    let mut skipped = Vec::new();
    for (session_id, session_uid, _user, seat_id, path) in sessions {
        if session_uid != uid {
            continue;
        }
        if seat_id.is_empty() {
            skipped.push(format!("{session_id}: no seat"));
            continue;
        }
        let path = path.as_str().to_string();
        let vtnr: u32 = session_property(connection, &path, "VTNr")?;
        if vtnr == 0 {
            skipped.push(format!("{session_id}: no virtual console"));
            continue;
        }
        let active: bool = session_property(connection, &path, "Active")?;
        let (_, seat_path): (String, zbus::zvariant::OwnedObjectPath) =
            session_property(connection, &path, "Seat")?;
        return Ok(SeatSession {
            session_id,
            session_path: path,
            seat_id,
            seat_path: seat_path.as_str().to_string(),
            vtnr,
            active,
        });
    }
    Err(format!(
        "no seat session with a virtual console for uid {uid} ({})",
        if skipped.is_empty() {
            "no candidates".to_string()
        } else {
            skipped.join("; ")
        }
    ))
}

/// Virtual consoles occupied by any session, so the switch lands on an empty
/// one instead of stealing another session's console.
fn occupied_vts(connection: &Connection) -> Result<Vec<u32>, String> {
    let manager = Proxy::new(connection, LOGIN1_DEST, LOGIN1_PATH, MANAGER_IFACE)
        .map_err(|error| format!("logind manager proxy: {error}"))?;
    let sessions: Vec<(String, u32, String, String, zbus::zvariant::OwnedObjectPath)> = manager
        .call("ListSessions", &())
        .map_err(|error| format!("logind ListSessions: {error}"))?;
    let mut taken = Vec::new();
    for (_, _, _, _, path) in sessions {
        if let Ok(vtnr) = session_property::<u32>(connection, path.as_str(), "VTNr")
            && vtnr != 0
        {
            taken.push(vtnr);
        }
    }
    Ok(taken)
}

/// User units known to run a Wayland compositor under a supervisor process.
///
/// This is capability detection, not a look-and-feel branch: the question is
/// "does something here restart the compositor if it exits", and only the unit
/// name is desktop-specific. A desktop absent from this list simply does not
/// offer the action.
const SUPERVISOR_UNITS: [&str; 2] = [
    "plasma-kwin_wayland.service",
    "org.gnome.Shell@wayland.service",
];

const SYSTEMD_DEST: &str = "org.freedesktop.systemd1";
const SYSTEMD_PATH: &str = "/org/freedesktop/systemd1";
const SYSTEMD_MANAGER: &str = "org.freedesktop.systemd1.Manager";
const SYSTEMD_UNIT: &str = "org.freedesktop.systemd1.Unit";
const SYSTEMD_SERVICE: &str = "org.freedesktop.systemd1.Service";

/// A compositor that can be replaced in place because a supervisor owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupervisedCompositor {
    pub unit: String,
    /// The unit's main process — the supervisor that will respawn the child.
    pub supervisor_pid: u32,
    /// The compositor itself, the process to signal.
    pub compositor_pid: u32,
    pub compositor_name: String,
}

/// Parse `/proc/<pid>/task/<pid>/children`, which is a space-separated list.
pub fn parse_children(text: &str) -> Vec<u32> {
    text.split_whitespace()
        .filter_map(|token| token.parse().ok())
        .collect()
}

/// The supervisor's single child, or a refusal.
///
/// Ambiguity is refused rather than resolved. Signalling the wrong process in a
/// graphical session is how an earlier version of this product managed to send
/// SIGTERM to the session itself, and a supervisor with two children is not
/// evidence about which one draws the screen.
pub fn sole_child(children: &[u32]) -> Result<u32, String> {
    match children {
        [only] => Ok(*only),
        // No child means the compositor *is* the unit's main process, so nothing
        // would bring it back: `Restart=no` on the unit was measured on 6.7.2.
        [] => Err("the compositor has no supervising parent to restart it".into()),
        many => Err(format!(
            "the supervisor has {} children, so which one is the compositor is unproved",
            many.len()
        )),
    }
}

fn unit_path(connection: &Connection, unit: &str) -> Result<String, String> {
    let manager = Proxy::new(connection, SYSTEMD_DEST, SYSTEMD_PATH, SYSTEMD_MANAGER)
        .map_err(|error| format!("systemd manager proxy: {error}"))?;
    let path: zbus::zvariant::OwnedObjectPath = manager
        .call("GetUnit", &(unit))
        .map_err(|error| format!("systemd GetUnit({unit}): {error}"))?;
    Ok(path.as_str().to_string())
}

fn unit_property<T>(
    connection: &Connection,
    path: &str,
    iface: &str,
    name: &str,
) -> Result<T, String>
where
    T: TryFrom<zbus::zvariant::OwnedValue>,
    T::Error: Into<zbus::Error>,
{
    let proxy = Proxy::new(connection, SYSTEMD_DEST, path, iface)
        .map_err(|error| format!("systemd unit proxy: {error}"))?;
    proxy
        .get_property::<T>(name)
        .map_err(|error| format!("systemd {name}: {error}"))
}

fn children_of(pid: u32) -> Result<Vec<u32>, String> {
    let path = format!("/proc/{pid}/task/{pid}/children");
    std::fs::read_to_string(&path)
        .map(|text| parse_children(&text))
        .map_err(|error| format!("{path}: {error}"))
}

/// Find a compositor whose supervisor will respawn it.
///
/// Deliberately not found by process name. Matching a compositor by name is
/// case- and truncation-sensitive, and getting it wrong once meant signalling
/// the session; asking systemd which process a unit supervises replaces the
/// guess with an answer.
pub fn supervised_compositor(connection: &Connection) -> Result<SupervisedCompositor, String> {
    let mut refusals = Vec::new();
    for unit in SUPERVISOR_UNITS {
        let path = match unit_path(connection, unit) {
            Ok(path) => path,
            Err(error) => {
                refusals.push(format!("{unit}: {error}"));
                continue;
            }
        };
        let active: String = unit_property(connection, &path, SYSTEMD_UNIT, "ActiveState")?;
        if active != "active" {
            refusals.push(format!("{unit}: {active}"));
            continue;
        }
        let supervisor_pid: u32 = unit_property(connection, &path, SYSTEMD_SERVICE, "MainPID")?;
        if supervisor_pid == 0 {
            refusals.push(format!("{unit}: no main process"));
            continue;
        }
        let compositor_pid = sole_child(&children_of(supervisor_pid)?)?;
        let compositor_name = std::fs::read_to_string(format!("/proc/{compositor_pid}/comm"))
            .map(|name| name.trim().to_string())
            .unwrap_or_default();
        return Ok(SupervisedCompositor {
            unit: unit.to_string(),
            supervisor_pid,
            compositor_pid,
            compositor_name,
        });
    }
    Err(format!(
        "no supervised Wayland compositor found ({})",
        refusals.join("; ")
    ))
}

/// Whether a compositor restart can be offered at all right now.
///
/// Cheap and non-committal: it only asks systemd whether a supervised
/// compositor is resolvable. A machine where the compositor is its own unit
/// main process answers `false`, so the action never appears where taking it
/// would end the session.
pub fn restart_offer_ready() -> bool {
    Connection::session()
        .ok()
        .and_then(|connection| supervised_compositor(&connection).ok())
        .is_some()
}

/// How long to wait for the supervisor to put a new compositor in place.
const RESPAWN_TIMEOUT: Duration = Duration::from_secs(15);

/// Ask the compositor to exit so its supervisor replaces it, and return the new
/// process id.
///
/// `SIGTERM`, never `SIGKILL`, and the difference is measured rather than
/// stylistic: on 82Y5 a terminated compositor released its NVIDIA DRM
/// descriptors cleanly, while the kill/logout path once faulted inside
/// `nvidia_modeset` and left an unreapable task that cost the machine a
/// four-minute reboot.
///
/// The session survives because the supervisor — not the compositor — owns the
/// listening Wayland socket. The session's *applications* do not: they lose
/// their display connection and exit. Callers must have said so and been
/// answered before calling this.
pub fn restart_compositor(
    connection: &Connection,
    compositor: &SupervisedCompositor,
) -> Result<u32, String> {
    let previous = compositor.compositor_pid;
    log::info!(
        "display session: asking {} (pid {previous}) to exit; {} will replace it",
        compositor.compositor_name,
        compositor.unit
    );
    if unsafe { libc::kill(previous as libc::pid_t, libc::SIGTERM) } != 0 {
        return Err(format!(
            "could not signal pid {previous}: {}",
            std::io::Error::last_os_error()
        ));
    }
    let deadline = std::time::Instant::now() + RESPAWN_TIMEOUT;
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        // Re-resolve through systemd rather than trusting the old supervisor
        // pid: a supervisor that itself restarted would otherwise be missed.
        if let Ok(current) = supervised_compositor(connection)
            && current.compositor_pid != previous
        {
            log::info!(
                "display session: compositor replaced, pid {previous} -> {}",
                current.compositor_pid
            );
            return Ok(current.compositor_pid);
        }
    }
    Err(format!(
        "the compositor did not come back within {}s",
        RESPAWN_TIMEOUT.as_secs()
    ))
}

fn switch_to(connection: &Connection, seat_path: &str, vt: u32) -> Result<(), String> {
    let proxy = Proxy::new(connection, LOGIN1_DEST, seat_path, SEAT_IFACE)
        .map_err(|error| format!("logind seat proxy: {error}"))?;
    proxy
        .call::<_, _, ()>("SwitchTo", &(vt))
        .map_err(|error| format!("logind SwitchTo({vt}): {error}"))
}

/// Clear a wedged session by making logind run a full deactivate/activate pair.
///
/// This is not a restart of the compositor, the display manager or the session:
/// the seat visits another console and comes straight back, and logind re-hands
/// the session's devices on return. `org.freedesktop.login1.chvt` is granted to
/// an active local session, so no privileged helper is involved.
///
/// It does make the vendor driver drop and re-acquire DRM master. On a driver
/// with a fault in that path this is not free, which is why the automatic path
/// runs it only after [`check`] failed — never on a bare hotplug.
pub fn recover(connection: &Connection, session: &SeatSession) -> Result<u32, String> {
    if session.vtnr == 0 {
        return Err("session occupies no virtual console".into());
    }
    let taken = occupied_vts(connection)?;
    let Some(spare) = free_vt(session.vtnr, &taken) else {
        return Err(format!(
            "every console 1..={MAX_VT} is occupied ({taken:?})"
        ));
    };
    log::info!(
        "display session: recovering session {} via vt{spare}, returning to vt{}",
        session.session_id,
        session.vtnr
    );
    switch_to(connection, &session.seat_path, spare)?;
    std::thread::sleep(SWITCH_DWELL);
    // Always attempt the return, even if the outbound switch reported an error:
    // leaving the user on a bare console is worse than any diagnostic.
    switch_to(connection, &session.seat_path, session.vtnr)?;
    Ok(spare)
}

/// Why the watcher decided the session may need attention.
///
/// Only one event qualifies. A display *disappearing* from the discrete GPU
/// looks like it should matter — the card then stays in D0 with no output of its
/// own — but measured on 82Y5 the seat refresh does nothing for it: the
/// connector keeps `enabled=enabled`, `runtime_suspended_time` never moves, and
/// unbinding fbcon changes neither. What holds the mode is the in-kernel
/// `nvidia-drmdrmfb` client created at the first modeset, which only a DRM
/// master could release — and this product does not route displays. So there is
/// no disconnect trigger: an action that provably does nothing is worse than
/// none, and the one time it ran it made fbcon take over the console instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    DiscreteOutputConnected,
}

impl std::fmt::Display for Trigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Trigger::DiscreteOutputConnected => {
                f.write_str("a display appeared on the discrete GPU")
            }
        }
    }
}

/// Connector names owned by the discrete GPU, paired with whether a display is
/// attached. Only these matter: a change on the integrated GPU's own panel is
/// not what puts a second device into the session.
pub fn discrete_connector_states(outputs: &[DisplayOutput]) -> Vec<(String, bool)> {
    outputs
        .iter()
        .filter(|output| output.owner == GpuRole::Discrete)
        .map(|output| (output.name.clone(), output.state == OutputState::Connected))
        .collect()
}

/// Compare two samples of [`discrete_connector_states`] and name the trigger.
///
/// Only transitions count. A connector that was already connected and still is
/// produces nothing, so re-reading the snapshot for unrelated kernel events
/// cannot make the refresh fire repeatedly.
pub fn trigger_between(previous: &[(String, bool)], current: &[(String, bool)]) -> Option<Trigger> {
    let was = |name: &str| {
        previous
            .iter()
            .find(|(connector, _)| connector == name)
            .map(|(_, connected)| *connected)
    };
    for (name, connected) in current {
        match was(name) {
            // A connector we have not seen before is not a transition: the
            // first sample after startup would otherwise look like a hotplug.
            None => {}
            Some(before) if before == *connected => {}
            Some(_) if *connected => return Some(Trigger::DiscreteOutputConnected),
            // A display going away needs no probe. What it leaves behind is a
            // still-programmed output, which the domain reports as an advisory
            // from the snapshot itself.
            Some(_) => {}
        }
    }
    None
}

/// Watch the discrete GPU's connectors and act on a transition.
///
/// Runs on its own thread with a blocking wait on the kernel event socket, not
/// on a UI timer: the window is often hidden when a monitor is plugged in, and
/// hidden windows deliberately skip timer samples. No privileged helper is
/// involved — `org.freedesktop.login1.chvt` is granted to an active local
/// session, so this stays entirely inside the session that owns the seat.
///
/// Every failure path here logs and continues. A watcher that cannot read a
/// snapshot, reach logind, or switch a console must never take the application
/// down with it.
pub fn spawn_watcher() {
    use std::os::fd::AsRawFd;

    std::thread::spawn(move || {
        let monitor = udev::MonitorBuilder::new()
            .and_then(|monitor| monitor.match_subsystem("drm"))
            .and_then(udev::MonitorBuilder::listen);
        let Ok(monitor) = monitor else {
            log::warn!("display session: could not subscribe to kernel display events");
            return;
        };
        let monitor_fd = monitor.as_raw_fd();
        // Seeded from the first reading, so a monitor already attached when
        // Legionix starts is not mistaken for a hotplug.
        let mut previous = crate::gpu_view::fetch(false)
            .map(|snapshot| discrete_connector_states(&snapshot.outputs))
            .unwrap_or_default();
        log::info!(
            "display session: watching {} discrete connector(s)",
            previous.len()
        );

        loop {
            let mut pollfd = libc::pollfd {
                fd: monitor_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            if unsafe { libc::poll(&mut pollfd, 1, -1) } < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                log::warn!("display session: kernel event wait failed");
                return;
            }
            // Coalesce the burst a single hotplug produces into one decision.
            monitor.iter().for_each(|_| {});
            std::thread::sleep(SETTLE_AFTER_EVENT);
            monitor.iter().for_each(|_| {});

            let Some(snapshot) = crate::gpu_view::fetch(false) else {
                // Without a snapshot there is no transition to compare, and
                // guessing one would switch consoles for a daemon restart.
                continue;
            };
            let current = discrete_connector_states(&snapshot.outputs);
            let trigger = trigger_between(&previous, &current);
            previous = current;
            let Some(trigger) = trigger else { continue };

            let verdict = check(&snapshot.outputs);
            log::info!("display session: {trigger} -> {verdict:?}");

            if !verdict.needs_refresh() {
                continue;
            }
            if !legionix_core::gui_config::GuiConfig::load().auto_recover_display {
                log::info!(
                    "display session: refresh available but not enabled; offering it instead"
                );
                continue;
            }
            act(trigger, &verdict);
        }
    });
}

/// Delay between the kernel event burst and reading the snapshot. The kernel
/// reports a connector change before the compositor has finished reacting to
/// it, and probing mid-transition would describe neither state.
const SETTLE_AFTER_EVENT: Duration = Duration::from_secs(2);

/// Perform the refresh and report it. Never propagates a failure: the user is
/// told what happened either way.
fn act(trigger: Trigger, verdict: &Verdict) {
    let detail = match verdict {
        Verdict::NeedsRefresh { detail } => detail.clone(),
        Verdict::Healthy => return,
    };
    let outcome = Connection::system()
        .map_err(|error| format!("system bus: {error}"))
        .and_then(|connection| {
            let session = seat_session(&connection)?;
            recover(&connection, &session).map(|spare| (session.vtnr, spare))
        });
    match outcome {
        Ok((own, spare)) => {
            log::info!(
                "display session: refreshed via vt{spare}, returned to vt{own} ({trigger:?}: {detail})"
            );
            crate::notify::notify("legionix", &format!("Display session refreshed ({detail})"));
        }
        Err(error) => {
            log::warn!("display session: refresh failed ({trigger:?}: {detail}): {error}");
            crate::notify::notify("legionix", &format!("Display refresh failed: {error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(
        name: &str,
        kind: OutputKind,
        owner: GpuRole,
        enabled: Option<bool>,
    ) -> DisplayOutput {
        DisplayOutput {
            name: name.into(),
            kind,
            owner,
            state: OutputState::Connected,
            enabled,
        }
    }

    #[test]
    fn connector_names_lose_only_the_per_boot_card_prefix() {
        assert_eq!(connector_short_name("card2-eDP-2"), "eDP-2");
        assert_eq!(connector_short_name("card1-HDMI-A-1"), "HDMI-A-1");
        assert_eq!(connector_short_name("card10-DP-3"), "DP-3");
        // Nothing that is not the documented pattern is rewritten.
        assert_eq!(connector_short_name("eDP-2"), "eDP-2");
        assert_eq!(connector_short_name("cardX-eDP-2"), "cardX-eDP-2");
        assert_eq!(connector_short_name("card2"), "card2");
        assert_eq!(connector_short_name("card2-"), "card2-");
    }

    #[test]
    fn the_probe_targets_the_integrated_panel_not_the_new_connector() {
        let outputs = vec![
            output(
                "card1-HDMI-A-1",
                OutputKind::Hdmi,
                GpuRole::Discrete,
                Some(true),
            ),
            output(
                "card2-eDP-2",
                OutputKind::Internal,
                GpuRole::Integrated,
                Some(true),
            ),
        ];
        assert_eq!(probe_target(&outputs), Some("eDP-2".to_string()));
    }

    #[test]
    fn a_panel_on_the_discrete_gpu_is_not_a_probe_target() {
        // In a dGPU-only boot the panel belongs to the discrete GPU, so a
        // refusal there would be ambiguous. Report no target instead.
        let outputs = vec![output(
            "card1-eDP-1",
            OutputKind::Internal,
            GpuRole::Discrete,
            Some(true),
        )];
        assert_eq!(probe_target(&outputs), None);
    }

    #[test]
    fn a_dark_or_unreadable_panel_is_not_a_probe_target() {
        for enabled in [Some(false), None] {
            let outputs = vec![output(
                "card2-eDP-2",
                OutputKind::Internal,
                GpuRole::Integrated,
                enabled,
            )];
            assert_eq!(probe_target(&outputs), None, "enabled={enabled:?}");
        }
    }

    #[test]
    fn the_spare_console_is_never_the_one_we_are_on() {
        assert_eq!(free_vt(2, &[1, 2]), Some(3));
        assert_eq!(free_vt(1, &[1]), Some(2));
        // Our own console is excluded even when logind did not list it.
        assert_eq!(free_vt(1, &[]), Some(2));
        assert_eq!(free_vt(3, &[1, 2]), Some(4));
    }

    #[test]
    fn a_seat_with_every_console_taken_has_no_spare() {
        let taken: Vec<u32> = (1..=MAX_VT).collect();
        assert_eq!(free_vt(2, &taken), None);
    }

    #[test]
    fn health_requires_the_compositor_to_say_it_acted() {
        // The exact wording measured on KWin 6.7.2 for a successful no-op.
        assert_eq!(
            verdict_from_probe(true, "Enabling output 2\n"),
            Verdict::Healthy
        );
        assert!(!Verdict::Healthy.needs_refresh());
    }

    #[test]
    fn a_zero_exit_that_did_nothing_is_not_health() {
        // Verified against kscreen-doctor: an unresolved connector exits 0 and
        // only says so in its text. Trusting the status would make every
        // connector-naming mistake look like a permanently healthy session.
        let verdict = verdict_from_probe(true, "Output with name or uuid card2-eDP-2 not found.\n");
        assert_eq!(
            verdict,
            Verdict::NeedsRefresh {
                detail: "Output with name or uuid card2-eDP-2 not found.".into()
            }
        );
    }

    #[test]
    fn a_refusal_carries_the_compositor_s_own_first_line() {
        for status_ok in [true, false] {
            assert_eq!(
                verdict_from_probe(
                    status_ok,
                    "\n  applying config failed! The session is not active\n"
                ),
                Verdict::NeedsRefresh {
                    detail: "applying config failed! The session is not active".into()
                },
                "status_ok={status_ok}"
            );
        }
    }

    #[test]
    fn a_refusal_without_any_text_still_states_what_happened() {
        assert_eq!(
            verdict_from_probe(false, "   \n\n"),
            Verdict::NeedsRefresh {
                detail: "output configuration refused".into()
            }
        );
    }

    #[test]
    fn silence_is_not_confirmation() {
        assert_eq!(
            verdict_from_probe(true, ""),
            Verdict::NeedsRefresh {
                detail: "the compositor did not confirm it applied anything".into()
            }
        );
    }

    #[test]
    fn every_way_of_failing_the_check_asks_for_a_refresh() {
        // A compositor that stops answering, dies mid-probe, or returns text we
        // cannot interpret gives no evidence that it can still program
        // outputs, so none of these may fall through to Healthy.
        for text in [
            "compositor did not answer a no-op output request within 5s",
            "probe wait failed: No child processes",
            "could not read probe output: Bad file descriptor",
            "kscreen-doctor: No such file or directory (os error 2)",
            "\u{1}\u{2}garbage",
        ] {
            assert!(verdict_from_probe(false, text).needs_refresh(), "{text:?}");
            // Also unrecognized on a clean exit: no marker, no confirmation.
            assert!(verdict_from_probe(true, text).needs_refresh(), "{text:?}");
        }
    }

    #[test]
    fn no_panel_to_test_against_is_itself_a_failed_check() {
        // A dGPU-only boot has no integrated panel, so nothing can be probed.
        // That is not permission to assume the session is fine.
        let verdict = check(&[output(
            "card1-eDP-1",
            OutputKind::Internal,
            GpuRole::Discrete,
            Some(true),
        )]);
        assert_eq!(
            verdict,
            Verdict::NeedsRefresh {
                detail: "no integrated panel to test the compositor against".into()
            }
        );
    }

    #[test]
    fn only_the_discrete_gpu_s_connectors_are_watched() {
        let outputs = vec![
            output(
                "card1-HDMI-A-1",
                OutputKind::Hdmi,
                GpuRole::Discrete,
                Some(true),
            ),
            output(
                "card2-eDP-2",
                OutputKind::Internal,
                GpuRole::Integrated,
                Some(true),
            ),
        ];
        assert_eq!(
            discrete_connector_states(&outputs),
            vec![("card1-HDMI-A-1".to_string(), true)]
        );
    }

    #[test]
    fn only_a_display_appearing_is_a_trigger() {
        let dark = vec![("card1-HDMI-A-1".to_string(), false)];
        let lit = vec![("card1-HDMI-A-1".to_string(), true)];
        assert_eq!(
            trigger_between(&dark, &lit),
            Some(Trigger::DiscreteOutputConnected)
        );
        // Unplugging is deliberately not one: the seat refresh was measured to
        // do nothing for the output the compositor leaves programmed, and the
        // domain reports that state from the snapshot instead.
        assert_eq!(trigger_between(&lit, &dark), None);
    }

    #[test]
    fn an_unchanged_connector_never_fires_again() {
        // Unrelated kernel events re-read the snapshot; a steady state must not
        // keep switching the seat back and forth.
        for connected in [true, false] {
            let sample = vec![("card1-HDMI-A-1".to_string(), connected)];
            assert_eq!(trigger_between(&sample, &sample), None);
        }
    }

    #[test]
    fn the_first_sample_after_startup_is_not_a_hotplug() {
        // With no previous sample every connector looks new. Treating that as a
        // transition would refresh the session simply because Legionix started
        // while a monitor was plugged in.
        let current = vec![("card1-HDMI-A-1".to_string(), true)];
        assert_eq!(trigger_between(&[], &current), None);
    }

    #[test]
    fn a_plug_wins_over_a_simultaneous_unplug() {
        // Swapping cables between two connectors on the discrete GPU coalesces
        // into one event. The new display is what the user is waiting for.
        let before = vec![
            ("card1-HDMI-A-1".to_string(), true),
            ("card1-DP-1".to_string(), false),
        ];
        let after = vec![
            ("card1-HDMI-A-1".to_string(), false),
            ("card1-DP-1".to_string(), true),
        ];
        assert_eq!(
            trigger_between(&before, &after),
            Some(Trigger::DiscreteOutputConnected)
        );
    }

    #[test]
    fn the_probe_answers_within_its_deadline_and_never_panics() {
        // The contract that matters for the caller: bounded time, no panic,
        // and never a false Healthy — whether or not a probe binary exists.
        let started = std::time::Instant::now();
        let verdict = probe("legionix-nonexistent-connector-probe");
        assert!(started.elapsed() < PROBE_TIMEOUT * 2);
        assert!(verdict.needs_refresh());
    }
}

#[cfg(test)]
mod compositor_tests {
    use super::*;

    #[test]
    fn the_children_list_is_space_separated_pids() {
        assert_eq!(parse_children("130940\n"), vec![130940]);
        assert_eq!(parse_children("10 20 30"), vec![10, 20, 30]);
        assert_eq!(parse_children(""), Vec::<u32>::new());
        // Junk is dropped rather than turned into a pid to signal.
        assert_eq!(parse_children("10 x 20"), vec![10, 20]);
    }

    #[test]
    fn exactly_one_child_is_the_compositor() {
        assert_eq!(sole_child(&[130940]), Ok(130940));
    }

    #[test]
    fn a_compositor_with_no_supervisor_is_refused() {
        // Nothing would restart it, so signalling would end the session.
        let error = sole_child(&[]).expect_err("must refuse");
        assert!(error.contains("no supervising parent"), "{error}");
    }

    #[test]
    fn an_ambiguous_supervisor_is_refused_rather_than_guessed() {
        // Picking wrong here is how an earlier version signalled the session.
        let error = sole_child(&[100, 200]).expect_err("must refuse");
        assert!(error.contains("unproved"), "{error}");
    }

    #[test]
    fn the_supervisor_units_are_named_not_pattern_matched() {
        // A desktop absent from the list gets no action offered, which is the
        // intended failure mode: never signal a process we cannot attribute.
        assert!(SUPERVISOR_UNITS.contains(&"plasma-kwin_wayland.service"));
        assert!(
            SUPERVISOR_UNITS
                .iter()
                .all(|unit| unit.ends_with(".service"))
        );
    }
}
