//! legionixd — system daemon exposing Legion controls on the system D-Bus.
//!
//! Service: `dev.legionix`, object `/dev/legionix`. Read methods are open;
//! hardware writes require `dev.legionix.manage`; caller-scoped dGPU process
//! control uses the separate `dev.legionix.terminate-dgpu-apps` polkit action.
//! Active local sessions are allowed by the shipped policy.

use zbus::fdo::DBusProxy;
use zbus::message::Header;
use zbus::{connection, fdo, interface};
use zbus_polkit::policykit1::{AuthorityProxy, CheckAuthorizationFlags, Subject};

use legionix_core::gpu::{
    ConsumerCaller, DgpuConsumerIdentity, DgpuConsumerInventory, DgpuHolderDetail,
};
use legionix_core::{attributes, preset, profile::ProfileInterface, profile_tuning, sensors};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const ACTION_ID: &str = "dev.legionix.manage";
const TERMINATE_DGPU_APPS_ACTION_ID: &str = "dev.legionix.terminate-dgpu-apps";
const TERMINATION_RESCAN_DELAY: Duration = Duration::from_millis(400);
const MAX_TERMINATION_TARGETS: usize = 128;

struct Service {
    authority: AuthorityProxy<'static>,
    dbus: DBusProxy<'static>,
    mutation_lock: Arc<Mutex<()>>,
    telemetry_cache: Arc<Mutex<TelemetryCache>>,
}

#[derive(Default)]
struct TelemetryCache {
    telemetry: Option<(Instant, sensors::Snapshot)>,
}

const TELEMETRY_CACHE_TTL: Duration = Duration::from_millis(500);

impl Service {
    async fn authorize(&self, header: &Header<'_>) -> fdo::Result<()> {
        self.authorize_action(header, ACTION_ID).await
    }

    async fn authorize_action(&self, header: &Header<'_>, action_id: &str) -> fdo::Result<()> {
        let subject = Subject::new_for_message_header(header)
            .map_err(|e| fdo::Error::AuthFailed(format!("bad caller: {e}")))?;
        let result = self
            .authority
            .check_authorization(
                &subject,
                action_id,
                &std::collections::HashMap::new(),
                CheckAuthorizationFlags::AllowUserInteraction.into(),
                "",
            )
            .await
            .map_err(|e| fdo::Error::AuthFailed(format!("polkit unavailable: {e}")))?;
        if result.is_authorized {
            Ok(())
        } else {
            Err(fdo::Error::AccessDenied("not authorized".into()))
        }
    }

    async fn caller(&self, header: &Header<'_>) -> fdo::Result<ConsumerCaller> {
        let sender = header
            .sender()
            .cloned()
            .ok_or_else(|| fdo::Error::AccessDenied("caller has no unique bus name".into()))?;
        let uid = self
            .dbus
            .get_connection_unix_user(sender.clone().into())
            .await
            .map_err(|error| {
                fdo::Error::AccessDenied(format!("cannot resolve caller user: {error}"))
            })?;
        let pid = self
            .dbus
            .get_connection_unix_process_id(sender.into())
            .await
            .map_err(|error| {
                fdo::Error::AccessDenied(format!("cannot resolve caller process: {error}"))
            })?;
        Ok(ConsumerCaller { uid, pid })
    }

    fn lock_mutations(&self) -> fdo::Result<MutexGuard<'_, ()>> {
        self.mutation_lock
            .lock()
            .map_err(|_| fdo::Error::Failed("hardware mutation lock poisoned".into()))
    }

    fn cached_telemetry(&self) -> Option<sensors::Snapshot> {
        let cache = self.telemetry_cache.lock().ok()?;
        cache
            .telemetry
            .as_ref()
            .filter(|(at, _)| at.elapsed() < TELEMETRY_CACHE_TTL)
            .map(|(_, snapshot)| snapshot.clone())
    }

    fn invalidate_power_limit_telemetry(&self) {
        invalidate_power_limit_telemetry(&self.telemetry_cache);
    }
}

fn invalidate_power_limit_telemetry(telemetry_cache: &Mutex<TelemetryCache>) {
    invalidate_telemetry_snapshot(telemetry_cache);
    sensors::clear_cpu_power_limit_cache();
    legionix_core::firmware::gpu::clear_gpu_power_limit_cache();
}

fn invalidate_gpu_power_limit_telemetry(telemetry_cache: &Mutex<TelemetryCache>) {
    invalidate_telemetry_snapshot(telemetry_cache);
    legionix_core::firmware::gpu::clear_gpu_power_limit_cache();
}

fn invalidate_telemetry_snapshot(telemetry_cache: &Mutex<TelemetryCache>) {
    let mut cache = telemetry_cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    cache.telemetry = None;
}

fn refresh_cpu_power_limit_cache() -> Result<(String, Option<f32>), String> {
    let iface = ProfileInterface::discover().map_err(|error| error.to_string())?;
    let profile = iface.current().map_err(|error| error.to_string())?;
    let limit = if profile == "custom" {
        let attributes = attributes::list().map_err(|error| error.to_string())?;
        sensors::cache_authoritative_cpu_power_limit(&profile, &attributes, &[])
    } else {
        let tunables = profile_tuning::list().map_err(|error| error.to_string())?;
        sensors::cache_authoritative_cpu_power_limit(&profile, &[], &tunables)
    };
    let verified_profile = iface.current().map_err(|error| error.to_string())?;
    if verified_profile != profile {
        sensors::clear_cpu_power_limit_cache();
        return Err(format!(
            "platform profile changed during CPU limit read: before={profile}; after={verified_profile}"
        ));
    }
    Ok((profile, limit))
}

fn refresh_cpu_power_limit_cache_best_effort(context: &str) {
    match refresh_cpu_power_limit_cache() {
        Ok((_, Some(watts))) => {
            log::debug!("CPU power-limit cache refreshed: context={context}; watts={watts}")
        }
        Ok((_, None)) => log::debug!(
            "CPU power-limit cache unavailable: context={context}; authoritative PL1 missing or ambiguous"
        ),
        Err(error) => {
            sensors::clear_cpu_power_limit_cache();
            log::debug!("CPU power-limit cache refresh failed: context={context}; error={error}");
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DgpuTerminationStatus {
    Signalled,
    Stale,
    Protected,
    Skipped,
}

#[derive(Debug, Serialize)]
struct DgpuTerminationOutcome {
    identity: DgpuConsumerIdentity,
    status: DgpuTerminationStatus,
    reason: Option<String>,
    remaining_holders: Vec<DgpuHolderDetail>,
}

#[derive(Debug, Serialize)]
struct DgpuTerminationResponse {
    outcomes: Vec<DgpuTerminationOutcome>,
    inventory: DgpuConsumerInventory,
}

fn parse_proc_stat_start_time(raw: &str) -> Option<u64> {
    let rparen = raw.rfind(')')?;
    // The suffix starts at field 3 (`state`), so starttime (field 22) is 19.
    raw[rparen + 1..].split_whitespace().nth(19)?.parse().ok()
}

fn parse_proc_stat_parent(raw: &str) -> Option<u32> {
    let rparen = raw.rfind(')')?;
    // The suffix starts at field 3 (`state`), so ppid (field 4) is 1.
    raw[rparen + 1..].split_whitespace().nth(1)?.parse().ok()
}

fn parse_proc_status_uid(raw: &str) -> Option<u32> {
    raw.lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn read_process_identity(pid: u32) -> io::Result<(u64, u32)> {
    let root = std::path::PathBuf::from("/proc").join(pid.to_string());
    let start_time_ticks = std::fs::read_to_string(root.join("stat"))
        .ok()
        .and_then(|raw| parse_proc_stat_start_time(&raw))
        .ok_or_else(|| io::Error::other("process start time is unavailable"))?;
    let uid = std::fs::read_to_string(root.join("status"))
        .ok()
        .and_then(|raw| parse_proc_status_uid(&raw))
        .ok_or_else(|| io::Error::other("process user is unavailable"))?;
    Ok((start_time_ticks, uid))
}

fn current_boot_id() -> io::Result<String> {
    Ok(std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?
        .trim()
        .to_owned())
}

fn identity_matches_proc(identity: &DgpuConsumerIdentity) -> bool {
    identity_matches_observed(
        identity,
        current_boot_id().ok().as_deref(),
        read_process_identity(identity.root_pid).ok(),
    )
}

fn identity_matches_observed(
    identity: &DgpuConsumerIdentity,
    boot_id: Option<&str>,
    process_identity: Option<(u64, u32)>,
) -> bool {
    boot_id == Some(identity.boot_id.as_str())
        && process_identity == Some((identity.start_time_ticks, identity.uid))
}

fn process_is_self_or_ancestor(target_pid: u32, caller_pid: u32) -> bool {
    process_is_self_or_ancestor_by(target_pid, caller_pid, |pid| {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        parse_proc_stat_parent(&stat)
    })
}

fn process_is_self_or_ancestor_by(
    target_pid: u32,
    caller_pid: u32,
    mut parent_of: impl FnMut(u32) -> Option<u32>,
) -> bool {
    let mut pid = caller_pid;
    for _ in 0..64 {
        if pid == target_pid {
            return true;
        }
        let Some(parent) = parent_of(pid) else {
            // Uncertainty protects the caller: no signal follows.
            return true;
        };
        if parent == 0 {
            return false;
        }
        if parent == pid {
            return true;
        }
        pid = parent;
    }
    true
}

fn pidfd_open(pid: u32) -> io::Result<OwnedFd> {
    // SAFETY: pidfd_open has no pointer arguments. A non-negative return is a
    // newly owned file descriptor, transferred exactly once into OwnedFd.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful syscall returned a new descriptor owned here.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

fn pidfd_send_sigterm(pidfd: &OwnedFd) -> io::Result<()> {
    // SAFETY: a valid pidfd is supplied, siginfo is null as permitted by the
    // syscall contract, and no memory is read or written by this call.
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            pidfd.as_raw_fd(),
            libc::SIGTERM,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn termination_outcome(
    identity: DgpuConsumerIdentity,
    status: DgpuTerminationStatus,
    reason: impl Into<Option<String>>,
) -> DgpuTerminationOutcome {
    DgpuTerminationOutcome {
        identity,
        status,
        reason: reason.into(),
        remaining_holders: Vec::new(),
    }
}

fn terminate_dgpu_consumers_locked(
    caller: ConsumerCaller,
    requested: Vec<DgpuConsumerIdentity>,
) -> Result<DgpuTerminationResponse, String> {
    if requested.len() > MAX_TERMINATION_TARGETS {
        return Err(format!(
            "too many dGPU application identities (maximum {MAX_TERMINATION_TARGETS})"
        ));
    }

    let service = gpu_service();
    // This first fresh inventory fixes the batch's authority set. A process
    // which appears later is reported by the final inventory but never added
    // as a target implicitly.
    let confirmed = service.detailed_consumers(caller)?;
    let mut seen = BTreeSet::new();
    let requested: Vec<_> = requested
        .into_iter()
        .filter(|identity| {
            seen.insert((
                identity.boot_id.clone(),
                identity.root_pid,
                identity.start_time_ticks,
                identity.uid,
            ))
        })
        .collect();
    let mut outcomes = Vec::with_capacity(requested.len());

    for identity in requested {
        let Some(confirmed_group) = confirmed
            .groups
            .iter()
            .find(|group| group.identity.as_ref() == Some(&identity))
        else {
            outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Stale,
                Some("identity was not present in the confirmed inventory".into()),
            ));
            continue;
        };
        if identity.uid != caller.uid || confirmed_group.protection.is_some() {
            outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Protected,
                Some("application identity is not eligible for this caller".into()),
            ));
            continue;
        }

        // Repeat the complete domain scan immediately before this individual
        // action. The UI inventory and even the initial batch scan are never
        // process-control authority.
        let fresh = match service.detailed_consumers(caller) {
            Ok(inventory) => inventory,
            Err(error) => {
                outcomes.push(termination_outcome(
                    identity,
                    DgpuTerminationStatus::Skipped,
                    Some(format!("fresh holder scan failed: {error}")),
                ));
                continue;
            }
        };
        let Some(group) = fresh
            .groups
            .iter()
            .find(|group| group.identity.as_ref() == Some(&identity))
        else {
            outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Stale,
                Some("application identity changed before the action".into()),
            ));
            continue;
        };
        if group.protection.is_some() || !fresh.scan_complete {
            outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Protected,
                Some("fresh holder facts are incomplete or protected".into()),
            ));
            continue;
        }
        if process_is_self_or_ancestor(identity.root_pid, caller.pid) {
            outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Protected,
                Some("application identity contains the calling process".into()),
            ));
            continue;
        }
        if !identity_matches_proc(&identity) {
            outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Stale,
                Some("process identity no longer matches /proc".into()),
            ));
            continue;
        }
        let pidfd = match pidfd_open(identity.root_pid) {
            Ok(pidfd) => pidfd,
            Err(error) => {
                outcomes.push(termination_outcome(
                    identity,
                    DgpuTerminationStatus::Skipped,
                    Some(format!("cannot open a stable process handle: {error}")),
                ));
                continue;
            }
        };
        // Close the small race between the /proc read and pidfd_open. The
        // pidfd itself then pins the exact process identity across signalling.
        if process_is_self_or_ancestor(identity.root_pid, caller.pid) {
            outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Protected,
                Some("application identity contains the calling process".into()),
            ));
            continue;
        }
        if !identity_matches_proc(&identity) {
            outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Stale,
                Some("process identity changed while opening its handle".into()),
            ));
            continue;
        }
        match pidfd_send_sigterm(&pidfd) {
            Ok(()) => outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Signalled,
                None,
            )),
            Err(error) => outcomes.push(termination_outcome(
                identity,
                DgpuTerminationStatus::Skipped,
                Some(format!("SIGTERM delivery failed: {error}")),
            )),
        }
    }

    if outcomes
        .iter()
        .any(|outcome| outcome.status == DgpuTerminationStatus::Signalled)
    {
        std::thread::sleep(TERMINATION_RESCAN_DELAY);
    }
    let inventory = service
        .detailed_consumers(caller)
        .unwrap_or_else(|_| DgpuConsumerInventory {
            boot_id: current_boot_id().unwrap_or_default(),
            scan_complete: false,
            groups: Vec::new(),
        });
    for outcome in &mut outcomes {
        if outcome.status != DgpuTerminationStatus::Signalled {
            continue;
        }
        outcome.remaining_holders = inventory
            .groups
            .iter()
            .find(|group| group.identity.as_ref() == Some(&outcome.identity))
            .map(|group| group.holders.clone())
            .unwrap_or_default();
    }
    Ok(DgpuTerminationResponse {
        outcomes,
        inventory,
    })
}

fn apply_tunable_map(attrs: BTreeMap<String, i64>) -> Vec<serde_json::Value> {
    let p = preset::Preset {
        name: String::new(),
        attrs,
        fan_table: None,
        fan_full_speed: None,
        tray_color: None,
    };
    preset::apply(&p)
        .into_iter()
        .map(|outcome| {
            let (status, detail) = match outcome.status {
                preset::ApplyStatus::Applied => ("applied", String::new()),
                preset::ApplyStatus::Clamped(value) => ("clamped", value.to_string()),
                preset::ApplyStatus::Skipped(why) => ("skipped", why),
                preset::ApplyStatus::Failed(error) => ("failed", error),
            };
            serde_json::json!({
                "attr": outcome.attr,
                "value": outcome.value,
                "status": status,
                "detail": detail,
            })
        })
        .collect()
}

fn tunable_outcomes_complete(
    requested: &BTreeMap<String, i64>,
    outcomes: &[serde_json::Value],
) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    !requested.is_empty()
        && outcomes.len() == requested.len()
        && outcomes.iter().all(|outcome| {
            let Some(attr) = outcome.get("attr").and_then(serde_json::Value::as_str) else {
                return false;
            };
            requested.contains_key(attr)
                && seen.insert(attr)
                && outcome.get("status").and_then(serde_json::Value::as_str) == Some("applied")
                && outcome.get("value").and_then(serde_json::Value::as_i64)
                    == requested.get(attr).copied()
        })
}

fn validated_fan_curve(levels: &[u8]) -> fdo::Result<Option<[u8; 10]>> {
    if levels.is_empty() {
        return Ok(None);
    }
    if levels.len() != legionix_core::wmi_bridge::FAN_CURVE_POINTS {
        return Err(fdo::Error::InvalidArgs(format!(
            "fan_curve needs {} points, got {}",
            legionix_core::wmi_bridge::FAN_CURVE_POINTS,
            levels.len()
        )));
    }
    let mut curve = [0u8; legionix_core::wmi_bridge::FAN_CURVE_POINTS];
    curve.copy_from_slice(levels);
    legionix_core::wmi_bridge::validate_fan_curve(&curve)
        .map_err(|error| fdo::Error::InvalidArgs(error.to_string()))?;
    Ok(Some(curve))
}

fn validate_requested_attribute(
    attribute: &legionix_core::attributes::Attribute,
    requested: i64,
) -> Result<(), String> {
    if !(attribute.min..=attribute.max).contains(&requested) {
        return Err(format!(
            "{}={requested} is outside [{}, {}]",
            attribute.name, attribute.min, attribute.max
        ));
    }
    if let Some(increment) = attribute.increment.filter(|increment| *increment > 0)
        && (requested - attribute.min) % increment != 0
    {
        return Err(format!(
            "{}={requested} is not aligned to increment {increment} from {}",
            attribute.name, attribute.min
        ));
    }
    Ok(())
}

fn exact_tunable_readback(requested: &BTreeMap<String, i64>) -> Result<(), String> {
    let observed = attributes::list().map_err(|error| error.to_string())?;
    for (name, expected) in requested {
        let actual = observed
            .iter()
            .find(|attribute| attribute.name == *name)
            .ok_or_else(|| format!("{name:?} disappeared during final read-back"))?
            .current;
        if actual != *expected {
            return Err(format!(
                "{name:?} final read-back is {actual}, expected {expected}"
            ));
        }
    }
    Ok(())
}

fn confirmed_ac_online() -> Result<(), String> {
    match sensors::snapshot()
        .map_err(|error| error.to_string())?
        .ac_online
    {
        Some(true) => Ok(()),
        Some(false) => Err(format!(
            "{}: custom profile requires AC power",
            legionix_core::error_codes::CUSTOM_PROFILE_REQUIRES_AC
        )),
        None => Err(format!(
            "{}: cannot confirm AC power for custom profile",
            legionix_core::error_codes::AC_STATE_UNKNOWN
        )),
    }
}

fn apply_profile_state_locked(
    mutation_lock: Arc<Mutex<()>>,
    telemetry_cache: Arc<Mutex<TelemetryCache>>,
    profile: String,
    attrs: BTreeMap<String, i64>,
    curve: Option<[u8; 10]>,
) -> fdo::Result<String> {
    let _mutation = mutation_lock
        .lock()
        .map_err(|_| fdo::Error::Failed("hardware mutation lock poisoned".into()))?;
    log::info!(
        "D-Bus ApplyProfileState request: profile={profile}; attrs={}; fan_curve={}",
        attrs.len(),
        curve.is_some()
    );
    let iface = ProfileInterface::discover().map_err(to_fdo)?;
    if profile == "custom" {
        confirmed_ac_online().map_err(fdo::Error::Failed)?;
    }

    let before_profile = iface.current().map_err(to_fdo)?;
    let before_attrs = if attrs.is_empty() {
        None
    } else {
        let live = attributes::list().map_err(to_fdo)?;
        let mut snapshot = BTreeMap::new();
        for (attr, requested) in &attrs {
            let candidate = live
                .iter()
                .find(|candidate| candidate.name == *attr)
                .ok_or_else(|| {
                    fdo::Error::Failed(format!(
                        "cannot snapshot requested tunable {attr:?} before profile change"
                    ))
                })?;
            validate_requested_attribute(candidate, *requested).map_err(fdo::Error::InvalidArgs)?;
            snapshot.insert(attr.clone(), candidate.current);
        }
        Some(snapshot)
    };
    let mut rollback_curve = if curve.is_some() && before_profile == "custom" {
        Some(legionix_core::wmi_bridge::get_fan_curve().map_err(to_fdo)?)
    } else {
        None
    };
    let profile_changed = before_profile != profile;
    invalidate_power_limit_telemetry(&telemetry_cache);
    if profile_changed && let Err(error) = iface.set(&profile) {
        let mut rollback = Vec::new();
        if iface.current().ok().as_deref() != Some(before_profile.as_str()) {
            match iface.set(&before_profile) {
                Ok(()) => rollback.push(format!("profile:{before_profile}")),
                Err(rollback_error) => rollback.push(format!("profile_failed:{rollback_error}")),
            }
        }
        let response = serde_json::json!({
            "applied": false,
            "profile": profile,
            "profile_changed": true,
            "observed_profile": iface.current().ok(),
            "tunables": [],
            "fan_curve": if curve.is_some() { "not_attempted" } else { "not_requested" },
            "error": error.to_string(),
            "rollback": rollback,
        })
        .to_string();
        refresh_cpu_power_limit_cache_best_effort("apply-profile-state profile refusal");
        log::warn!("D-Bus ApplyProfileState result: {response}");
        return Ok(response);
    }

    // A non-Custom source has no meaningful writable custom curve to snapshot
    // before the transition. Capture the exact curve immediately after
    // entering Custom, before this transaction writes attrs or curve, so any
    // later failure can restore the state this Custom entry began with.
    if curve.is_some() && rollback_curve.is_none() {
        match legionix_core::wmi_bridge::get_fan_curve() {
            Ok(observed) => rollback_curve = Some(observed),
            Err(error) => {
                let mut rollback = Vec::new();
                if profile_changed {
                    match iface.set(&before_profile) {
                        Ok(()) => rollback.push(format!("profile:{before_profile}")),
                        Err(rollback_error) => {
                            rollback.push(format!("profile_failed:{rollback_error}"))
                        }
                    }
                }
                let response = serde_json::json!({
                    "applied": false,
                    "profile": profile,
                    "profile_changed": profile_changed,
                    "observed_profile": iface.current().ok(),
                    "tunables": [],
                    "fan_curve": "not_attempted",
                    "error": format!("cannot snapshot custom fan curve: {error}"),
                    "rollback": rollback,
                })
                .to_string();
                refresh_cpu_power_limit_cache_best_effort(
                    "apply-profile-state fan snapshot rollback",
                );
                log::warn!("D-Bus ApplyProfileState result: {response}");
                return Ok(response);
            }
        }
    }

    let outcomes = if attrs.is_empty() {
        Vec::new()
    } else {
        apply_tunable_map(attrs.clone())
    };
    let tunables_written = attrs.is_empty() || tunable_outcomes_complete(&attrs, &outcomes);
    let mut curve_attempted = false;
    let curve_result = if tunables_written {
        match curve.as_ref() {
            Some(levels) => {
                curve_attempted = true;
                legionix_core::wmi_bridge::set_fan_curve(levels)
            }
            None => Ok(()),
        }
    } else {
        Ok(())
    };

    let mut verification_errors = Vec::new();
    if !tunables_written {
        verification_errors.push("one or more tunable writes were incomplete".to_owned());
    } else if !attrs.is_empty()
        && let Err(error) = exact_tunable_readback(&attrs)
    {
        verification_errors.push(error);
    }
    if let Some(expected) = curve.as_ref()
        && curve_result.is_ok()
    {
        match legionix_core::wmi_bridge::get_fan_curve() {
            Ok(observed) if &observed == expected => {}
            Ok(observed) => verification_errors.push(format!(
                "fan curve final read-back is {observed:?}, expected {expected:?}"
            )),
            Err(error) => {
                verification_errors.push(format!("fan curve final read-back failed: {error}"))
            }
        }
    }
    if let Err(error) = &curve_result {
        verification_errors.push(format!("fan curve write failed: {error}"));
    }
    let target_observed = iface.current().is_ok_and(|current| current == profile);
    if !target_observed {
        verification_errors.push("target profile was not observed after writes".into());
    }
    if profile == "custom"
        && let Err(error) = confirmed_ac_online()
    {
        verification_errors.push(error);
    }
    let applied = verification_errors.is_empty();

    let mut rollback = Vec::new();
    if !applied {
        if let Some(previous) = before_attrs {
            let restored = apply_tunable_map(previous.clone());
            if tunable_outcomes_complete(&previous, &restored)
                && exact_tunable_readback(&previous).is_ok()
            {
                rollback.push("tunables".into());
            } else {
                rollback.push("tunables_incomplete".into());
            }
        }
        if curve_attempted && let Some(previous) = rollback_curve {
            match legionix_core::wmi_bridge::set_fan_curve(&previous) {
                Ok(())
                    if legionix_core::wmi_bridge::get_fan_curve().ok().as_ref()
                        == Some(&previous) =>
                {
                    rollback.push("fan_curve".into())
                }
                Ok(()) => rollback.push("fan_curve_incomplete".into()),
                Err(error) => rollback.push(format!("fan_curve_failed:{error}")),
            }
        }
        if profile_changed {
            match iface.set(&before_profile) {
                Ok(()) if iface.current().ok().as_deref() == Some(before_profile.as_str()) => {
                    rollback.push(format!("profile:{before_profile}"))
                }
                Ok(()) => rollback.push("profile_incomplete".into()),
                Err(error) => rollback.push(format!("profile_failed:{error}")),
            }
        }
    }

    let observed_profile = iface.current().ok();
    let fan_status = match &curve_result {
        Ok(()) if curve_attempted => "applied",
        Ok(()) if curve.is_some() => "not_attempted",
        Ok(()) => "not_requested",
        Err(_) => "failed",
    };
    let response = serde_json::json!({
        "applied": applied,
        "profile": profile,
        "profile_changed": profile_changed,
        "observed_profile": observed_profile,
        "tunables": outcomes,
        "fan_curve": fan_status,
        "error": if verification_errors.is_empty() {
            None
        } else {
            Some(verification_errors.join("; "))
        },
        "rollback": rollback,
    })
    .to_string();
    refresh_cpu_power_limit_cache_best_effort(if applied {
        "apply-profile-state verified"
    } else {
        "apply-profile-state rollback/read-back"
    });
    if applied {
        log::info!("D-Bus ApplyProfileState result: {response}");
    } else {
        log::warn!("D-Bus ApplyProfileState result: {response}");
    }
    Ok(response)
}
fn gpu_service() -> legionix_core::gpu::SystemGpuService {
    legionix_core::gpu::system_service()
}

fn gpu_error(error: String) -> fdo::Error {
    fdo::Error::Failed(error)
}

fn gpu_json<T: serde::Serialize>(value: &T) -> fdo::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| fdo::Error::Failed(format!("GPU state serialization failed: {error}")))
}

#[interface(name = "dev.legionix.Manager1")]
impl Service {
    /// Full status as JSON: profile, choices, sensors, tunables.
    fn status(&self) -> fdo::Result<String> {
        // Keep a read snapshot coherent with module/WMI mutations. Without
        // this lock the JSON can combine pre-change GPU topology with
        // post-change module or firmware state.
        let _mutation = self.lock_mutations()?;
        invalidate_telemetry_snapshot(&self.telemetry_cache);
        sensors::clear_cpu_power_limit_cache();
        let iface = ProfileInterface::discover().map_err(to_fdo)?;
        let profile = iface.current().map_err(to_fdo)?;
        let attributes = attributes::list().unwrap_or_default();
        if profile == "custom" {
            sensors::cache_authoritative_cpu_power_limit(&profile, &attributes, &[]);
        } else {
            let tunables = profile_tuning::list().unwrap_or_default();
            sensors::cache_authoritative_cpu_power_limit(&profile, &[], &tunables);
        }
        let sensor_snapshot = sensors::snapshot().map_err(to_fdo)?;
        let verified_profile = iface.current().map_err(to_fdo)?;
        if verified_profile != profile {
            invalidate_telemetry_snapshot(&self.telemetry_cache);
            sensors::clear_cpu_power_limit_cache();
            return Err(fdo::Error::Failed(format!(
                "platform profile changed during status: before={profile}; after={verified_profile}"
            )));
        }
        let value = serde_json::json!({
            "profile": profile,
            "choices": iface.choices,
            "sensors": sensor_snapshot,
            "attributes": attributes,
        });
        Ok(value.to_string())
    }

    /// Live dashboard/battery metrics without the full process inventory.
    fn telemetry(&self) -> fdo::Result<String> {
        let _mutation = self.lock_mutations()?;
        let snapshot = if let Some(snapshot) = self.cached_telemetry() {
            snapshot
        } else {
            let snapshot = sensors::telemetry_snapshot().map_err(to_fdo)?;
            self.telemetry_cache
                .lock()
                .map_err(|_| fdo::Error::Failed("telemetry cache poisoned".into()))?
                .telemetry = Some((Instant::now(), snapshot.clone()));
            snapshot
        };
        serde_json::to_string(&snapshot).map_err(|error| fdo::Error::Failed(error.to_string()))
    }

    /// Writable standard-profile tunables advertised by the safe bridge API.
    async fn profile_tunables(&self) -> fdo::Result<String> {
        let mutation_lock = Arc::clone(&self.mutation_lock);
        blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| fdo::Error::Failed("hardware mutation lock poisoned".into()))?;
            serde_json::to_string(&profile_tuning::list().map_err(to_fdo)?)
                .map_err(|error| fdo::Error::Failed(error.to_string()))
        })
        .await
    }

    /// Apply a complete, prevalidated batch without switching the active
    /// platform profile. The bridge verifies and can roll back each write;
    /// the core transaction restores earlier records if a later one fails.
    async fn apply_profile_tunables(
        &self,
        #[zbus(header)] header: Header<'_>,
        tunables_json: String,
    ) -> fdo::Result<String> {
        self.authorize(&header).await?;
        let requested: BTreeMap<u32, u32> =
            serde_json::from_str(&tunables_json).map_err(|error| {
                fdo::Error::InvalidArgs(format!("bad profile tunables JSON: {error}"))
            })?;
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| fdo::Error::Failed("hardware mutation lock poisoned".into()))?;
            invalidate_power_limit_telemetry(&telemetry_cache);
            let result = profile_tuning::apply(requested).map_err(to_fdo);
            refresh_cpu_power_limit_cache_best_effort("apply-profile-tunables read-back");
            let applied = result?;
            serde_json::to_string(&applied).map_err(|error| fdo::Error::Failed(error.to_string()))
        })
        .await
    }

    async fn set_profile(
        &self,
        #[zbus(header)] header: Header<'_>,
        profile: String,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetProfile request: profile={profile}");
        let iface = ProfileInterface::discover().map_err(to_fdo)?;
        // AC is pre-checked only for "custom" — a known firmware constraint,
        // and the only profile where attribute writes apply at all
        // (profile::allows_attribute_writes; max-power returns EBUSY,
        // verified on 16APH8). max-power itself is not blocked here: a
        // refused switch still surfaces as a read-back NotApplied error.
        if profile == "custom" {
            confirmed_ac_online().map_err(fdo::Error::Failed)?;
        }
        self.invalidate_power_limit_telemetry();
        let result = iface.set(&profile).map_err(to_fdo);
        refresh_cpu_power_limit_cache_best_effort("set-profile read-back");
        match &result {
            Ok(()) => log::info!("D-Bus SetProfile result: profile={profile}; applied=true"),
            Err(e) => {
                log::warn!("D-Bus SetProfile result: profile={profile}; applied=false; error={e}")
            }
        }
        result
    }

    /// Apply one coherent profile state under the daemon's hardware mutation
    /// lock. The JSON tunables map and optional fan curve are validated
    /// before the profile changes; incomplete writes trigger a best-effort
    /// rollback and are returned as `applied=false`.
    async fn apply_profile_state(
        &self,
        #[zbus(header)] header: Header<'_>,
        profile: String,
        tunables_json: String,
        fan_curve: Vec<u8>,
    ) -> fdo::Result<String> {
        self.authorize(&header).await?;
        let attrs: BTreeMap<String, i64> = if tunables_json.is_empty() {
            BTreeMap::new()
        } else {
            serde_json::from_str(&tunables_json)
                .map_err(|error| fdo::Error::InvalidArgs(format!("bad tunables JSON: {error}")))?
        };
        let curve = validated_fan_curve(&fan_curve)?;
        if !attrs.is_empty() && !tunables_profile_allowed(&profile) {
            return Err(fdo::Error::InvalidArgs(format!(
                "tunables require custom target (requested: {profile})"
            )));
        }
        if curve.is_some() && !fan_curve_profile_allowed(&profile) {
            return Err(fdo::Error::InvalidArgs(format!(
                "fan curve requires exact custom target (requested: {profile})"
            )));
        }
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        blocking::unblock(move || {
            apply_profile_state_locked(mutation_lock, telemetry_cache, profile, attrs, curve)
        })
        .await
    }

    async fn set_attribute(
        &self,
        #[zbus(header)] header: Header<'_>,
        name: String,
        value: i64,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetAttribute request: name={name}; value={value}");
        self.invalidate_power_limit_telemetry();
        let result = attributes::set(&name, value).map_err(to_fdo);
        refresh_cpu_power_limit_cache_best_effort("set-attribute read-back");
        match &result {
            Ok(()) => log::info!("D-Bus SetAttribute result: name={name}; applied=true"),
            Err(e) => {
                log::warn!("D-Bus SetAttribute result: name={name}; applied=false; error={e}")
            }
        }
        result
    }

    async fn set_battery_conservation(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetBatteryConservation request: enabled={enabled}");
        let result = legionix_core::battery::set_conservation(enabled).map_err(to_fdo);
        match &result {
            Ok(()) => {
                log::info!("D-Bus SetBatteryConservation result: enabled={enabled}; applied=true")
            }
            Err(e) => log::warn!(
                "D-Bus SetBatteryConservation result: enabled={enabled}; applied=false; error={e}"
            ),
        }
        result
    }

    async fn set_rapid_charge(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetRapidCharge request: enabled={enabled}");
        let result = legionix_core::ideapad::set_rapid_charge(enabled).map_err(to_fdo);
        match &result {
            Ok(()) => log::info!("D-Bus SetRapidCharge result: enabled={enabled}; applied=true"),
            Err(e) => log::warn!(
                "D-Bus SetRapidCharge result: enabled={enabled}; applied=false; error={e}"
            ),
        }
        result
    }

    async fn set_fn_lock(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetFnLock request: enabled={enabled}");
        let result = legionix_core::ideapad::set_fn_lock(enabled).map_err(to_fdo);
        match &result {
            Ok(()) => log::info!("D-Bus SetFnLock result: enabled={enabled}; applied=true"),
            Err(e) => {
                log::warn!("D-Bus SetFnLock result: enabled={enabled}; applied=false; error={e}")
            }
        }
        result
    }

    async fn set_usb_charging(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetUsbCharging request: enabled={enabled}");
        let result = legionix_core::ideapad::set_usb_charging(enabled).map_err(to_fdo);
        match &result {
            Ok(()) => log::info!("D-Bus SetUsbCharging result: enabled={enabled}; applied=true"),
            Err(e) => {
                log::warn!(
                    "D-Bus SetUsbCharging result: enabled={enabled}; applied=false; error={e}"
                )
            }
        }
        result
    }

    async fn set_camera_power(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetCameraPower request: enabled={enabled}");
        let result = legionix_core::ideapad::set_camera_power(enabled).map_err(to_fdo);
        match &result {
            Ok(()) => log::info!("D-Bus SetCameraPower result: enabled={enabled}; applied=true"),
            Err(e) => log::warn!(
                "D-Bus SetCameraPower result: enabled={enabled}; applied=false; error={e}"
            ),
        }
        result
    }

    /// Complete GPU state as JSON: advertised modes, active mode, devices,
    /// outputs, driver status, consumers and domain advisories.
    ///
    /// `scan_consumers` opts into the expensive `/proc/*/fd` inventory; the
    /// high-frequency path must leave it false.
    async fn gpu_state(&self, scan_consumers: bool) -> fdo::Result<String> {
        // Hold the mutation lock: without it a snapshot taken during an unload
        // can pair pre-unload topology with a post-unload module list, and the
        // GUI derives button state from exactly that pairing.
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let snapshot = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            gpu_service().observe(scan_consumers)
        })
        .await
        .map_err(gpu_error)?;
        gpu_json(&snapshot)
    }

    /// Caller-scoped dGPU application inventory. Unlike the summary in
    /// GpuState, this can include command lines, cgroups and exact open nodes,
    /// so it is never exposed as an unauthenticated read.
    async fn detailed_dgpu_consumers(
        &self,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<String> {
        self.authorize_action(&header, ACTION_ID).await?;
        let caller = self.caller(&header).await?;
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let inventory = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            gpu_service().detailed_consumers(caller)
        })
        .await
        .map_err(gpu_error)?;
        gpu_json(&inventory)
    }

    /// Request graceful closure selected by an untrusted stable identity.
    /// Fresh caller-scoped scans decide eligibility; delivery is SIGTERM
    /// through pidfd and no escalation follows.
    async fn terminate_dgpu_consumer(
        &self,
        #[zbus(header)] header: Header<'_>,
        identity_json: String,
    ) -> fdo::Result<String> {
        self.authorize_action(&header, TERMINATE_DGPU_APPS_ACTION_ID)
            .await?;
        let caller = self.caller(&header).await?;
        let identity: DgpuConsumerIdentity = serde_json::from_str(&identity_json)
            .map_err(|error| fdo::Error::InvalidArgs(format!("bad dGPU identity JSON: {error}")))?;
        let target_pid = identity.root_pid;
        log::info!(
            "D-Bus TerminateDgpuConsumer request: caller_uid={}; caller_pid={}; target_pid={target_pid}",
            caller.uid,
            caller.pid
        );
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let response = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            terminate_dgpu_consumers_locked(caller, vec![identity])
        })
        .await
        .map_err(gpu_error)?;
        log::info!(
            "D-Bus TerminateDgpuConsumer result: target_pid={target_pid}; status={:?}",
            response.outcomes.first().map(|outcome| outcome.status)
        );
        gpu_json(&response)
    }

    /// Request graceful closure for a confirmed set of client-supplied
    /// selectors. Newly appearing applications are never added implicitly.
    async fn terminate_dgpu_consumers(
        &self,
        #[zbus(header)] header: Header<'_>,
        identities_json: String,
    ) -> fdo::Result<String> {
        self.authorize_action(&header, TERMINATE_DGPU_APPS_ACTION_ID)
            .await?;
        let caller = self.caller(&header).await?;
        let identities: Vec<DgpuConsumerIdentity> = serde_json::from_str(&identities_json)
            .map_err(|error| {
                fdo::Error::InvalidArgs(format!("bad dGPU identities JSON: {error}"))
            })?;
        if identities.len() > MAX_TERMINATION_TARGETS {
            return Err(fdo::Error::InvalidArgs(format!(
                "too many dGPU application identities (maximum {MAX_TERMINATION_TARGETS})"
            )));
        }
        log::info!(
            "D-Bus TerminateDgpuConsumers request: caller_uid={}; caller_pid={}; targets={}",
            caller.uid,
            caller.pid,
            identities.len()
        );
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let response = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            terminate_dgpu_consumers_locked(caller, identities)
        })
        .await
        .map_err(gpu_error)?;
        let signalled = response
            .outcomes
            .iter()
            .filter(|outcome| outcome.status == DgpuTerminationStatus::Signalled)
            .count();
        log::info!(
            "D-Bus TerminateDgpuConsumers result: targets={}; signalled={signalled}",
            response.outcomes.len()
        );
        gpu_json(&response)
    }

    /// Ask firmware for a working mode (0=Hybrid, 1=iGPU-only, 2=Auto,
    /// 3=dGPU-only) and report the outcome as JSON.
    ///
    /// The daemon adds no safety gate here: firmware decides what it accepts,
    /// and a transition that only takes effect after a restart is reported as
    /// such instead of being blocked or queued.
    async fn request_gpu_mode(
        &self,
        #[zbus(header)] header: Header<'_>,
        mode: u32,
    ) -> fdo::Result<String> {
        self.authorize(&header).await?;
        let requested = legionix_core::gpu::GpuMode::from_raw(mode)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("bad gpu_mode {mode}")))?;
        log::info!("D-Bus RequestGpuMode accepted: raw={mode}; mode={requested:?}");
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        let outcome = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            invalidate_gpu_power_limit_telemetry(&telemetry_cache);
            gpu_service().request_mode(requested)
        })
        .await;
        match &outcome {
            Ok(outcome) => log::info!("D-Bus RequestGpuMode result: {outcome:?}"),
            Err(error) => {
                log::warn!("D-Bus RequestGpuMode result: mode={requested:?}; refused; {error}")
            }
        }
        gpu_json(&outcome.map_err(gpu_error)?)
    }

    /// Reconcile GPU configuration against the running boot and report what
    /// was repaired. Safe to call repeatedly; an unchanged system reports
    /// nothing.
    async fn reconcile_gpu(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<String> {
        self.authorize(&header).await?;
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        let report = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            invalidate_gpu_power_limit_telemetry(&telemetry_cache);
            Ok::<_, String>(gpu_service().reconcile_boot())
        })
        .await
        .map_err(gpu_error)?;
        log::info!(
            "D-Bus ReconcileGpu result: actions={}; warnings={}",
            report.actions.len(),
            report.warnings.len()
        );
        gpu_json(&report)
    }

    /// Re-probe the PCI bus so a powered-up discrete GPU can bind its driver
    /// again without a restart. Additive: it never unbinds anything.
    async fn reprobe_gpu_devices(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<String> {
        self.authorize(&header).await?;
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        log::info!("D-Bus ReprobeGpuDevices request");
        let result = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            invalidate_gpu_power_limit_telemetry(&telemetry_cache);
            gpu_service().reprobe_devices()
        })
        .await;
        match &result {
            Ok(detail) => log::info!("D-Bus ReprobeGpuDevices result: {detail}"),
            Err(error) => log::warn!("D-Bus ReprobeGpuDevices result: failed; {error}"),
        }
        result.map_err(gpu_error)
    }

    /// Ask firmware to power the discrete GPU down when nothing uses it.
    ///
    /// A hint, not a command: firmware refuses while anything holds the card.
    /// Routed through the domain so the capability check and the panel
    /// evidence live in one place.
    async fn deactivate_dgpu(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        log::info!("D-Bus DeactivateDgpu request");
        let result = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            invalidate_gpu_power_limit_telemetry(&telemetry_cache);
            gpu_service().deactivate_discrete()
        })
        .await;
        match &result {
            Ok(()) => log::info!("D-Bus DeactivateDgpu result: firmware hint delivered"),
            Err(error) => log::warn!("D-Bus DeactivateDgpu result: refused; {error}"),
        }
        result.map_err(gpu_error)
    }

    /// Remove the vendor driver from the running kernel so the device closes
    /// entirely. Gated by the domain: it refuses while the driver owns a lit
    /// display, while anything holds the device, or when the internal panel
    /// has no integrated owner.
    async fn unload_nvidia_modules(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        log::info!("D-Bus UnloadNvidiaModules request");
        let result = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            invalidate_gpu_power_limit_telemetry(&telemetry_cache);
            gpu_service().set_driver_loaded(false)
        })
        .await;
        match &result {
            Ok(()) => log::info!("D-Bus UnloadNvidiaModules result: applied=true"),
            Err(error) => log::warn!("D-Bus UnloadNvidiaModules result: applied=false; {error}"),
        }
        result.map_err(gpu_error)
    }

    /// Load the vendor driver for this session. Additive, so it carries no
    /// gate of its own.
    async fn load_nvidia_modules(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        log::info!("D-Bus LoadNvidiaModules request");
        let result = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            invalidate_gpu_power_limit_telemetry(&telemetry_cache);
            gpu_service().set_driver_loaded(true)
        })
        .await;
        match &result {
            Ok(()) => log::info!("D-Bus LoadNvidiaModules result: applied=true"),
            Err(error) => log::warn!("D-Bus LoadNvidiaModules result: applied=false; {error}"),
        }
        result.map_err(gpu_error)
    }

    /// Block or unblock the vendor driver for future boots through
    /// `/etc/modprobe.d`. Blocking is gated the same way unloading is: the
    /// next boot must still have a display.
    async fn set_nvidia_boot_blacklisted(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        log::info!("D-Bus SetNvidiaBootBlacklisted request: enabled={enabled}");
        let result = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            invalidate_gpu_power_limit_telemetry(&telemetry_cache);
            gpu_service().set_driver_blocked_at_boot(enabled)
        })
        .await;
        match &result {
            Ok(()) => {
                log::info!("D-Bus SetNvidiaBootBlacklisted result: enabled={enabled}; applied=true")
            }
            Err(error) => log::warn!(
                "D-Bus SetNvidiaBootBlacklisted result: enabled={enabled}; applied=false; {error}"
            ),
        }
        result.map_err(gpu_error)
    }

    /// Configure NVIDIA's framebuffer for the current firmware-selected boot
    /// GPU. The module option is applied to initramfs and takes effect after a
    /// reboot; it never reloads a live DRM module.
    async fn set_nvidia_framebuffer_boot_vga_only(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let mutation_lock = Arc::clone(&self.mutation_lock);
        let telemetry_cache = Arc::clone(&self.telemetry_cache);
        log::info!("D-Bus SetNvidiaFramebufferBootVgaOnly request: enabled={enabled}");
        let result = blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| "hardware mutation lock poisoned".to_string())?;
            invalidate_gpu_power_limit_telemetry(&telemetry_cache);
            gpu_service().set_framebuffer_boot_vga_only(enabled)
        })
        .await;
        match &result {
            Ok(()) => log::info!(
                "D-Bus SetNvidiaFramebufferBootVgaOnly result: enabled={enabled}; applied=true"
            ),
            Err(error) => log::warn!(
                "D-Bus SetNvidiaFramebufferBootVgaOnly result: enabled={enabled}; applied=false; error={error}"
            ),
        }
        result.map_err(gpu_error)
    }

    /// Write the 10-point fan curve (levels 1..10) while the exact Custom
    /// profile is active. Profile transitions may replace the EC curve, so
    /// callers must not assume it persists. Read-only endpoint sits on
    /// `sensors::snapshot()->fan_curve` for symmetry.
    async fn set_fan_curve(
        &self,
        #[zbus(header)] header: Header<'_>,
        levels: Vec<u8>,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetFanCurve request: levels={levels:?}");
        if levels.len() != legionix_core::wmi_bridge::FAN_CURVE_POINTS {
            return Err(fdo::Error::InvalidArgs(format!(
                "fan_curve needs {} points, got {}",
                legionix_core::wmi_bridge::FAN_CURVE_POINTS,
                levels.len()
            )));
        }
        let mut arr = [0u8; legionix_core::wmi_bridge::FAN_CURVE_POINTS];
        arr.copy_from_slice(&levels);
        if let Err(error) = legionix_core::wmi_bridge::validate_fan_curve(&arr) {
            return Err(fdo::Error::InvalidArgs(error.to_string()));
        }
        let iface = ProfileInterface::discover().map_err(to_fdo)?;
        let current = iface.current().map_err(to_fdo)?;
        if !fan_curve_profile_allowed(&current) {
            return Err(fdo::Error::Failed(fan_curve_profile_error(&current)));
        }
        let result = legionix_core::wmi_bridge::set_fan_curve(&arr).map_err(to_fdo);
        match &result {
            Ok(()) => log::info!("D-Bus SetFanCurve result: applied=true; levels={levels:?}"),
            Err(e) => {
                log::warn!("D-Bus SetFanCurve result: applied=false; levels={levels:?}; error={e}")
            }
        }
        result
    }

    /// Apply a map of tunables (JSON object: attribute -> value). Requires
    /// the exact `custom` profile — caller switches first if needed. We
    /// deliberately do NOT auto-switch here, because every
    /// `set_profile("custom")` write can invalidate the configured fan curve.
    async fn apply_tunables(
        &self,
        #[zbus(header)] header: Header<'_>,
        tunables_json: String,
    ) -> fdo::Result<String> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus ApplyTunables request: payload={tunables_json}");

        let attrs: std::collections::BTreeMap<String, i64> =
            serde_json::from_str(&tunables_json)
                .map_err(|e| fdo::Error::InvalidArgs(format!("bad tunables JSON: {e}")))?;

        let iface = ProfileInterface::discover().map_err(to_fdo)?;
        let current = iface.current().map_err(to_fdo)?;
        if !tunables_profile_allowed(&current) {
            return Err(fdo::Error::Failed(format!(
                "tunables apply only in custom (current: {current})"
            )));
        }

        self.invalidate_power_limit_telemetry();
        let outcomes = apply_tunable_map(attrs);
        refresh_cpu_power_limit_cache_best_effort("apply-tunables read-back");
        let response = serde_json::Value::Array(outcomes).to_string();
        log::info!("D-Bus ApplyTunables result: {response}");
        Ok(response)
    }
}

fn fan_curve_profile_allowed(current: &str) -> bool {
    // Fan curves are a Custom-profile feature, independent of the broader
    // attribute-write policy. Keep this exact if another profile later gains
    // writable performance attributes.
    current == "custom"
}

fn tunables_profile_allowed(current: &str) -> bool {
    legionix_core::profile::allows_attribute_writes(current)
}

fn fan_curve_profile_error(current: &str) -> String {
    format!("fan curve requires the custom profile (current: {current})")
}

fn to_fdo(e: legionix_core::Error) -> fdo::Error {
    fdo::Error::Failed(e.to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        fan_curve_profile_allowed, fan_curve_profile_error, identity_matches_observed,
        parse_proc_stat_parent, parse_proc_stat_start_time, parse_proc_status_uid,
        process_is_self_or_ancestor_by, tunable_outcomes_complete, tunables_profile_allowed,
        validate_requested_attribute,
    };
    use legionix_core::gpu::DgpuConsumerIdentity;

    #[test]
    fn fan_curve_accepts_only_exact_custom_profile() {
        assert!(fan_curve_profile_allowed("custom"));
        assert!(!fan_curve_profile_allowed("max-power"));
        assert!(!fan_curve_profile_allowed("performance"));

        let message = fan_curve_profile_error("performance");
        assert!(message.contains("custom"));
        assert!(message.contains("performance"));
    }

    #[test]
    fn proc_identity_parsers_handle_spaces_and_parentheses_in_comm() {
        let mut fields = vec!["S", "7"];
        fields.extend(std::iter::repeat_n("0", 17));
        fields.push("12345");
        let stat = format!("42 (worker (gpu)) {}", fields.join(" "));
        assert_eq!(parse_proc_stat_parent(&stat), Some(7));
        assert_eq!(parse_proc_stat_start_time(&stat), Some(12345));
        assert_eq!(
            parse_proc_status_uid("Name:\tx\nUid:\t1000\t1001\t1001\t1001\n"),
            Some(1000)
        );
    }

    #[test]
    fn complete_process_identity_rejects_each_stale_dimension() {
        let identity = DgpuConsumerIdentity {
            boot_id: "boot-a".into(),
            root_pid: 42,
            start_time_ticks: 12345,
            uid: 1000,
        };
        assert!(identity_matches_observed(
            &identity,
            Some("boot-a"),
            Some((12345, 1000))
        ));
        assert!(!identity_matches_observed(
            &identity,
            Some("boot-b"),
            Some((12345, 1000))
        ));
        assert!(!identity_matches_observed(
            &identity,
            Some("boot-a"),
            Some((12346, 1000))
        ));
        assert!(!identity_matches_observed(
            &identity,
            Some("boot-a"),
            Some((12345, 0))
        ));
        assert!(!identity_matches_observed(&identity, None, None));
    }

    #[test]
    fn caller_or_ancestor_selector_is_always_protected() {
        let parent_of = |pid| match pid {
            40 => Some(30),
            30 => Some(20),
            20 => Some(1),
            1 => Some(0),
            _ => None,
        };
        assert!(process_is_self_or_ancestor_by(40, 40, parent_of));
        assert!(process_is_self_or_ancestor_by(20, 40, parent_of));
        assert!(!process_is_self_or_ancestor_by(99, 40, parent_of));
    }

    #[test]
    fn caller_ancestry_uncertainty_fails_closed() {
        assert!(process_is_self_or_ancestor_by(10, 40, |_| None));
        assert!(process_is_self_or_ancestor_by(10, 40, |pid| {
            Some(if pid == 40 { 30 } else { 40 })
        }));
        assert!(process_is_self_or_ancestor_by(10, 40, |pid| {
            Some(pid.saturating_add(1))
        }));
    }

    #[test]
    fn tunables_follow_the_verified_exact_custom_policy() {
        assert!(tunables_profile_allowed("custom"));
        assert!(!tunables_profile_allowed("max-power"));
        assert!(!tunables_profile_allowed("performance"));
    }

    #[test]
    fn profile_state_requires_one_applied_outcome_per_requested_tunable() {
        let requested = BTreeMap::from([("ppt_pl1_spl".into(), 45), ("gpu_temp".into(), 80)]);
        let complete = vec![
            serde_json::json!({"attr":"ppt_pl1_spl","value":45,"status":"applied"}),
            serde_json::json!({"attr":"gpu_temp","value":80,"status":"applied"}),
        ];
        assert!(tunable_outcomes_complete(&requested, &complete));

        let skipped = vec![
            serde_json::json!({"attr":"ppt_pl1_spl","value":45,"status":"applied"}),
            serde_json::json!({"attr":"gpu_temp","value":80,"status":"skipped"}),
        ];
        assert!(!tunable_outcomes_complete(&requested, &skipped));

        let duplicate = vec![
            serde_json::json!({"attr":"ppt_pl1_spl","value":45,"status":"applied"}),
            serde_json::json!({"attr":"ppt_pl1_spl","value":45,"status":"applied"}),
        ];
        assert!(!tunable_outcomes_complete(&requested, &duplicate));
        let wrong_value = vec![
            serde_json::json!({"attr":"ppt_pl1_spl","value":44,"status":"applied"}),
            serde_json::json!({"attr":"gpu_temp","value":80,"status":"applied"}),
        ];
        assert!(!tunable_outcomes_complete(&requested, &wrong_value));
        assert!(!tunable_outcomes_complete(&requested, &[]));
    }

    #[test]
    fn profile_state_rejects_clamping_before_any_profile_write() {
        let attribute = legionix_core::attributes::Attribute {
            name: "ppt_pl1_spl".into(),
            display_name: String::new(),
            current: 40,
            min: 10,
            max: 80,
            default: 40,
            increment: Some(5),
        };
        assert!(validate_requested_attribute(&attribute, 45).is_ok());
        assert!(validate_requested_attribute(&attribute, 46).is_err());
        assert!(validate_requested_attribute(&attribute, 90).is_err());
    }
}

/// Root-owned operations must not disappear into the transient journal: this
/// is the process that owns WMI writes, firmware attributes, module changes,
/// and polkit decisions. Keep a small, rotated support log alongside the
/// journal so a user can attach the actual system-side outcome.
fn init_logging() {
    use flexi_logger::{Cleanup, Criterion, Duplicate, FileSpec, Logger, Naming, WriteMode};

    let dir = std::path::Path::new("/var/log/legionix");
    if let Err(e) = std::fs::create_dir_all(dir) {
        eprintln!("legionixd: cannot create {}: {e}", dir.display());
    }

    let spec = std::env::var("RUST_LOG").unwrap_or_else(|_| "info,zbus=warn,tracing=warn".into());
    let logger = Logger::try_with_str(&spec).and_then(|logger| {
        logger
            .log_to_file(
                FileSpec::default()
                    .directory(dir)
                    .basename("legionixd")
                    .suppress_timestamp(),
            )
            .rotate(
                Criterion::Size(2 * 1024 * 1024),
                Naming::NumbersDirect,
                Cleanup::KeepLogFiles(5),
            )
            // systemd/journalctl remains the live stream; the file is the
            // durable support artifact.
            .duplicate_to_stderr(Duplicate::All)
            .write_mode(WriteMode::Direct)
            .format(flexi_logger::detailed_format)
            .start()
    });
    match logger {
        Ok(_) => log::info!("logging to {}", dir.display()),
        Err(e) => eprintln!("legionixd: file logger unavailable ({e}); using stderr/journal"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_logging();

    match std::env::args().nth(1).as_deref() {
        Some("--gpu-reconcile-boot") => {
            let report = gpu_service().reconcile_boot();
            for action in &report.actions {
                log::warn!(
                    "GPU reconciliation repaired configuration: {}",
                    action.detail
                );
            }
            for warning in &report.warnings {
                log::warn!("GPU reconciliation degraded: {warning}");
            }
            if let Some(verdict) = &report.expectation {
                log::info!("GPU reconciliation mode verdict: {verdict:?}");
            }
            log::info!(
                "GPU reconciliation complete: actions={}; warnings={}",
                report.actions.len(),
                report.warnings.len()
            );
            return Ok(());
        }
        Some(argument) => {
            return Err(format!("unknown legionixd argument: {argument}").into());
        }
        None => {}
    }

    legionix_core::diagnostics::log_startup_inventory("legionixd");
    refresh_cpu_power_limit_cache_best_effort("startup");

    zbus::block_on(async {
        let connection = connection::Connection::system().await?;
        let authority = AuthorityProxy::new(&connection).await?;
        let dbus = DBusProxy::new(&connection).await?;

        let _conn = connection::Builder::system()?
            .name("dev.legionix")?
            .serve_at(
                "/dev/legionix",
                Service {
                    authority,
                    dbus,
                    mutation_lock: Arc::new(Mutex::new(())),
                    telemetry_cache: Arc::new(Mutex::new(TelemetryCache::default())),
                },
            )?
            .build()
            .await?;

        log::info!(
            "legionixd v{} serving dev.legionix on the system bus",
            legionix_core::BUILD_VERSION
        );
        std::future::pending::<()>().await;
        Ok(())
    })
}
