//! Standalone tray process.
//!
//! Owns the StatusNotifierItem icon and menu; talks to legionixd via zbus
//! for platform-profile switching; spawns / activates `legionix-gui` on
//! click. Independent of Slint — a couple of MB resident, ~zero CPU while
//! idle, so it can autostart on login without punishing the memory budget
//! that the GUI would otherwise cost 24/7.

mod automation;
mod dial;
mod gui;
mod render;
mod segdigits;
mod single_instance;
mod theme;

use std::time::Duration;

use legionix_core::i18n::Lang;
use legionix_core::t;
use legionix_core::{
    GuiConfig, attributes, client, preset,
    profile::{ProfileInterface, allows_attribute_writes},
    sensors,
};

legionix_core::init!();

struct LegionixTray {
    temp: i64,
    /// Primary exposed fan only. The tray is a thermal-load summary, not a
    /// full telemetry dashboard; the main UI shows every fan channel.
    fan_rpm: i64,
    fan_frac: f32,
    cpu_freq_mhz: Option<i64>,
    cpu_power_w: Option<f32>,
    profile: String,
    choices: Vec<String>,
    lang: Lang,
    active_preset: String,
    icon_style: render::IconStyle,
    /// Menu switches go through the same serialized executor as the
    /// automations, so a manual choice is always the last write and can
    /// never be raced by a queued automation switch.
    switch_tx: std::sync::mpsc::Sender<SwitchRequest>,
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
                render::render_icon(
                    self.icon_style,
                    s,
                    self.temp,
                    self.fan_frac,
                    &self.profile,
                    light_scheme,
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
        // The first RPM channel is not necessarily the CPU fan (raw firmware
        // fan IDs are not CPU/GPU labels) — use the neutral fan label.
        let fan_label = t!("card.fan_n", locale = code, n = 1);
        let stats_line = format!(
            "CPU {} · {fan_label} {} RPM",
            cpu_bits.join(" · "),
            self.fan_rpm
        );
        let description = format!("{profile_line}\nv{}", env!("CARGO_PKG_VERSION"));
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
                // SNI/DBusMenu has no per-span styling or real right-align.
                // Non-breaking spaces keep the version at the right side of
                // the first item instead of letting the DE collapse padding.
                label: format!(
                    "{}\u{00a0}\u{00a0}\u{00a0}\u{00a0}\u{00a0}v{}",
                    t!("tray.open", locale = self.lang.code()),
                    env!("CARGO_PKG_VERSION")
                ),
                activate: Box::new(|_tray: &mut Self| gui::open_window()),
                ..Default::default()
            }
            .into(),
        );
        items.push(MenuItem::Separator);

        for choice in &self.choices {
            let c = choice.clone();
            let display = {
                let key = format!("profile.{choice}");
                let translated = t!(&key, locale = self.lang.code());
                if translated == key {
                    choice.clone()
                } else {
                    translated.into_owned()
                }
            };
            let label = if *choice == self.profile {
                format!("● {display}")
            } else {
                format!("   {display}")
            };
            items.push(
                StandardItem {
                    label,
                    activate: Box::new(move |tray: &mut Self| {
                        // report stays false: the state machine learns of a
                        // manual switch from the profile itself, as an
                        // override — not through the confirm channel.
                        let _ = tray.switch_tx.send(SwitchRequest {
                            profile: c.clone(),
                            preset: tray.active_preset.clone(),
                            strict: false,
                            report: false,
                        });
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
                    tray.icon_style = style;
                    let mut config = GuiConfig::load();
                    config.tray_icon_style = style.config_value().to_string();
                    config.save();
                }),
                ..Default::default()
            }
            .into()
        };
        items.push(
            SubMenu {
                label: t!("tray.icon_style", locale = self.lang.code()).into_owned(),
                submenu: vec![
                    style_item(
                        "tray.icon_style_digits",
                        render::IconStyle::Digits,
                        self.icon_style,
                    ),
                    style_item(
                        "tray.icon_style_dial",
                        render::IconStyle::Dial,
                        self.icon_style,
                    ),
                ],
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

/// One profile switch handed to the serialized executor thread.
struct SwitchRequest {
    profile: String,
    /// Snapshot preset name; only lenient (user/menu) switches use it.
    preset: String,
    /// Automation engage: resolve the active preset at execution time with
    /// no fallback, and count tunable failures as a failed switch.
    strict: bool,
    /// Send the outcome back into the app automation's state machine.
    report: bool,
}

/// Resolve the tunables JSON to re-apply after switching into a profile
/// that allows attribute writes. `Ok(None)` means nothing to apply (lenient
/// path with no usable preset); `Err` aborts a strict switch untried.
fn resolve_preset_attrs(active_preset: &str, strict: bool) -> Result<Option<String>, String> {
    if strict {
        // Automation switches must know exactly which limits they will
        // re-apply: resolve the active preset from live firmware attributes
        // NOW, not from a snapshot, and never guess via a fallback.
        let store = preset::Store::load().map_err(|e| format!("preset store load failed: {e}"))?;
        let live = attributes::list().unwrap_or_default();
        let Some(preset) = store.find_active(&live) else {
            return Err("no active preset resolvable from live attributes".into());
        };
        let json = serde_json::to_string(&preset.attrs)
            .map_err(|e| format!("preset attrs serialize failed: {e}"))?;
        return Ok(Some(json));
    }
    let store = match preset::Store::load() {
        Ok(s) => s,
        Err(e) => {
            log::warn!("tray: preset store load failed: {e}");
            return Ok(None);
        }
    };
    // Prefer the app-designated active preset; if none, fall back to the
    // first entry in the store (Performance by default) so the machine
    // never lands in bare firmware limits.
    let preset = if !active_preset.is_empty()
        && let Some(p) = store.find(active_preset)
    {
        p
    } else if let Some(p) = store.presets.first() {
        log::info!("tray: no active preset, falling back to {:?}", p.name);
        p
    } else {
        log::debug!("tray: preset store empty");
        return Ok(None);
    };
    match serde_json::to_string(&preset.attrs) {
        Ok(json) => Ok(Some(json)),
        Err(e) => {
            log::warn!("tray: preset attrs serialize failed: {e}");
            Ok(None)
        }
    }
}

/// Attribute names reported as "failed" in an ApplyTunables response.
fn failed_attrs(outcomes_json: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(outcomes_json)
        .ok()
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter(|o| o.get("status").and_then(|s| s.as_str()) == Some("failed"))
        .filter_map(|o| o.get("attr").and_then(|a| a.as_str()).map(String::from))
        .collect()
}

/// Ask the daemon to switch profile; when the new profile allows attribute
/// writes (custom), follow with `apply_tunables` re-applying a preset —
/// firmware can revert tunables on this transition, so this is
/// unconditional. Not in max-power: attribute writes there return EBUSY
/// (verified 16APH8). The preset is resolved BEFORE the profile write, so a
/// strict switch never moves the profile without knowing what to re-apply.
fn switch_profile(profile: String, active_preset: String, strict: bool) -> bool {
    let Some(proxy) = client::connect() else {
        log::warn!("tray: daemon unreachable, cannot switch profile");
        return false;
    };
    let mut attrs_json = None;
    if allows_attribute_writes(profile.as_str()) {
        match resolve_preset_attrs(&active_preset, strict) {
            Ok(json) => attrs_json = json,
            Err(why) => {
                log::warn!("tray: not switching to {profile}: {why}");
                return false;
            }
        }
    }
    if let Err(e) = proxy.set_profile(&profile) {
        log::warn!("tray: set_profile {profile:?} failed: {e}");
        return false;
    }
    let Some(json) = attrs_json else {
        return true;
    };
    match proxy.apply_tunables(&json) {
        Ok(outcomes) => {
            let failed = failed_attrs(&outcomes);
            if failed.is_empty() {
                log::info!("tray: re-applied active preset on {profile}");
                true
            } else {
                log::warn!("tray: tunables failed on {profile}: {failed:?}");
                // A partial apply is a failed switch for the automation —
                // it must not report the rule's limits as in force.
                !strict
            }
        }
        Err(e) => {
            log::warn!("tray: apply_tunables failed: {e}");
            !strict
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

    let _listener = match single_instance::acquire() {
        Some(l) => l,
        None => {
            log::info!("legionix-tray already running in this runtime directory, exiting");
            return;
        }
    };
    log::info!("legionix-tray v{} starting", env!("CARGO_PKG_VERSION"));

    use ksni::TrayMethods;
    async_io::block_on(async {
        // ONE executor applies every profile switch — menu clicks, the
        // power-source and the app automation — strictly in request order,
        // so no two paths can race each other's D-Bus writes and a manual
        // click queued after an automation switch always wins. Reported
        // outcomes flow back through `confirm_rx` into the state machine.
        let (switch_tx, switch_rx) = std::sync::mpsc::channel::<SwitchRequest>();
        let (confirm_tx, confirm_rx) = std::sync::mpsc::channel::<bool>();
        std::thread::spawn(move || {
            for req in switch_rx {
                let ok = switch_profile(req.profile, req.preset, req.strict);
                if req.report {
                    let _ = confirm_tx.send(ok);
                }
            }
        });

        let config = GuiConfig::load();
        let tray = LegionixTray {
            temp: 0,
            fan_rpm: 0,
            fan_frac: 0.0,
            cpu_freq_mhz: None,
            cpu_power_w: None,
            profile: String::from("?"),
            choices: vec![],
            lang: effective_lang(&config),
            active_preset: String::new(),
            icon_style: render::IconStyle::from_config(&config.tray_icon_style),
            switch_tx: switch_tx.clone(),
        };
        let handle = match tray.spawn().await {
            Ok(h) => h,
            Err(e) => {
                log::warn!("no StatusNotifier host reachable: {e}");
                return;
            }
        };

        let mut active_preset = String::new();
        let mut slow_tick = 0u8;
        // Power-source automation baseline: the first sample only records
        // the current state, so a tray (re)start never flips the profile.
        let mut last_ac: Option<bool> = None;
        let mut process_auto = automation::ProcessAutomation::default();
        loop {
            // Outcomes of finished automation switches land BEFORE the
            // profile snapshot below is taken (the executor sends its
            // result only after the D-Bus write completed), so a confirmed
            // switch is always compared against state read after it — a
            // stale snapshot can never fake a manual override.
            while let Ok(ok) = confirm_rx.try_recv() {
                process_auto.confirm(ok);
            }
            let snap = sensors::tray_sample().unwrap_or_default();
            let (profile, choices) = match ProfileInterface::discover() {
                Ok(iface) => (
                    iface.current().unwrap_or_else(|_| "?".into()),
                    iface.choices.clone(),
                ),
                Err(_) => ("?".into(), vec![]),
            };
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
            if slow_tick == 0 {
                active_preset = preset::Store::load()
                    .ok()
                    .and_then(|store| {
                        let live = attributes::list().unwrap_or_default();
                        store.find_active(&live).map(|p| p.name.clone())
                    })
                    .unwrap_or_default();
            }
            slow_tick = (slow_tick + 1) % 10;

            // App-triggered automation: /proc is scanned only when rules
            // exist; an emptied rule list still reverts through the same
            // state machine instead of abandoning the forced profile.
            if profile != "?" {
                let running = if config.app_profile_rules.is_empty() {
                    Vec::new()
                } else {
                    automation::running_process_names()
                };
                if let Some(target) =
                    process_auto.evaluate(&config.app_profile_rules, &running, &profile, &choices)
                {
                    log::info!("app automation: switching profile {profile} -> {target}");
                    let _ = switch_tx.send(SwitchRequest {
                        profile: target,
                        preset: active_preset.clone(),
                        // Engages resolve the active preset strictly at
                        // execution time; reverts restore the user's prior
                        // state, where the snapshot preset is the intent.
                        strict: process_auto.awaiting_engage(),
                        report: true,
                    });
                }
            }

            // Power-source automation: apply the configured profile on an
            // AC plug/unplug TRANSITION only — manual choices stay in force
            // until the next transition, and an unset ("") side disables it.
            // An engaged app rule outranks it: the AC target then becomes
            // the rule's revert profile instead of an immediate switch.
            if let Some(ac) = snap.ac_online {
                if let Some(previous) = last_ac
                    && previous != ac
                {
                    let target = if ac {
                        &config.profile_on_ac
                    } else {
                        &config.profile_on_battery
                    };
                    if !target.is_empty() && choices.contains(target) {
                        if process_auto.engaged() {
                            log::info!(
                                "power-source automation: ac={ac}; app rule active, deferring {target} to revert"
                            );
                            process_auto.set_revert(target.clone());
                        } else if *target != profile {
                            log::info!(
                                "power-source automation: ac={ac}; switching profile {profile} -> {target}"
                            );
                            let _ = switch_tx.send(SwitchRequest {
                                profile: target.clone(),
                                preset: active_preset.clone(),
                                // Automatic transition: a custom target must
                                // resolve its preset, never guess one.
                                strict: true,
                                report: false,
                            });
                        }
                    }
                }
                last_ac = Some(ac);
            }
            let profile_for_update = profile.clone();
            let choices_for_update = choices.clone();
            let active_preset_for_update = active_preset.clone();
            let updated = handle
                .update(move |tray| {
                    tray.temp = snap.cpu_temp_c.unwrap_or(0);
                    // Tray tracks the primary exposed fan channel only.
                    // A fraction exists only with a firmware-declared max.
                    tray.fan_rpm = snap.fans.first().copied().unwrap_or(0);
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
