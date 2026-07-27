//! legionixd — system daemon exposing Legion controls on the system D-Bus.
//!
//! Service: `dev.legionix`, object `/dev/legionix`. Read methods are open;
//! write methods require polkit authorization for `dev.legionix.manage`
//! (active local sessions are allowed without a password by the shipped policy).

use zbus::message::Header;
use zbus::{connection, fdo, interface};
use zbus_polkit::policykit1::{AuthorityProxy, CheckAuthorizationFlags, Subject};

use legionix_core::{attributes, preset, profile::ProfileInterface, profile_tuning, sensors};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const ACTION_ID: &str = "dev.legionix.manage";

struct Service {
    authority: AuthorityProxy<'static>,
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
        let subject = Subject::new_for_message_header(header)
            .map_err(|e| fdo::Error::AuthFailed(format!("bad caller: {e}")))?;
        let result = self
            .authority
            .check_authorization(
                &subject,
                ACTION_ID,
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
    if applied {
        log::info!("D-Bus ApplyProfileState result: {response}");
    } else {
        log::warn!("D-Bus ApplyProfileState result: {response}");
    }
    Ok(response)
}

fn set_gpu_mode_locked(
    mutation_lock: Arc<Mutex<()>>,
    mode: legionix_core::wmi_bridge::GpuMode,
) -> fdo::Result<()> {
    let _mutation = mutation_lock
        .lock()
        .map_err(|_| fdo::Error::Failed("hardware mutation lock poisoned".into()))?;
    log::info!("D-Bus SetGpuMode request: mode={mode:?}");
    match legionix_core::wmi_bridge::set_gpu_mode(mode) {
        Ok(()) => {
            log::info!("D-Bus SetGpuMode result: mode={mode:?}; applied=true");
            Ok(())
        }
        Err(error) => {
            log::warn!("D-Bus SetGpuMode result: mode={mode:?}; applied=false; error={error}");
            Err(to_fdo(error))
        }
    }
}

#[interface(name = "dev.legionix.Manager1")]
impl Service {
    /// Full status as JSON: profile, choices, sensors, tunables.
    fn status(&self) -> fdo::Result<String> {
        // Keep a read snapshot coherent with module/WMI mutations. Without
        // this lock the JSON can combine pre-change GPU topology with
        // post-change module or firmware state.
        let _mutation = self.lock_mutations()?;
        let iface = ProfileInterface::discover().map_err(to_fdo)?;
        let value = serde_json::json!({
            "profile": iface.current().map_err(to_fdo)?,
            "choices": iface.choices,
            "sensors": sensors::snapshot().map_err(to_fdo)?,
            "attributes": attributes::list().unwrap_or_default(),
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
        blocking::unblock(move || {
            let _mutation = mutation_lock
                .lock()
                .map_err(|_| fdo::Error::Failed("hardware mutation lock poisoned".into()))?;
            let applied = profile_tuning::apply(requested).map_err(to_fdo)?;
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
        let result = iface.set(&profile).map_err(to_fdo);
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
        blocking::unblock(move || apply_profile_state_locked(mutation_lock, profile, attrs, curve))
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
        let result = attributes::set(&name, value).map_err(to_fdo);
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

    /// Firmware-probed GPU working-mode switch (0=Hybrid, 1=iGPU-only,
    /// 2=Auto, 3=dGPU-only). The HAL rejects values not advertised by the
    /// current firmware; this is intentionally not a model-specific list.
    async fn set_gpu_mode(&self, #[zbus(header)] header: Header<'_>, mode: u32) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let m = legionix_core::wmi_bridge::GpuMode::from_raw(mode)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("bad gpu_mode {mode}")))?;
        log::info!("D-Bus SetGpuMode accepted: raw={mode}; mode={m:?}");
        let mutation_lock = Arc::clone(&self.mutation_lock);
        blocking::unblock(move || set_gpu_mode_locked(mutation_lock, m)).await
    }

    /// Fire the firmware "deactivate discrete GPU" hint — BIOS suspends
    /// the dGPU if nothing is using it right now. Idempotent.
    async fn deactivate_dgpu(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus DeactivateDgpu request");
        let result = legionix_core::wmi_bridge::deactivate_dgpu().map_err(to_fdo);
        match &result {
            Ok(()) => log::info!("D-Bus DeactivateDgpu result: WMI request delivered"),
            Err(e) => log::warn!("D-Bus DeactivateDgpu result: failed; error={e}"),
        }
        result
    }

    /// Store/remove system iGPU-primary intent, then reconcile Xorg and
    /// Mutter/GDM policy against the current display topology.
    async fn set_xorg_igpu_primary(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetXorgIgpuPrimary request: enabled={enabled}");
        let result = legionix_core::compositor::set_xorg_igpu_primary(enabled)
            .map_err(|e| fdo::Error::Failed(e.to_string()));
        match &result {
            Ok(()) => {
                log::info!("D-Bus SetXorgIgpuPrimary result: enabled={enabled}; applied=true")
            }
            Err(e) => log::warn!(
                "D-Bus SetXorgIgpuPrimary result: enabled={enabled}; applied=false; error={e}"
            ),
        }
        result
    }

    /// Send SIGTERM to every process holding an fd on `/dev/nvidia*`.
    /// Returns the PIDs actually signalled. Callers typically pair this
    /// with `deactivate_dgpu` — BIOS refuses to power the dGPU down while
    /// consumers exist, so we clear the blockers first.
    async fn kill_dgpu_consumers(
        &self,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<Vec<u32>> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus KillDgpuConsumers request");
        let pids = legionix_core::gpu::kill_dgpu_consumers();
        log::info!("D-Bus KillDgpuConsumers result: signalled_pids={pids:?}");
        Ok(pids)
    }

    /// Physically remove the NVIDIA driver from the kernel — the
    /// hardest form of "deactivate", makes /dev/nvidia* disappear so
    /// no app can even open the device. Runtime, no reboot; reverse
    /// via `load_nvidia_modules`. Refuses if rmmod hits EBUSY (a
    /// consumer we couldn't kill still holds an fd).
    async fn unload_nvidia_modules(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus UnloadNvidiaModules request");
        let result = legionix_core::gpu::unload_nvidia_modules()
            .map_err(|e| fdo::Error::Failed(e.to_string()));
        match &result {
            Ok(()) => log::info!("D-Bus UnloadNvidiaModules result: applied=true"),
            Err(e) => log::warn!("D-Bus UnloadNvidiaModules result: applied=false; error={e}"),
        }
        result
    }

    async fn load_nvidia_modules(&self, #[zbus(header)] header: Header<'_>) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus LoadNvidiaModules request");
        let result = legionix_core::gpu::load_nvidia_modules()
            .map_err(|e| fdo::Error::Failed(e.to_string()));
        match &result {
            Ok(()) => log::info!("D-Bus LoadNvidiaModules result: applied=true"),
            Err(e) => log::warn!("D-Bus LoadNvidiaModules result: applied=false; error={e}"),
        }
        result
    }

    /// Persistent, DE-agnostic Nvidia disable via
    /// `/etc/modprobe.d/legionix-nvidia-blacklist.conf`. On next boot
    /// the driver never loads, PCIe root port stays in D3cold from the
    /// start — no compositor probes, no cef_server holders, nothing.
    /// Effective only after reboot; runtime state unchanged.
    async fn set_nvidia_boot_blacklisted(
        &self,
        #[zbus(header)] header: Header<'_>,
        enabled: bool,
    ) -> fdo::Result<()> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus SetNvidiaBootBlacklisted request: enabled={enabled}");
        let result = legionix_core::gpu::set_nvidia_boot_blacklisted(enabled)
            .map_err(|e| fdo::Error::Failed(e.to_string()));
        match &result {
            Ok(()) => {
                log::info!("D-Bus SetNvidiaBootBlacklisted result: enabled={enabled}; applied=true")
            }
            Err(e) => log::warn!(
                "D-Bus SetNvidiaBootBlacklisted result: enabled={enabled}; applied=false; error={e}"
            ),
        }
        result
    }

    /// Respawn every dGPU consumer on the iGPU (SIGTERM + relaunch with
    /// NVIDIA PRIME env stripped). Less destructive than a raw kill —
    /// apps come back on the iGPU instead of just going away — but the
    /// respawn is best-effort (wrapper scripts and cwd may not survive).
    async fn restart_dgpu_consumers_on_igpu(
        &self,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<Vec<u32>> {
        self.authorize(&header).await?;
        let _mutation = self.lock_mutations()?;
        log::info!("D-Bus RestartDgpuConsumersOnIgpu request");
        let pids = legionix_core::gpu::restart_dgpu_consumers_on_igpu();
        log::info!("D-Bus RestartDgpuConsumersOnIgpu result: signalled_pids={pids:?}");
        Ok(pids)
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

        let outcomes = apply_tunable_map(attrs);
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
        fan_curve_profile_allowed, fan_curve_profile_error, tunable_outcomes_complete,
        tunables_profile_allowed, validate_requested_attribute,
    };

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
        Some("--gpu-guard-boot") => {
            let report = legionix_core::gpu_guard::run_boot_guard(false)?;
            for action in &report.actions {
                log::warn!("GPU boot guard repaired configuration: {action}");
            }
            for warning in &report.warnings {
                log::warn!("GPU boot guard degraded: {warning}");
            }
            log::info!(
                "GPU boot guard complete: changed={}; actions={}; warnings={}",
                report.changed(),
                report.actions.len(),
                report.warnings.len()
            );
            return Ok(());
        }
        Some("--gpu-guard-check") => {
            let report = legionix_core::gpu_guard::run_boot_guard(true)?;
            for action in &report.actions {
                println!("{action}");
            }
            for warning in &report.warnings {
                eprintln!("warning: {warning}");
            }
            return Ok(());
        }
        Some(argument) => {
            return Err(format!("unknown legionixd argument: {argument}").into());
        }
        None => {}
    }

    legionix_core::diagnostics::log_startup_inventory("legionixd");

    zbus::block_on(async {
        let connection = connection::Connection::system().await?;
        let authority = AuthorityProxy::new(&connection).await?;

        let _conn = connection::Builder::system()?
            .name("dev.legionix")?
            .serve_at(
                "/dev/legionix",
                Service {
                    authority,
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
