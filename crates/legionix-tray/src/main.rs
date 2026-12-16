//! Standalone tray process.
//!
//! Owns the StatusNotifierItem icon and menu; talks to legionixd via zbus
//! for platform-profile switching; spawns / activates `legionix-gui` on
//! click. Independent of Slint — a couple of MB resident, ~zero CPU while
//! idle, so it can autostart on login without punishing the memory budget
//! that the GUI would otherwise cost 24/7.

mod automation;
mod collection;
mod dial;
mod gui;
mod render;
mod segdigits;
mod single_instance;
mod theme;

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::Sender,
    },
    thread,
    time::Duration,
};

use legionix_core::firmware::events::{EventSource, FirmwareEvent};
use legionix_core::i18n::Lang;
use legionix_core::t;
use legionix_core::{
    GuiConfig, attributes, gui_config::ProfileTarget, preset, profile::allows_attribute_writes,
    sensors,
};

legionix_core::init!();

struct LegionixTray {
    temp: i64,
    /// Primary exposed fan only. The tray is a thermal-load summary, not a
    /// full telemetry dashboard; the main UI shows every fan channel.
    fan_rpm: i64,
    fan_label: String,
    fan_is_cpu: bool,
    fan_frac: f32,
    cpu_freq_mhz: Option<i64>,
    cpu_power_w: Option<f32>,
    profile: String,
    choices: Vec<String>,
    lang: Lang,
    active_preset: String,
    preset_color: Option<[u8; 3]>,
    icon_style: render::IconStyle,
    /// Menu switches go through the same serialized executor as the
    /// automations, so a manual choice is always the last write and can
    /// never be raced by a queued automation switch.
    switch_tx: std::sync::mpsc::Sender<SwitchRequest>,
    manual_epoch: Arc<AtomicU64>,
    request_seq: Arc<AtomicU64>,
}

struct TrayControl {
    handle: ksni::Handle<LegionixTray>,
}

#[zbus::interface(name = "dev.legionix.Tray1")]
impl TrayControl {
    async fn refresh_icon_style(&self) -> zbus::fdo::Result<String> {
        let config = GuiConfig::load();
        let value = config.tray_icon_style;
        let style = render::IconStyle::from_config(&value);
        self.handle
            .update(move |tray| tray.icon_style = style)
            .await
            .ok_or_else(|| zbus::fdo::Error::Failed("tray service is shutting down".into()))?;
        log::info!("tray icon style refreshed from shared config: {value}");
        Ok(value)
    }
}

impl ksni::Tray for LegionixTray {
    fn id(&self) -> String {
        "legionix".into()
    }

    fn title(&self) -> String {
        "legionix".into()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        gui::open_window();
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        // Query the portal once per complete SNI pixmap batch. Calling it from
        // render_icon used to spawn one portal thread for every advertised
        // size on each telemetry update.
        let light_scheme = theme::current_scheme() == 1;
        render::SIZES
            .iter()
            .map(|&s| {
                render::render_icon_with_custom(
                    self.icon_style,
                    s,
                    self.temp,
                    self.fan_frac,
                    &self.profile,
                    light_scheme,
                    self.preset_color,
                )
            })
            .collect()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let code = self.lang.code();
        let profile_display = {
            let key = format!("profile.{}", self.profile);
            let tr = t!(&key, locale = code);
            if tr == key {
                self.profile.clone()
            } else {
                tr.into_owned()
            }
        };
        let label = t!("card.platform_profile", locale = code);
        let show_preset =
            !self.active_preset.is_empty() && allows_attribute_writes(self.profile.as_str());
        let profile_line = if show_preset {
            format!("{label}: {}", self.active_preset)
        } else {
            format!("{label}: {profile_display}")
        };
        let mut cpu_bits: Vec<String> = vec![format!("{}°C", self.temp)];
        if let Some(freq) = self.cpu_freq_mhz {
            cpu_bits.push(format!("{freq} MHz"));
        }
        if let Some(pw) = self.cpu_power_w {
            cpu_bits.push(format!("{pw:.0} W"));
        }
        let fan_label = if self.fan_label.is_empty() {
            t!("card.fan_n", locale = code, n = 1).into_owned()
        } else {
            self.fan_label.clone()
        };
        let stats_line = tray_stats_line(&cpu_bits, &fan_label, self.fan_rpm, self.fan_is_cpu);
        let description = format!("{profile_line}\nv{}", legionix_core::BUILD_VERSION);
        ksni::ToolTip {
            title: stats_line,
            description,
            icon_name: String::new(),
            icon_pixmap: vec![],
        }
    }

    fn menu(&self) -> Vec<ksni::menu::MenuItem<Self>> {
        use ksni::menu::*;
        let mut items: Vec<MenuItem<Self>> = Vec::new();

        items.push(
            StandardItem {
                label: tray_open_menu_label(self.lang.code()),
                activate: Box::new(|_tray: &mut Self| gui::open_window()),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);

        for choice in &self.choices {
            let c = choice.clone();
            let display = tray_profile_menu_label(choice, &self.active_preset, self.lang.code());
            let label = if *choice == self.profile {
                format!("● {display}")
            } else {
                format!("   {display}")
            };
            if choice == "custom" {
                items.push(
                    StandardItem {
                        label,
                        activate: Box::new(|tray: &mut Self| {
                            enqueue_active_custom_preset(tray);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
                let Ok(store) = preset::Store::load() else {
                    continue;
                };
                if store.presets.is_empty() {
                    continue;
                }
                let submenu = store
                    .presets
                    .into_iter()
                    .map(|preset| {
                        let preset_name = preset.name;
                        let selected =
                            self.profile == "custom" && self.active_preset == preset_name;
                        StandardItem {
                            label: if selected {
                                format!("● {preset_name}")
                            } else {
                                format!("   {preset_name}")
                            },
                            activate: Box::new(move |tray: &mut Self| {
                                enqueue_manual_target(
                                    tray,
                                    ProfileTarget::new("custom", preset_name.clone()),
                                );
                            }),
                            ..Default::default()
                        }
                        .into()
                    })
                    .collect();
                items.push(
                    SubMenu {
                        label: format!("   {}", tray_preset_menu_label(self.lang.code())),
                        submenu,
                        ..Default::default()
                    }
                    .into(),
                );
                continue;
            }
            items.push(
                StandardItem {
                    label,
                    activate: Box::new(move |tray: &mut Self| {
                        enqueue_manual_target(tray, ProfileTarget::new(c.clone(), ""));
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(MenuItem::Separator);
        let code = self.lang.code();
        let style_item = |label_key: &str, style: render::IconStyle, current: render::IconStyle| {
            let display = t!(label_key, locale = code).into_owned();
            let label = if style == current {
                format!("● {display}")
            } else {
                format!("   {display}")
            };
            StandardItem {
                label,
                activate: Box::new(move |tray: &mut Self| {
                    match GuiConfig::update(|config| {
                        config.tray_icon_style = style.config_value().to_string();
                    }) {
                        Ok(config) => {
                            tray.icon_style =
                                render::IconStyle::from_config(&config.tray_icon_style);
                        }
                        Err(error) => {
                            log::warn!("tray: icon style persistence failed: {error}");
                        }
                    }
                }),
                ..Default::default()
            }
            .into()
        };
        items.push(
            SubMenu {
                label: t!("tray.icon_style", locale = self.lang.code()).into_owned(),
                submenu: render::IconStyle::ALL
                    .into_iter()
                    .map(|style| style_item(style.label_key(), style, self.icon_style))
                    .collect(),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: t!("tray.quit", locale = self.lang.code()).into_owned(),
                activate: Box::new(|_tray: &mut Self| {
                    gui::kill_gui();
                    std::process::exit(0);
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

fn tray_stats_line(cpu_bits: &[String], fan_label: &str, fan_rpm: i64, fan_is_cpu: bool) -> String {
    let rpm = if fan_is_cpu {
        format!("{fan_rpm} RPM")
    } else {
        format!("{fan_label} {fan_rpm} RPM")
    };
    format!("CPU {} · {rpm}", cpu_bits.join(" · "))
}

fn tray_open_menu_label(locale: &str) -> String {
    t!("tray.open", locale = locale).into_owned()
}

fn enqueue_manual_target(tray: &mut LegionixTray, target: ProfileTarget) {
    // Increment before enqueueing. Automatic requests carry the tick's older
    // epoch and are cancelled even if they were queued later.
    let epoch = tray.manual_epoch.fetch_add(1, Ordering::AcqRel) + 1;
    enqueue_manual_target_at_epoch(tray, target, epoch);
}

fn enqueue_manual_target_at_epoch(tray: &mut LegionixTray, target: ProfileTarget, epoch: u64) {
    let config = GuiConfig::load();
    let state = match target_profile_state(&target, &tray.profile, &config) {
        Ok(state) => state,
        Err(error) => {
            log::warn!("tray: cannot capture manual profile state: {error}");
            return;
        }
    };
    if tray
        .switch_tx
        .send(SwitchRequest {
            request_id: next_request_id(&tray.request_seq),
            profile: state.profile,
            preset: (!target.preset.is_empty()).then_some(target.preset),
            attrs: state.attrs,
            fan_curve: state.fan_curve,
            kind: RequestKind::Manual,
            manual_epoch: epoch,
            power_epoch: 0,
        })
        .is_err()
    {
        log::warn!("tray: profile executor stopped before manual request");
    }
}

fn enqueue_active_custom_preset(tray: &mut LegionixTray) {
    // Manual intent wins from the instant the parent item is clicked, before
    // resolving the preset or reading capabilities.
    let epoch = tray.manual_epoch.fetch_add(1, Ordering::AcqRel) + 1;
    match active_custom_target() {
        Ok(target) => enqueue_manual_target_at_epoch(tray, target, epoch),
        Err(error) => log::warn!("tray: cannot resolve active Custom preset: {error}"),
    }
}

fn active_custom_target() -> Result<ProfileTarget, String> {
    let store =
        preset::Store::load().map_err(|error| format!("cannot load preset store: {error}"))?;
    active_custom_target_from(&store)
}

fn active_custom_target_from(store: &preset::Store) -> Result<ProfileTarget, String> {
    let selected = store.selected().or_else(|| {
        (store.presets.len() == 1)
            .then(|| store.find("Default"))
            .flatten()
    });
    selected
        .map(|preset| ProfileTarget::new("custom", preset.name.clone()))
        .ok_or_else(|| "no active preset is available".into())
}

fn tray_sample() -> sensors::TraySample {
    if let Some(proxy) = legionix_client::connect()
        && let Ok(json) = proxy.telemetry()
        && let Ok(snapshot) = serde_json::from_str::<sensors::Snapshot>(&json)
    {
        return sensors::TraySample {
            cpu_temp_c: snapshot.cpu_temp_c,
            fans: snapshot.fans,
            fan_readings: snapshot.fan_readings,
            fan_max_rpm: snapshot.fan_max_rpm,
            cpu_freq_mhz: snapshot.cpu_freq_mhz,
            cpu_power_w: snapshot.cpu_power_w,
            ac_online: snapshot.ac_online,
        };
    }
    sensors::tray_sample().unwrap_or_default()
}

/// One profile switch handed to the serialized executor thread.
struct SwitchRequest {
    request_id: u64,
    profile: String,
    /// Exact Custom preset chosen by the user or automation, if any.
    preset: Option<String>,
    /// Immutable state captured when ordering was decided. The executor never
    /// reloads a mutable preset store later.
    attrs: BTreeMap<String, i64>,
    fan_curve: Option<Vec<u8>>,
    kind: RequestKind,
    manual_epoch: u64,
    /// Power-source generation captured when this request was ordered.
    /// The executor drops a queued power request after a newer AC edge.
    power_epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestKind {
    Manual,
    Startup,
    Process,
    Power,
}

fn automatic_request_is_stale(
    request: &SwitchRequest,
    manual_epoch: u64,
    power_epoch: u64,
) -> bool {
    (request.kind != RequestKind::Manual && request.manual_epoch != manual_epoch)
        || (request.kind == RequestKind::Power && request.power_epoch != power_epoch)
}

struct SwitchResult {
    request_id: u64,
    kind: RequestKind,
    profile: String,
    preset: Option<String>,
    outcome: automation::SwitchOutcome,
}

/// Subscribe to the normalized firmware event stream. Raw sysfs/WMI parsing
/// lives in legionix-core; this process only consumes typed events.
fn spawn_firmware_event_listener(events: Sender<FirmwareEvent>) {
    thread::Builder::new()
        .name("legionix-profile-events".into())
        .spawn(move || {
            let mut source = match EventSource::open() {
                Ok(source) => source,
                Err(error) => {
                    log::debug!("platform-profile event listener unavailable: {error}");
                    return;
                }
            };
            loop {
                let event = match source.wait_next() {
                    Ok(event) => event,
                    Err(error) => {
                        log::debug!("firmware event source stopped: {error}");
                        return;
                    }
                };
                if events.send(event).is_err() {
                    return;
                }
            }
        })
        .ok();
}

#[derive(Clone)]
struct ProfileState {
    profile: String,
    attrs: BTreeMap<String, i64>,
    fan_curve: Option<Vec<u8>>,
}

#[derive(Default)]
struct PowerAutomation {
    observed: Option<bool>,
    pending: Option<ProfileTarget>,
    in_flight: Option<(u64, ProfileTarget)>,
    firmware_profile_before_edge: Option<String>,
    awaiting_firmware_profile: bool,
    firmware_wait_ticks: u8,
    retry_failures: u8,
    retry_cooldown_ticks: u8,
}

const POWER_SOURCE_FIRMWARE_WAIT_TICKS: u8 = 10;

impl PowerAutomation {
    fn on_firmware_event(&mut self, event: &FirmwareEvent) {
        if let Some(profile) = event.platform_profile() {
            self.observe_firmware_profile(profile);
        }
    }

    /// Returns true only for a real edge (not the initial baseline sample).
    fn observe(&mut self, ac: bool, config: &GuiConfig, choices: &[String]) -> bool {
        let changed = self.observed.is_some_and(|previous| previous != ac);
        if changed {
            let target = if ac {
                config.profile_on_ac_target()
            } else {
                config.profile_on_battery_target()
            };
            self.pending =
                (target.is_enabled() && choices.contains(&target.profile)).then_some(target);
            // A newer edge invalidates both a queued request and its eventual
            // completion. The shared executor independently checks the edge
            // generation before touching hardware.
            self.in_flight = None;
            self.reset_retry();
        }
        self.observed = Some(ac);
        changed
    }

    /// Consume an AC sample only while the daemon supplied the profile
    /// observation that makes a transition actionable.  Advancing
    /// `observed` from a telemetry-only sample would otherwise lose an edge
    /// that occurred during a transient typed-API outage: once the daemon
    /// recovers, the next identical sample would look like a baseline rather
    /// than the transition that still needs applying.
    fn observe_authoritative(
        &mut self,
        profile_state_available: bool,
        ac: bool,
        config: &GuiConfig,
        choices: &[String],
    ) -> bool {
        if profile_state_available {
            self.observe(ac, config, choices)
        } else {
            false
        }
    }

    /// Arm the power transition behind the profile that was visible before
    /// the AC edge. The firmware owns the first profile change; Legionix must
    /// not overwrite it with a fixed sleep-based guess.
    fn wait_for_firmware_profile(&mut self, before_profile: &str) {
        self.firmware_profile_before_edge = Some(before_profile.to_owned());
        self.awaiting_firmware_profile = true;
        self.firmware_wait_ticks = POWER_SOURCE_FIRMWARE_WAIT_TICKS;
    }

    fn observe_firmware_profile(&mut self, current_profile: &str) {
        if self.awaiting_firmware_profile
            && !current_profile.is_empty()
            && current_profile != "?"
            && self
                .firmware_profile_before_edge
                .as_deref()
                .is_some_and(|before| before != current_profile)
        {
            self.awaiting_firmware_profile = false;
            self.firmware_profile_before_edge = None;
            self.firmware_wait_ticks = 0;
            self.reset_retry();
        }
    }

    fn request(&mut self, current: &str, request_id: u64) -> Option<ProfileTarget> {
        if self.in_flight.is_some() {
            return None;
        }
        if self.awaiting_firmware_profile {
            if self.firmware_wait_ticks > 0 {
                self.firmware_wait_ticks -= 1;
                return None;
            }
            // Firmware did not publish a distinct platform profile within
            // the bounded window. Do not strand power automation forever;
            // proceed with the configured Legionix target once.
            self.awaiting_firmware_profile = false;
            self.firmware_profile_before_edge = None;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|target| target.profile == current && target.preset.is_empty())
        {
            self.pending = None;
            self.reset_retry();
            return None;
        }
        if self.retry_cooldown_ticks > 0 {
            self.retry_cooldown_ticks -= 1;
            return None;
        }
        let target = self.pending.clone()?;
        self.in_flight = Some((request_id, target.clone()));
        Some(target)
    }

    fn confirm(&mut self, request_id: u64, outcome: automation::SwitchOutcome) {
        if !self
            .in_flight
            .as_ref()
            .is_some_and(|(bound, _)| *bound == request_id)
        {
            return;
        }
        let completed = self.in_flight.take().map(|(_, target)| target);
        if outcome == automation::SwitchOutcome::Applied
            && self.pending.as_ref() == completed.as_ref()
        {
            self.pending = None;
            self.reset_retry();
        } else if self.pending.as_ref() == completed.as_ref() {
            // A missing capability, sleeping dGPU or temporarily incompatible
            // daemon must not turn one AC edge into a write every refresh tick.
            // Keep the transition pending, but back off to at most one retry
            // per 51 seconds (16 skipped three-second ticks).
            self.retry_failures = self.retry_failures.saturating_add(1);
            self.retry_cooldown_ticks =
                1u8 << u32::from(self.retry_failures.saturating_sub(1).min(4));
        }
    }

    fn take_pending(&mut self) -> Option<ProfileTarget> {
        if self.awaiting_firmware_profile {
            return None;
        }
        self.in_flight = None;
        self.reset_retry();
        self.pending.take()
    }

    fn manual_override(&mut self, current_ac: Option<bool>) {
        self.pending = None;
        self.in_flight = None;
        self.firmware_profile_before_edge = None;
        self.awaiting_firmware_profile = false;
        self.firmware_wait_ticks = 0;
        self.reset_retry();
        if let Some(ac) = current_ac {
            // Rebase the edge detector on the sample visible with the manual
            // action. Otherwise an AC edge that happened just before the
            // click but is first sampled now would be queued after it.
            self.observed = Some(ac);
        }
    }

    fn reset_retry(&mut self) {
        self.retry_failures = 0;
        self.retry_cooldown_ticks = 0;
    }
}

fn next_request_id(sequence: &AtomicU64) -> u64 {
    sequence.fetch_add(1, Ordering::Relaxed) + 1
}

fn authoritative_custom_curve() -> Result<Option<Vec<u8>>, String> {
    match legionix_core::wmi_bridge::get_fan_curve() {
        Ok(curve) => Ok(Some(curve.to_vec())),
        Err(legionix_core::Error::NotFound(_)) | Err(legionix_core::Error::NotSupported(_)) => {
            Ok(None)
        }
        Err(legionix_core::Error::Read { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(None)
        }
        Err(error) => Err(format!("cannot snapshot current fan curve: {error}")),
    }
}

fn available_tunables() -> Result<Vec<legionix_core::attributes::Attribute>, String> {
    match attributes::list() {
        Ok(attributes) => Ok(attributes),
        Err(legionix_core::Error::NotFound(_)) => Ok(Vec::new()),
        Err(legionix_core::Error::Read { source, .. })
            if source.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(Vec::new())
        }
        Err(error) => Err(format!("cannot read current tunables: {error}")),
    }
}

fn live_tunable_values() -> Result<BTreeMap<String, i64>, String> {
    available_tunables().map(|attributes| {
        attributes
            .into_iter()
            .map(|attribute| (attribute.name, attribute.current))
            .collect()
    })
}

fn available_preset_attrs(
    stored: &BTreeMap<String, i64>,
    live: &[legionix_core::attributes::Attribute],
) -> BTreeMap<String, i64> {
    stored
        .iter()
        .filter(|(name, _)| live.iter().any(|attribute| attribute.name == name.as_str()))
        .map(|(name, value)| (name.clone(), *value))
        .collect()
}

fn current_profile_state(profile: &str) -> Result<ProfileState, String> {
    if profile == "custom" {
        Ok(ProfileState {
            profile: profile.to_owned(),
            attrs: live_tunable_values()?,
            fan_curve: authoritative_custom_curve()?,
        })
    } else {
        Ok(ProfileState {
            profile: profile.to_owned(),
            attrs: BTreeMap::new(),
            fan_curve: None,
        })
    }
}

fn fresh_active_preset_attrs() -> Result<BTreeMap<String, i64>, String> {
    let live = available_tunables()?;
    if live.is_empty() {
        return Ok(BTreeMap::new());
    }
    let store =
        preset::Store::load().map_err(|error| format!("cannot load preset store: {error}"))?;
    store
        .selected()
        .map(|preset| available_preset_attrs(&preset.attrs, &live))
        .ok_or_else(|| "no selected preset is available".into())
}

fn target_profile_state(
    target: &ProfileTarget,
    current_profile: &str,
    config: &GuiConfig,
) -> Result<ProfileState, String> {
    let custom = target.profile == "custom";
    if !target.preset.is_empty() {
        if !custom {
            return Err(format!(
                "preset {:?} is invalid for non-Custom profile {:?}",
                target.preset, target.profile
            ));
        }
        let store =
            preset::Store::load().map_err(|error| format!("cannot load preset store: {error}"))?;
        let selected = store
            .find(&target.preset)
            .ok_or_else(|| format!("configured preset {:?} does not exist", target.preset))?;
        let live = available_tunables()?;
        let preset_curve = selected
            .fan_table
            .as_deref()
            .map(|levels| {
                legionix_core::gui_config::valid_custom_fan_curve(levels)
                    .map(|curve| curve.to_vec())
                    .ok_or_else(|| format!("preset {:?} has an invalid fan curve", target.preset))
            })
            .transpose()?;
        return Ok(ProfileState {
            profile: target.profile.clone(),
            attrs: available_preset_attrs(&selected.attrs, &live),
            fan_curve: preset_curve.or_else(|| {
                config
                    .verified_custom_fan_curve()
                    .map(|curve| curve.to_vec())
            }),
        });
    }
    if custom && current_profile == "custom" {
        return current_profile_state(&target.profile);
    }
    let fan_curve = if custom {
        config
            .verified_custom_fan_curve()
            .map(|curve| curve.to_vec())
    } else {
        None
    };
    Ok(ProfileState {
        profile: target.profile.clone(),
        attrs: if custom {
            fresh_active_preset_attrs()?
        } else {
            BTreeMap::new()
        },
        fan_curve,
    })
}

fn profile_state_outcome(
    response: &str,
    profile: &str,
    attrs: &BTreeMap<String, i64>,
    fan_curve_requested: bool,
) -> Result<automation::SwitchOutcome, String> {
    let value: serde_json::Value =
        serde_json::from_str(response).map_err(|error| format!("malformed response: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "response is not an object".to_owned())?;
    let applied = object
        .get("applied")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| "response has no boolean applied field".to_owned())?;
    let returned_profile = object
        .get("profile")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "response has no profile".to_owned())?;
    if returned_profile != profile {
        return Err(format!(
            "response profile {returned_profile:?} != requested {profile:?}"
        ));
    }
    let outcomes = object
        .get("tunables")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "response has no tunables array".to_owned())?;
    if outcomes.len() != attrs.len() {
        return Err(format!(
            "response has {} tunable outcomes for {} requests",
            outcomes.len(),
            attrs.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut complete = true;
    for outcome in outcomes {
        let attr = outcome
            .get("attr")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "tunable outcome has no attr".to_owned())?;
        if !attrs.contains_key(attr) || !seen.insert(attr) {
            return Err(format!(
                "unexpected or duplicate tunable outcome for {attr:?}"
            ));
        }
        let value = outcome
            .get("value")
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| format!("tunable outcome for {attr:?} has no value"))?;
        if attrs.get(attr) != Some(&value) {
            return Err(format!(
                "tunable outcome for {attr:?} reports {value}, requested {}",
                attrs[attr]
            ));
        }
        if outcome.get("status").and_then(serde_json::Value::as_str) != Some("applied") {
            complete = false;
        }
    }
    let fan_status = object
        .get("fan_curve")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "response has no fan_curve status".to_owned())?;
    let expected_fan = if fan_curve_requested {
        "applied"
    } else {
        "not_requested"
    };
    if fan_status != expected_fan {
        complete = false;
    }
    let observed_target = object
        .get("observed_profile")
        .and_then(serde_json::Value::as_str)
        == Some(profile);
    if applied && complete && observed_target {
        Ok(automation::SwitchOutcome::Applied)
    } else if observed_target {
        Ok(automation::SwitchOutcome::ProfileOnly)
    } else {
        Ok(automation::SwitchOutcome::Failed)
    }
}

fn failure_outcome_for(profile: &str) -> automation::SwitchOutcome {
    // Do not turn a failed daemon command into a direct sysfs/WMI read. The
    // daemon remains the single authority even while we determine whether a
    // profile-only outcome was observed.
    let observed = platform_profile_state().ok().map(|(current, _)| current);
    profile_outcome_from_observation(profile, observed.as_deref())
}

fn profile_outcome_from_observation(
    requested: &str,
    observed: Option<&str>,
) -> automation::SwitchOutcome {
    if observed == Some(requested) {
        automation::SwitchOutcome::ProfileOnly
    } else {
        automation::SwitchOutcome::Failed
    }
}

/// Read the profile state through the typed daemon boundary. Callers must
/// preserve their safe unknown state on failure; falling back to a local
/// platform read would make the tray a second hardware authority.
fn platform_profile_state() -> Result<(String, Vec<String>), legionix_client::ClientError> {
    let response = legionix_client::connect_typed()?.platform_profile_state()?;
    Ok((response.snapshot.active, response.snapshot.choices))
}

fn switch_profile(request: &SwitchRequest) -> automation::SwitchOutcome {
    let Some(proxy) = legionix_client::connect() else {
        log::warn!("tray: daemon unreachable, cannot switch profile");
        return automation::SwitchOutcome::Failed;
    };
    let attrs_json = if allows_attribute_writes(request.profile.as_str()) {
        match serde_json::to_string(&request.attrs) {
            Ok(json) => json,
            Err(error) => {
                log::warn!("tray: cannot serialize captured tunables: {error}");
                return automation::SwitchOutcome::Failed;
            }
        }
    } else {
        String::new()
    };
    let curve = if request.profile == "custom" {
        request.fan_curve.clone().unwrap_or_default()
    } else {
        Vec::new()
    };
    match proxy.apply_profile_state(&request.profile, &attrs_json, curve.clone()) {
        Ok(response) => {
            match profile_state_outcome(
                &response,
                &request.profile,
                &request.attrs,
                !curve.is_empty(),
            ) {
                Ok(outcome) => outcome,
                Err(error) => {
                    log::warn!("tray: invalid ApplyProfileState response: {error}; raw={response}");
                    failure_outcome_for(&request.profile)
                }
            }
        }
        Err(error) => {
            log::warn!(
                "tray: ApplyProfileState {:?} failed: {error}",
                request.profile
            );
            failure_outcome_for(&request.profile)
        }
    }
}

/// Same resolution the GUI uses: honor the user override in gui.json first,
/// fall back to the system locale detector shipped in legionix-core. This
/// keeps the tray in the same language as the app the user configured.
fn effective_lang(config: &GuiConfig) -> Lang {
    let lang = match config.language.as_str() {
        "uk" => Lang::Uk,
        "en" => Lang::En,
        _ => legionix_core::i18n::detect(),
    };
    legionix_core::i18n::set(lang);
    lang
}

fn tray_profile_menu_label(choice: &str, active_preset: &str, locale: &str) -> String {
    let key = format!("profile.{choice}");
    let translated = t!(&key, locale = locale);
    let display = if translated == key {
        choice.to_owned()
    } else {
        translated.into_owned()
    };
    if choice == "custom" && !active_preset.is_empty() {
        format!("{display} [{active_preset}]")
    } else {
        display
    }
}

fn tray_preset_menu_label(locale: &str) -> String {
    t!("tray.preset", locale = locale).into_owned()
}

fn tray_fan_display_label(
    fan: Option<&sensors::FanReading>,
    all_fans: &[sensors::FanReading],
    locale: &str,
) -> String {
    let Some(fan) = fan else {
        return t!("card.fan_n", locale = locale, n = 1).into_owned();
    };
    match fan.role {
        Some(sensors::FanRole::Cpu) => t!("card.fan_cpu", locale = locale).into_owned(),
        Some(sensors::FanRole::Gpu) => t!("card.fan_gpu", locale = locale).into_owned(),
        Some(sensors::FanRole::Auxiliary) => {
            let position = all_fans
                .iter()
                .position(|candidate| candidate == fan)
                .unwrap_or(0);
            let n = all_fans[..position]
                .iter()
                .filter(|candidate| candidate.role == Some(sensors::FanRole::Auxiliary))
                .count()
                + 1;
            if let Some(id) = fan.firmware_id {
                t!(
                    "card.fan_aux_id",
                    locale = locale,
                    n = n,
                    id = format!("0x{id:08x}")
                )
                .into_owned()
            } else {
                t!("card.fan_aux_n", locale = locale, n = n).into_owned()
            }
        }
        None => {
            if let Some(id) = fan.firmware_id {
                t!(
                    "card.fan_firmware",
                    locale = locale,
                    channel = fan.channel,
                    id = format!("0x{id:08x}")
                )
                .into_owned()
            } else if let Some(label) = fan.driver_label.as_deref() {
                label.to_string()
            } else {
                t!("card.fan_n", locale = locale, n = fan.channel).into_owned()
            }
        }
    }
}

fn persist_active_preset(name: &str) -> Result<(), String> {
    preset::Store::mark_applied_persisted(name)
        .map(|_| ())
        .map_err(|error| format!("cannot save active preset: {error}"))
}

fn startup_target_satisfied(
    target: &ProfileTarget,
    current_profile: &str,
    effective_preset: &str,
    preset_readback_confirmed: bool,
) -> bool {
    target.profile == current_profile
        && (target.profile != "custom"
            || target.preset.is_empty()
            || (preset_readback_confirmed && target.preset == effective_preset))
}

/// Tray actions can mutate profiles and presets even while the main GUI is
/// closed. Keep their outcomes in a separate user-readable file rather than
/// mixing multiple processes into the GUI log (which makes rotation unsafe).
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
        eprintln!("legionix-tray: cannot create {}: {e}", dir.display());
    }

    let spec = std::env::var("RUST_LOG").unwrap_or_else(|_| "info,zbus=warn,tracing=warn".into());
    let logger = Logger::try_with_str(&spec).and_then(|logger| {
        logger
            .log_to_file(
                FileSpec::default()
                    .directory(&dir)
                    .basename("legionix-tray")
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
        Err(e) => eprintln!("legionix-tray: file logger unavailable ({e}); using stderr/journal"),
    }
}

/// Exit once the desktop session's bus goes away (logout).
///
/// The tray is started by XDG autostart, so nothing stops it at logout. If it
/// keeps running, its next D-Bus call (the portal colour-scheme query) lands on
/// the bus that systemd restarts after logout and auto-activates
/// xdg-desktop-portal with no graphical session. That orphaned portal starts
/// without its desktop backend and is reused by the next login: apps then
/// stall on portal timeouts and lose the dark/light preference until reboot.
/// The next login's autostart launches a fresh tray.
fn exit_when_session_bus_closes(connection: zbus::blocking::Connection) {
    std::thread::spawn(move || {
        wait_for_bus_close(connection);
        log::info!("desktop session ended, exiting");
        std::process::exit(0);
    });
}

/// Block until the connection's socket is closed by the other side.
fn wait_for_bus_close(connection: zbus::blocking::Connection) {
    for message in zbus::blocking::MessageIterator::from(connection) {
        if let Err(zbus::Error::InputOutput(error)) = message {
            log::info!("session bus connection lost: {error}");
            return;
        }
    }
}

fn main() {
    init_logging();

    // The D-Bus name covers every process connected to this desktop session,
    // including dev/nested sessions with their own XDG_RUNTIME_DIR. Without
    // it, each runtime directory could bind its own socket and create a
    // duplicate StatusNotifierItem on the same panel.
    let session_bus_guard = match single_instance::acquire_session_bus_name() {
        Ok(Some(connection)) => Some(connection),
        Ok(None) => {
            log::info!("legionix-tray already owns the session D-Bus guard, exiting");
            return;
        }
        Err(error) => {
            // Keep the local socket guard for minimal/headless environments
            // where a session bus is not available at all.
            log::warn!(
                "tray session D-Bus guard unavailable, using local socket fallback: {error}"
            );
            None
        }
    };

    if let Some(connection) = session_bus_guard.as_ref() {
        exit_when_session_bus_closes(connection.clone());
    }

    let _listener = match single_instance::acquire() {
        Some(l) => l,
        None => {
            log::info!("legionix-tray already running in this runtime directory, exiting");
            return;
        }
    };
    log::info!("legionix-tray v{} starting", legionix_core::BUILD_VERSION);

    use ksni::TrayMethods;
    async_io::block_on(async {
        // One executor serializes tray-originated requests. Manual intent
        // also advances an epoch: any automatic request prepared by an older
        // tick is cancelled, including one queued after the click.
        let (switch_tx, switch_rx) = std::sync::mpsc::channel::<SwitchRequest>();
        let (confirm_tx, confirm_rx) = std::sync::mpsc::channel::<SwitchResult>();
        let (firmware_event_tx, firmware_event_rx) = std::sync::mpsc::channel::<FirmwareEvent>();
        spawn_firmware_event_listener(firmware_event_tx);
        let manual_epoch = Arc::new(AtomicU64::new(0));
        let power_epoch = Arc::new(AtomicU64::new(0));
        let request_seq = Arc::new(AtomicU64::new(0));
        let executor_epoch = Arc::clone(&manual_epoch);
        let executor_power_epoch = Arc::clone(&power_epoch);
        std::thread::spawn(move || {
            for req in switch_rx {
                let outcome = if automatic_request_is_stale(
                    &req,
                    executor_epoch.load(Ordering::Acquire),
                    executor_power_epoch.load(Ordering::Acquire),
                ) {
                    automation::SwitchOutcome::Cancelled
                } else {
                    switch_profile(&req)
                };
                let _ = confirm_tx.send(SwitchResult {
                    request_id: req.request_id,
                    kind: req.kind,
                    profile: req.profile,
                    preset: req.preset,
                    outcome,
                });
            }
        });

        let config = GuiConfig::load();
        let tray = LegionixTray {
            temp: 0,
            fan_rpm: 0,
            fan_label: String::new(),
            fan_is_cpu: false,
            fan_frac: 0.0,
            cpu_freq_mhz: None,
            cpu_power_w: None,
            profile: String::from("?"),
            choices: vec![],
            lang: effective_lang(&config),
            active_preset: String::new(),
            preset_color: None,
            icon_style: render::IconStyle::from_config(&config.tray_icon_style),
            switch_tx: switch_tx.clone(),
            manual_epoch: Arc::clone(&manual_epoch),
            request_seq: Arc::clone(&request_seq),
        };
        let handle = match tray.spawn().await {
            Ok(h) => h,
            Err(e) => {
                log::warn!("no StatusNotifier host reachable: {e}");
                return;
            }
        };
        if let Some(connection) = session_bus_guard.as_ref()
            && let Err(error) = connection.object_server().at(
                "/dev/legionix/Tray",
                TrayControl {
                    handle: handle.clone(),
                },
            )
        {
            log::warn!("tray control interface unavailable: {error}");
        }

        let mut active_preset = String::new();
        let mut preset_state_dirty = true;
        let mut last_reconciled_profile = String::new();
        let mut last_reconciled_ac = None;
        let mut process_auto = automation::ProcessAutomation::default();
        let mut power_auto = PowerAutomation::default();
        let mut process_restore: Option<ProfileState> = None;
        let mut last_profile_snapshot: Option<String> = None;
        let mut seen_manual_epoch = 0;
        let boot_id = legionix_core::gui_config::current_boot_id();
        let mut startup_restore_checked = false;
        let mut startup_restore_pending: Option<u64> = None;
        loop {
            // Outcomes of finished automation switches land BEFORE the
            // profile snapshot below is taken (the executor sends its
            // result only after the D-Bus write completed), so a confirmed
            // switch is always compared against state read after it — a
            // stale snapshot can never fake a manual override.
            while let Ok(result) = confirm_rx.try_recv() {
                if matches!(
                    result.outcome,
                    automation::SwitchOutcome::Applied | automation::SwitchOutcome::ProfileOnly
                ) {
                    preset_state_dirty = true;
                }
                match result.kind {
                    RequestKind::Process => {
                        process_auto.confirm(result.request_id, result.outcome);
                        if !process_auto.engaged() {
                            process_restore = None;
                        }
                    }
                    RequestKind::Power => power_auto.confirm(result.request_id, result.outcome),
                    RequestKind::Startup => {
                        if startup_restore_pending == Some(result.request_id) {
                            startup_restore_pending = None;
                            startup_restore_checked = true;
                            if let Some(boot_id) = boot_id.as_deref()
                                && let Err(error) =
                                    legionix_core::gui_config::persist_profile_restore_attempt(
                                        boot_id,
                                    )
                            {
                                log::warn!(
                                    "startup profile restore boot marker persistence failed: {error}"
                                );
                            }
                            match result.outcome {
                                automation::SwitchOutcome::Applied => log::info!(
                                    "startup profile restore applied: profile={}; preset={:?}",
                                    result.profile,
                                    result.preset
                                ),
                                automation::SwitchOutcome::Failed => log::warn!(
                                    "startup profile restore was not applied; the daemon rollback path was used: target={}; preset={:?}",
                                    result.profile,
                                    result.preset
                                ),
                                automation::SwitchOutcome::ProfileOnly => log::warn!(
                                    "startup profile restore was incomplete: target={}; preset={:?}",
                                    result.profile,
                                    result.preset
                                ),
                                automation::SwitchOutcome::Cancelled => log::info!(
                                    "startup profile restore was cancelled: target={}; preset={:?}",
                                    result.profile,
                                    result.preset
                                ),
                            }
                        }
                    }
                    RequestKind::Manual => {
                        if result.outcome == automation::SwitchOutcome::Applied {
                            let preset_persisted = match result.preset.as_deref() {
                                Some(name) => match persist_active_preset(name) {
                                    Ok(()) => {
                                        active_preset = name.to_owned();
                                        true
                                    }
                                    Err(error) => {
                                        log::warn!(
                                            "tray: applied preset but could not persist it as active: {error}"
                                        );
                                        false
                                    }
                                },
                                None => true,
                            };
                            if preset_persisted
                                && let Err(error) =
                                    legionix_core::gui_config::persist_manual_profile_target(
                                        &ProfileTarget::new(
                                            result.profile,
                                            result.preset.unwrap_or_default(),
                                        ),
                                    )
                            {
                                log::warn!(
                                    "tray: applied profile but could not persist manual intent: {error}"
                                );
                            }
                        }
                    }
                }
            }
            let tick_epoch = manual_epoch.load(Ordering::Acquire);
            let snap = tray_sample();
            let (profile, choices, profile_state_available) = match platform_profile_state() {
                Ok((profile, choices)) => (profile, choices, true),
                Err(error) => {
                    // An unavailable or incompatible daemon never grants a
                    // local hardware fallback. Unknown state safely disables
                    // profile automation until the authoritative endpoint is
                    // available again.
                    log::trace!("tray: typed platform-profile state unavailable: {error}");
                    ("?".into(), vec![], false)
                }
            };
            // A driver-backed sysfs notification is the fast path. Several
            // firmware changes can arrive before this tray pass, so consume
            // every queued value and keep the newest one as the baseline.
            for event in firmware_event_rx.try_iter() {
                power_auto.on_firmware_event(&event);
                if let Some(event_profile) = event.platform_profile() {
                    last_profile_snapshot = Some(event_profile.to_owned());
                }
            }
            // One config read per tick feeds language and icon style; the
            // GUI writes the same gui.json, so external changes land within
            // one refresh interval.
            let config = GuiConfig::load();
            let lang = effective_lang(&config);
            let icon_style = render::IconStyle::from_config(&config.tray_icon_style);

            // The active preset must be known before any automation may
            // switch: a rule firing on the very first tick would otherwise
            // apply a fallback preset's hardware limits instead of the
            // actually active ones.
            let mut preset_store = preset::Store::load().ok();
            // The GUI can switch between presets while the firmware profile
            // remains Custom.  That does not produce a profile/ac edge, so
            // use the persisted active name as a lightweight reconciliation
            // signal; otherwise the tray keeps rendering the previous
            // preset's colour until some unrelated hardware refresh.
            let stored_active_preset = preset_store
                .as_ref()
                .and_then(|store| store.active())
                .map(|item| item.name.as_str());
            if stored_active_preset != Some(active_preset.as_str()) {
                preset_state_dirty = true;
            }
            let mut preset_readback_confirmed = false;
            if !legionix_core::profile::allows_attribute_writes(&profile) {
                active_preset.clear();
                preset_state_dirty = false;
                last_reconciled_profile = profile.clone();
                last_reconciled_ac = snap.ac_online;
            } else if preset_state_dirty
                || profile != last_reconciled_profile
                || snap.ac_online != last_reconciled_ac
                || !startup_restore_checked
            {
                let live = attributes::list().unwrap_or_default();
                let fan_curve = legionix_core::wmi_bridge::get_fan_curve().ok();
                match preset::Store::reconcile_effective_persisted(
                    &profile,
                    &live,
                    fan_curve.as_ref().map(|curve| curve.as_slice()),
                ) {
                    Ok(store) => {
                        preset_readback_confirmed = true;
                        preset_state_dirty = false;
                        last_reconciled_profile = profile.clone();
                        last_reconciled_ac = snap.ac_online;
                        active_preset = store
                            .active()
                            .map(|preset| preset.name.clone())
                            .unwrap_or_default();
                        preset_store = Some(store);
                    }
                    Err(error) => {
                        log::warn!("tray: firmware preset reconciliation failed: {error}");
                        active_preset = preset_store
                            .as_ref()
                            .and_then(|store| store.active())
                            .map(|preset| preset.name.clone())
                            .unwrap_or_default();
                    }
                }
            }

            // Restore only an explicitly confirmed Legionix target, once per
            // Linux boot. Custom uses the exact stored preset and verified
            // curve through the same all-or-rollback daemon transaction as
            // every other tray switch. A failed attempt is not retried in a
            // loop; the daemon restores the pre-attempt snapshot.
            if !startup_restore_checked && startup_restore_pending.is_none() && profile != "?" {
                let target = match boot_id.as_deref() {
                    Some(boot_id) => config.profile_restore_target_for_boot(boot_id),
                    None => {
                        let target = config.last_manual_profile_target();
                        target.is_enabled().then_some(target)
                    }
                };
                match target {
                    None => startup_restore_checked = true,
                    Some(target) if !choices.contains(&target.profile) => {
                        log::warn!(
                            "startup profile restore skipped: target {:?} is not advertised; choices={choices:?}",
                            target.profile
                        );
                        startup_restore_checked = true;
                    }
                    Some(target)
                        if startup_target_satisfied(
                            &target,
                            &profile,
                            &active_preset,
                            preset_readback_confirmed,
                        ) =>
                    {
                        log::info!(
                            "startup profile restore already satisfied: profile={}; preset={:?}",
                            target.profile,
                            target.preset
                        );
                        startup_restore_checked = true;
                    }
                    Some(target) => match target_profile_state(&target, &profile, &config) {
                        Ok(target_state) => {
                            let request_id = next_request_id(&request_seq);
                            log::info!(
                                "startup profile restore: current={profile}; target={}; preset={:?}",
                                target.profile,
                                target.preset
                            );
                            if switch_tx
                                .send(SwitchRequest {
                                    request_id,
                                    profile: target_state.profile,
                                    preset: (!target.preset.is_empty())
                                        .then_some(target.preset.clone()),
                                    attrs: target_state.attrs,
                                    fan_curve: target_state.fan_curve,
                                    kind: RequestKind::Startup,
                                    manual_epoch: tick_epoch,
                                    power_epoch: 0,
                                })
                                .is_ok()
                            {
                                startup_restore_pending = Some(request_id);
                            } else {
                                log::warn!(
                                    "startup profile restore: executor stopped before request"
                                );
                                startup_restore_checked = true;
                            }
                        }
                        Err(error) => {
                            log::warn!(
                                "startup profile restore skipped without hardware mutation: {error}"
                            );
                            startup_restore_checked = true;
                        }
                    },
                }
                if startup_restore_checked
                    && let Some(boot_id) = boot_id.as_deref()
                    && let Err(error) =
                        legionix_core::gui_config::persist_profile_restore_attempt(boot_id)
                {
                    log::warn!("startup profile restore boot marker persistence failed: {error}");
                }
            }
            let automation_ready = startup_restore_checked && startup_restore_pending.is_none();

            // App-triggered automation: /proc is scanned only when rules
            // exist; an emptied rule list still reverts through the same
            // state machine instead of abandoning the forced profile.
            if automation_ready && profile != "?" {
                let running = if config.app_profile_rules.is_empty() {
                    Vec::new()
                } else {
                    automation::running_process_names()
                };
                if tick_epoch != seen_manual_epoch {
                    process_auto.manual_override(&config.app_profile_rules, &running);
                    power_auto.manual_override(snap.ac_online);
                    process_restore = None;
                    seen_manual_epoch = tick_epoch;
                }
                let was_engaged = process_auto.engaged();
                if let Some(target) =
                    process_auto.evaluate(&config.app_profile_rules, &running, &profile, &choices)
                {
                    log::info!(
                        "app automation: switching profile {profile} -> {}; preset={:?}",
                        target.profile,
                        target.preset
                    );
                    let engaging = process_auto.awaiting_engage();
                    let mut capture_failed = false;
                    if engaging && !was_engaged {
                        match current_profile_state(&profile) {
                            Ok(state) => process_restore = Some(state),
                            Err(error) => {
                                log::warn!("app automation: cannot capture revert state: {error}");
                                process_auto.confirm(0, automation::SwitchOutcome::Failed);
                                capture_failed = true;
                            }
                        }
                    }
                    if !capture_failed {
                        let captured_revert = if !engaging {
                            process_restore
                                .as_ref()
                                .filter(|state| state.profile == target.profile)
                                .cloned()
                        } else {
                            None
                        };
                        let request_id = next_request_id(&request_seq);
                        process_auto.bind_request(request_id);
                        let target_state = captured_revert
                            .map(Ok)
                            .unwrap_or_else(|| target_profile_state(&target, &profile, &config));
                        match target_state {
                            Ok(target_state) => {
                                if switch_tx
                                    .send(SwitchRequest {
                                        request_id,
                                        profile: target_state.profile,
                                        preset: (!target.preset.is_empty())
                                            .then_some(target.preset.clone()),
                                        attrs: target_state.attrs,
                                        fan_curve: target_state.fan_curve,
                                        kind: RequestKind::Process,
                                        manual_epoch: tick_epoch,
                                        power_epoch: 0,
                                    })
                                    .is_err()
                                {
                                    log::warn!(
                                        "app automation: profile executor stopped before request"
                                    );
                                    process_auto
                                        .confirm(request_id, automation::SwitchOutcome::Failed);
                                }
                            }
                            Err(error) => {
                                log::warn!("app automation: cannot capture target state: {error}");
                                process_auto.confirm(request_id, automation::SwitchOutcome::Failed);
                            }
                        }
                    }
                }
            }

            // Power-source automation: apply the configured profile on an
            // AC plug/unplug TRANSITION only — manual choices stay in force
            // until the next transition, and an unset ("") side disables it.
            // An engaged app rule outranks it: the AC target then becomes
            // the rule's revert profile instead of an immediate switch.
            if automation_ready && let Some(ac) = snap.ac_online {
                if power_auto.observe_authoritative(profile_state_available, ac, &config, &choices)
                {
                    power_epoch.fetch_add(1, Ordering::AcqRel);
                    power_auto.wait_for_firmware_profile(
                        last_profile_snapshot.as_deref().unwrap_or(&profile),
                    );
                    log::info!(
                        "power-source automation: ac={ac}; waiting for firmware profile change before applying Legionix target"
                    );
                }
                power_auto.observe_firmware_profile(&profile);
                if process_auto.engaged() {
                    if let Some(target) = power_auto.take_pending() {
                        log::info!(
                            "power-source automation: ac={ac}; app rule active, deferring {}; preset={:?} to revert",
                            target.profile,
                            target.preset
                        );
                        process_auto.set_revert(target);
                    }
                } else {
                    let request_id = next_request_id(&request_seq);
                    if let Some(target) = power_auto.request(&profile, request_id) {
                        log::info!(
                            "power-source automation: ac={ac}; switching profile {profile} -> {}; preset={:?}",
                            target.profile,
                            target.preset
                        );
                        match target_profile_state(&target, &profile, &config) {
                            Ok(target_state) => {
                                if switch_tx
                                    .send(SwitchRequest {
                                        request_id,
                                        profile: target_state.profile,
                                        preset: (!target.preset.is_empty())
                                            .then_some(target.preset.clone()),
                                        attrs: target_state.attrs,
                                        fan_curve: target_state.fan_curve,
                                        kind: RequestKind::Power,
                                        manual_epoch: tick_epoch,
                                        power_epoch: power_epoch.load(Ordering::Acquire),
                                    })
                                    .is_err()
                                {
                                    log::warn!(
                                        "power-source automation: profile executor stopped before request"
                                    );
                                    power_auto
                                        .confirm(request_id, automation::SwitchOutcome::Failed);
                                }
                            }
                            Err(error) => {
                                log::warn!(
                                    "power-source automation: cannot capture target state: {error}"
                                );
                                power_auto.confirm(request_id, automation::SwitchOutcome::Failed);
                            }
                        }
                    }
                }
            }
            last_profile_snapshot = Some(profile.clone());
            let profile_for_update = profile.clone();
            let choices_for_update = choices.clone();
            let active_preset_for_update = active_preset.clone();
            let preset_color_for_update = allows_attribute_writes(&profile_for_update)
                .then_some(preset_store.as_ref())
                .flatten()
                .and_then(|store| {
                    store
                        .find(&active_preset_for_update)
                        .and_then(|selected| selected.tray_color.as_deref())
                        .and_then(preset::parse_tray_color)
                });
            let primary_fan = snap
                .fan_readings
                .iter()
                .find(|fan| fan.role == Some(sensors::FanRole::Cpu))
                .or_else(|| snap.fan_readings.first())
                .cloned();
            let primary_rpm = primary_fan
                .as_ref()
                .map(|fan| fan.rpm)
                .or_else(|| snap.fans.first().copied())
                .unwrap_or(0);
            let primary_fan_label =
                tray_fan_display_label(primary_fan.as_ref(), &snap.fan_readings, lang.code());
            let primary_fan_is_cpu =
                primary_fan.as_ref().and_then(|fan| fan.role) == Some(sensors::FanRole::Cpu);
            let updated = handle
                .update(move |tray| {
                    tray.temp = snap.cpu_temp_c.unwrap_or(0);
                    // Prefer an explicitly identified CPU fan; otherwise the
                    // tray falls back to the first exposed channel.
                    // A fraction exists only with a firmware-declared max.
                    tray.fan_rpm = primary_rpm;
                    tray.fan_label = primary_fan_label.clone();
                    tray.fan_is_cpu = primary_fan_is_cpu;
                    tray.fan_frac = snap
                        .fan_max_rpm
                        .first()
                        .copied()
                        .filter(|&v| v > 0)
                        .map(|max| (tray.fan_rpm as f32 / max as f32).clamp(0.0, 1.0))
                        .unwrap_or(0.0);
                    tray.cpu_freq_mhz = snap.cpu_freq_mhz;
                    tray.cpu_power_w = snap.cpu_power_w;
                    tray.profile = profile_for_update.clone();
                    tray.choices = choices_for_update.clone();
                    tray.lang = lang;
                    tray.active_preset = active_preset_for_update.clone();
                    tray.preset_color = preset_color_for_update;
                    tray.icon_style = icon_style;
                })
                .await;
            if updated.is_none() {
                break;
            }
            async_io::Timer::after(Duration::from_secs(3)).await;
        }
    });

    // Keep the connection alive until the SNI event loop has stopped. This
    // explicit use is intentional: otherwise non-lexical lifetimes may drop
    // an otherwise-unused guard immediately after acquisition.
    drop(session_bus_guard);
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        GuiConfig, PowerAutomation, ProfileTarget, RequestKind, SwitchRequest,
        active_custom_target_from, automatic_request_is_stale, available_preset_attrs,
        profile_outcome_from_observation, profile_state_outcome, startup_target_satisfied,
        tray_fan_display_label, tray_open_menu_label, tray_preset_menu_label,
        tray_profile_menu_label, tray_stats_line,
    };
    use crate::automation::SwitchOutcome;
    use legionix_core::attributes::Attribute;
    use legionix_core::preset::{Preset, Store};
    use legionix_core::sensors::{FanReading, FanRole};

    fn config() -> GuiConfig {
        GuiConfig {
            profile_on_ac: "performance".into(),
            profile_on_battery: "low-power".into(),
            ..GuiConfig::default()
        }
    }

    fn power_request(
        automation: &mut PowerAutomation,
        current: &str,
        request_id: u64,
    ) -> Option<ProfileTarget> {
        automation.request(current, request_id)
    }

    #[test]
    fn tray_uses_localized_semantic_fan_names() {
        let fans = vec![
            FanReading {
                rpm: 4200,
                role: Some(FanRole::Cpu),
                driver_label: Some("CPU".into()),
                source: "legionix".into(),
                channel: 1,
                firmware_id: Some(0x0403_0001),
            },
            FanReading {
                rpm: 4300,
                role: Some(FanRole::Auxiliary),
                driver_label: Some("Firmware fan 0x04030003".into()),
                source: "legionix".into(),
                channel: 3,
                firmware_id: Some(0x0403_0003),
            },
        ];
        assert_eq!(
            tray_fan_display_label(Some(&fans[0]), &fans, "uk"),
            "Кулер CPU"
        );
        assert_eq!(
            tray_fan_display_label(Some(&fans[1]), &fans, "uk"),
            "Додатковий кулер 1 · 0x04030003"
        );
    }

    #[test]
    fn cpu_tooltip_does_not_repeat_the_cpu_fan_label() {
        let bits = vec!["62°C".into(), "4200 MHz".into(), "38 W".into()];
        assert_eq!(
            tray_stats_line(&bits, "Кулер CPU", 2850, true),
            "CPU 62°C · 4200 MHz · 38 W · 2850 RPM"
        );
        assert_eq!(
            tray_stats_line(&bits[..1], "Chassis fan", 1200, false),
            "CPU 62°C · Chassis fan 1200 RPM"
        );
    }

    #[test]
    fn context_menu_open_item_omits_the_build_version() {
        for locale in ["en", "uk"] {
            let label = tray_open_menu_label(locale);
            assert!(!label.contains(legionix_core::BUILD_VERSION));
            assert!(!label.starts_with('v'));
        }
    }

    #[test]
    fn tray_custom_profile_shows_active_preset() {
        assert_eq!(
            tray_profile_menu_label("custom", "Gaming", "uk"),
            "Користувацький [Gaming]"
        );
        assert_eq!(tray_profile_menu_label("custom", "", "en"), "Custom");
        assert_eq!(
            tray_profile_menu_label("balanced", "Gaming", "uk"),
            "Збалансований"
        );
    }

    #[test]
    fn tray_preset_submenu_keeps_generic_label() {
        assert_eq!(tray_preset_menu_label("uk"), "Пресет");
        assert_eq!(tray_preset_menu_label("en"), "Preset");
    }

    #[test]
    fn startup_restore_requires_exact_custom_readback_but_not_for_stock_profiles() {
        assert!(startup_target_satisfied(
            &ProfileTarget::new("performance", ""),
            "performance",
            "",
            false,
        ));
        assert!(!startup_target_satisfied(
            &ProfileTarget::new("performance", ""),
            "balanced",
            "",
            true,
        ));
        assert!(startup_target_satisfied(
            &ProfileTarget::new("custom", "Gaming"),
            "custom",
            "Gaming",
            true,
        ));
        assert!(!startup_target_satisfied(
            &ProfileTarget::new("custom", "Gaming"),
            "custom",
            "Gaming",
            false,
        ));
        assert!(!startup_target_satisfied(
            &ProfileTarget::new("custom", "Gaming"),
            "custom",
            "Quiet",
            true,
        ));
    }

    #[test]
    fn strict_profile_response_rejects_skips_duplicates_and_empty_outcomes() {
        let attrs = BTreeMap::from([("ppt_pl1_spl".into(), 45), ("gpu_temp".into(), 80)]);
        let response = |tunables: serde_json::Value| {
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "custom",
                "tunables": tunables,
                "fan_curve": "not_requested",
            })
            .to_string()
        };
        let complete = response(serde_json::json!([
            {"attr":"ppt_pl1_spl","value":45,"status":"applied"},
            {"attr":"gpu_temp","value":80,"status":"applied"}
        ]));
        assert_eq!(
            profile_state_outcome(&complete, "custom", &attrs, false),
            Ok(SwitchOutcome::Applied)
        );

        let skipped = response(serde_json::json!([
            {"attr":"ppt_pl1_spl","value":45,"status":"applied"},
            {"attr":"gpu_temp","value":80,"status":"skipped"}
        ]));
        assert_eq!(
            profile_state_outcome(&skipped, "custom", &attrs, false),
            Ok(SwitchOutcome::ProfileOnly)
        );
        let duplicate = response(serde_json::json!([
            {"attr":"ppt_pl1_spl","value":45,"status":"applied"},
            {"attr":"ppt_pl1_spl","value":45,"status":"applied"}
        ]));
        assert!(profile_state_outcome(&duplicate, "custom", &attrs, false).is_err());
        let wrong_value = response(serde_json::json!([
            {"attr":"ppt_pl1_spl","value":44,"status":"applied"},
            {"attr":"gpu_temp","value":80,"status":"applied"}
        ]));
        assert!(profile_state_outcome(&wrong_value, "custom", &attrs, false).is_err());
        assert!(profile_state_outcome("[]", "custom", &attrs, false).is_err());
        assert!(profile_state_outcome("{", "custom", &attrs, false).is_err());

        let no_tunables = response(serde_json::json!([]));
        assert_eq!(
            profile_state_outcome(&no_tunables, "custom", &BTreeMap::new(), false),
            Ok(SwitchOutcome::Applied)
        );
    }

    #[test]
    fn missing_authoritative_profile_observation_fails_closed() {
        assert_eq!(
            profile_outcome_from_observation("performance", Some("performance")),
            SwitchOutcome::ProfileOnly
        );
        assert_eq!(
            profile_outcome_from_observation("performance", Some("balanced")),
            SwitchOutcome::Failed
        );
        assert_eq!(
            profile_outcome_from_observation("performance", None),
            SwitchOutcome::Failed
        );
    }

    #[test]
    fn custom_preset_payload_omits_temporarily_unavailable_tunables() {
        let stored = BTreeMap::from([("ppt_pl1_spl".into(), 45), ("gpu_nv_ppab".into(), 25)]);
        let live = vec![Attribute {
            name: "ppt_pl1_spl".into(),
            display_name: "CPU power".into(),
            current: 40,
            min: 20,
            max: 80,
            default: 45,
            increment: None,
        }];

        assert_eq!(
            available_preset_attrs(&stored, &live),
            BTreeMap::from([("ppt_pl1_spl".into(), 45)])
        );
        assert!(available_preset_attrs(&stored, &[]).is_empty());
    }

    #[test]
    fn custom_parent_uses_active_or_seeded_default_but_never_first_user_preset() {
        let default = Preset {
            name: "Default".into(),
            attrs: BTreeMap::new(),
            fan_table: None,
            fan_full_speed: None,
            tray_color: None,
        };
        let gaming = Preset {
            name: "Gaming".into(),
            attrs: BTreeMap::new(),
            fan_table: None,
            fan_full_speed: None,
            tray_color: None,
        };
        let target = active_custom_target_from(&Store {
            active: Some("Gaming".into()),
            effective_active: None,
            presets: vec![default.clone(), gaming.clone()],
        })
        .unwrap();
        assert_eq!(target, ProfileTarget::new("custom", "Gaming"));

        let target = active_custom_target_from(&Store {
            active: None,
            effective_active: None,
            presets: vec![default],
        })
        .unwrap();
        assert_eq!(target, ProfileTarget::new("custom", "Default"));

        assert!(
            active_custom_target_from(&Store {
                active: None,
                effective_active: None,
                presets: vec![gaming],
            })
            .is_err()
        );
    }

    #[test]
    fn failed_power_transition_remains_pending_until_success_or_manual_override() {
        let choices = ["low-power", "balanced", "performance"]
            .map(String::from)
            .to_vec();
        let mut automation = PowerAutomation::default();
        automation.observe(true, &config(), &choices);
        assert_eq!(automation.request("balanced", 1), None);

        automation.observe(false, &config(), &choices);
        assert_eq!(
            power_request(&mut automation, "balanced", 2),
            Some("low-power".into())
        );
        automation.confirm(2, SwitchOutcome::Failed);
        assert_eq!(automation.request("balanced", 3), None);
        assert_eq!(automation.request("balanced", 4), Some("low-power".into()));
        automation.confirm(4, SwitchOutcome::Failed);
        assert_eq!(automation.request("balanced", 5), None);
        assert_eq!(automation.request("balanced", 6), None);
        assert_eq!(automation.request("balanced", 7), Some("low-power".into()));
        automation.confirm(7, SwitchOutcome::Applied);
        assert_eq!(automation.request("low-power", 8), None);

        automation.observe(true, &config(), &choices);
        assert_eq!(
            power_request(&mut automation, "low-power", 9),
            Some("performance".into())
        );
        automation.manual_override(None);
        assert_eq!(automation.request("low-power", 10), None);
    }

    #[test]
    fn typed_profile_outage_does_not_consume_an_ac_edge() {
        let choices = ["low-power", "balanced", "performance"]
            .map(String::from)
            .to_vec();
        let mut automation = PowerAutomation::default();
        let config = config();

        // Establish an authoritative baseline on AC.  The cable is then
        // removed while the typed daemon endpoint is unavailable.  That
        // telemetry sample must not advance `observed`, otherwise recovery
        // would treat the battery sample as an initial baseline and silently
        // drop the configured battery transition.
        assert!(!automation.observe_authoritative(true, true, &config, &choices));
        assert!(!automation.observe_authoritative(false, false, &config, &[]));
        assert!(automation.observe_authoritative(true, false, &config, &choices));
        assert_eq!(
            power_request(&mut automation, "balanced", 1),
            Some(ProfileTarget::new("low-power", ""))
        );
    }

    #[test]
    fn power_transition_preserves_exact_custom_preset() {
        let choices = ["balanced", "custom"].map(String::from).to_vec();
        let mut config = GuiConfig {
            profile_on_ac: "custom".into(),
            preset_on_ac: "Gaming".into(),
            ..GuiConfig::default()
        };
        let mut automation = PowerAutomation::default();
        automation.observe(false, &config, &choices);
        automation.observe(true, &config, &choices);
        assert_eq!(
            power_request(&mut automation, "custom", 1),
            Some(ProfileTarget::new("custom", "Gaming"))
        );

        // A preset accidentally attached to a non-Custom profile is ignored
        // at the shared target boundary.
        config.profile_on_ac = "balanced".into();
        automation.confirm(1, SwitchOutcome::Applied);
        automation.observe(false, &config, &choices);
        automation.observe(true, &config, &choices);
        assert_eq!(
            power_request(&mut automation, "custom", 2),
            Some(ProfileTarget::new("balanced", ""))
        );
    }

    #[test]
    fn power_target_waits_for_firmware_profile_change() {
        let choices = ["balanced", "custom"].map(String::from).to_vec();
        let config = GuiConfig {
            profile_on_ac: "custom".into(),
            preset_on_ac: "Gaming".into(),
            ..GuiConfig::default()
        };
        let mut automation = PowerAutomation::default();
        assert!(!automation.observe(false, &config, &choices));
        assert!(automation.observe(true, &config, &choices));
        automation.wait_for_firmware_profile("balanced");
        assert_eq!(automation.request("balanced", 1), None);
        automation.observe_firmware_profile("performance");
        assert_eq!(
            automation.request("performance", 1),
            Some(ProfileTarget::new("custom", "Gaming"))
        );
    }

    #[test]
    fn app_rule_deferred_power_target_waits_for_firmware_event() {
        let choices = ["balanced", "custom"].map(String::from).to_vec();
        let config = GuiConfig {
            profile_on_ac: "custom".into(),
            preset_on_ac: "Gaming".into(),
            ..GuiConfig::default()
        };
        let mut automation = PowerAutomation::default();
        automation.observe(false, &config, &choices);
        automation.observe(true, &config, &choices);
        automation.wait_for_firmware_profile("balanced");
        assert_eq!(automation.take_pending(), None);
        automation.observe_firmware_profile("performance");
        assert_eq!(
            automation.take_pending(),
            Some(ProfileTarget::new("custom", "Gaming"))
        );
    }

    #[test]
    fn power_target_falls_back_after_bounded_firmware_wait() {
        let choices = ["balanced", "performance"].map(String::from).to_vec();
        let mut automation = PowerAutomation::default();
        automation.observe(false, &config(), &choices);
        automation.observe(true, &config(), &choices);
        automation.wait_for_firmware_profile("balanced");
        for request_id in 1..=10 {
            assert_eq!(automation.request("balanced", request_id), None);
        }
        assert_eq!(
            automation.request("balanced", 11),
            Some(ProfileTarget::new("performance", ""))
        );
    }

    #[test]
    fn firmware_event_seen_before_next_tray_sample_releases_wait() {
        let choices = ["balanced", "performance", "custom"]
            .map(String::from)
            .to_vec();
        let config = GuiConfig {
            profile_on_ac: "custom".into(),
            ..GuiConfig::default()
        };
        let mut automation = PowerAutomation::default();
        automation.observe(false, &config, &choices);
        automation.observe(true, &config, &choices);
        automation.wait_for_firmware_profile("balanced");
        automation.observe_firmware_profile("performance");
        assert_eq!(
            automation.request("performance", 1),
            Some(ProfileTarget::new("custom", ""))
        );
    }

    #[test]
    fn rapid_power_edges_cancel_old_wait_and_ignore_same_profile_events() {
        let choices = ["low-power", "balanced", "performance"]
            .map(String::from)
            .to_vec();
        let mut automation = PowerAutomation::default();
        let config = config();
        automation.observe(false, &config, &choices);
        automation.observe(true, &config, &choices);
        automation.wait_for_firmware_profile("balanced");
        automation.observe_firmware_profile("performance");

        // The cable is removed again before Legionix can submit anything.
        // The new edge replaces the old target and baseline completely.
        automation.observe(false, &config, &choices);
        automation.wait_for_firmware_profile("performance");
        automation.observe_firmware_profile("performance");
        assert_eq!(automation.request("performance", 1), None);
        automation.observe_firmware_profile("low-power");
        assert_eq!(
            automation.request("balanced", 2),
            Some(ProfileTarget::new("low-power", ""))
        );
    }

    #[test]
    fn newer_power_edge_survives_an_older_in_flight_confirmation() {
        let choices = ["low-power", "balanced", "performance"]
            .map(String::from)
            .to_vec();
        let mut automation = PowerAutomation::default();
        automation.observe(true, &config(), &choices);
        automation.observe(false, &config(), &choices);
        assert_eq!(
            power_request(&mut automation, "balanced", 1),
            Some("low-power".into())
        );

        automation.observe(true, &config(), &choices);
        automation.confirm(1, SwitchOutcome::Applied);
        assert_eq!(
            power_request(&mut automation, "low-power", 2),
            Some("performance".into())
        );
    }

    #[test]
    fn manual_intent_rebases_an_unsampled_power_edge() {
        let choices = ["low-power", "balanced", "performance"]
            .map(String::from)
            .to_vec();
        let mut automation = PowerAutomation::default();
        automation.observe(true, &config(), &choices);

        // Unplug happened before the click but this is the first sample the
        // loop processes with the new manual epoch.
        automation.manual_override(Some(false));
        automation.observe(false, &config(), &choices);
        assert_eq!(automation.request("balanced", 1), None);
    }

    #[test]
    fn stale_power_completion_cannot_confirm_a_new_same_target_request() {
        let choices = ["low-power", "balanced", "performance"]
            .map(String::from)
            .to_vec();
        let mut automation = PowerAutomation::default();
        automation.observe(true, &config(), &choices);
        automation.observe(false, &config(), &choices);
        assert_eq!(
            power_request(&mut automation, "balanced", 10),
            Some("low-power".into())
        );

        automation.manual_override(Some(true));
        automation.observe(false, &config(), &choices);
        assert_eq!(
            power_request(&mut automation, "balanced", 11),
            Some("low-power".into())
        );
        automation.confirm(10, SwitchOutcome::Applied);
        assert_eq!(automation.request("balanced", 12), None);
        automation.confirm(11, SwitchOutcome::Applied);
        assert_eq!(automation.request("low-power", 13), None);
    }

    #[test]
    fn queued_power_request_is_cancelled_by_newer_edge_or_manual_epoch() {
        let request = SwitchRequest {
            request_id: 7,
            profile: "custom".into(),
            preset: Some("Gaming".into()),
            attrs: BTreeMap::new(),
            fan_curve: None,
            kind: RequestKind::Power,
            manual_epoch: 4,
            power_epoch: 9,
        };
        assert!(!automatic_request_is_stale(&request, 4, 9));
        assert!(automatic_request_is_stale(&request, 4, 10));
        assert!(automatic_request_is_stale(&request, 5, 9));
    }

    #[test]
    fn partial_custom_power_transition_stays_retryable_after_settle() {
        let choices = ["balanced", "custom"].map(String::from).to_vec();
        let config = GuiConfig {
            profile_on_ac: "custom".into(),
            preset_on_ac: "Gaming".into(),
            ..GuiConfig::default()
        };
        let mut automation = PowerAutomation::default();
        automation.observe(false, &config, &choices);
        automation.observe(true, &config, &choices);
        assert_eq!(
            power_request(&mut automation, "balanced", 20),
            Some(ProfileTarget::new("custom", "Gaming"))
        );
        automation.confirm(20, SwitchOutcome::ProfileOnly);
        assert_eq!(automation.request("custom", 21), None);
        assert_eq!(
            automation.request("custom", 22),
            Some(ProfileTarget::new("custom", "Gaming"))
        );
    }

    #[test]
    fn bus_close_watch_returns_when_the_bus_goes_away() {
        let (server_side, client_side) = std::os::unix::net::UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let server = std::thread::spawn(move || {
            zbus::blocking::connection::Builder::unix_stream(server_side)
                .server(guid)
                .unwrap()
                .p2p()
                .build()
                .unwrap()
        });
        let client = zbus::blocking::connection::Builder::unix_stream(client_side)
            .p2p()
            .build()
            .unwrap();
        let server = server.join().unwrap();

        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            super::wait_for_bus_close(client);
            let _ = done_tx.send(());
        });
        // Still connected: the watcher must keep waiting.
        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err()
        );

        server.close().unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("watcher must return once the bus closes");
    }
}
