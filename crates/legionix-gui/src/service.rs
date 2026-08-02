//! Business-logic helpers between the daemon/sysfs layer and the Slint window.
//! No callbacks live here — callback wiring is in `app.rs`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use legionix_api::profile::PlatformProfileSnapshot;
use legionix_client as client;
use legionix_core::firmware::attributes::Attribute;
use legionix_core::i18n::Lang;
use legionix_core::{attributes, baseline, labels, preset, sensors, system, t};

use crate::{AppWindow, AttrRow, FanEntry, GpuEntry, InfoRow, StorageEntry, TempEntry};

fn fmt(v: Option<i64>) -> SharedString {
    v.map(|x| x.to_string())
        .unwrap_or_else(|| "\u{2014}".into())
        .into()
}

fn fmt_f(v: Option<f32>) -> SharedString {
    v.map(|x| format!("{x:.1}"))
        .unwrap_or_else(|| "\u{2014}".into())
        .into()
}

/// Format a physical byte quantity with an IEC unit. Rates and capacity share
/// this presentation helper, but their source facts remain distinct.
fn fmt_binary_bytes(value: Option<u64>, per_second: bool) -> (SharedString, SharedString) {
    let Some(value) = value else {
        return ("—".into(), "".into());
    };
    if value == 0 {
        return ("0".into(), if per_second { "B/s" } else { "B" }.into());
    }

    const UNITS: &[(u64, &str)] = &[
        (1_u64 << 40, "TiB"),
        (1_u64 << 30, "GiB"),
        (1_u64 << 20, "MiB"),
        (1_u64 << 10, "KiB"),
        (1, "B"),
    ];
    let (divisor, unit) = UNITS
        .iter()
        .find(|(divisor, _)| value >= *divisor)
        .copied()
        .expect("bytes unit table includes 1 B");
    let rendered = value as f64 / divisor as f64;
    let number = if rendered < 10.0 {
        format!("{rendered:.1}")
    } else {
        format!("{rendered:.0}")
    };
    let suffix = if per_second {
        format!("{unit}/s")
    } else {
        unit.to_string()
    };
    (number.into(), suffix.into())
}

/// A bar is meaningful only when both the instantaneous reading and its
/// authoritative ceiling are present. Unknown state hides the bar instead of
/// turning it into a zero-percent claim.
fn fraction_of_limit(current: Option<f32>, limit: Option<f32>) -> f32 {
    match (current, limit) {
        (Some(current), Some(limit))
            if current.is_finite() && limit.is_finite() && current >= 0.0 && limit > 0.0 =>
        {
            (current / limit).clamp(0.0, 1.0)
        }
        _ => -1.0,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GpuRuntimeState {
    Active,
    Suspended,
    Unknown,
}

fn gpu_runtime_state(gpu: &sensors::GpuSnapshot) -> GpuRuntimeState {
    match gpu.runtime_status.as_deref().map(str::to_ascii_lowercase) {
        Some(status) if matches!(status.as_str(), "active" | "resuming") => GpuRuntimeState::Active,
        Some(status) if status == "suspended" => GpuRuntimeState::Suspended,
        Some(status) if status == "suspending" => GpuRuntimeState::Unknown,
        _ => match gpu.power_state.as_deref() {
            Some(state) if state.eq_ignore_ascii_case("D0") => GpuRuntimeState::Active,
            Some(state)
                if state
                    .get(..2)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("D3")) =>
            {
                GpuRuntimeState::Suspended
            }
            _ => GpuRuntimeState::Unknown,
        },
    }
}

fn gpu_sort_key(gpu: &sensors::GpuSnapshot) -> (u8, u8) {
    (
        if gpu.boot_vga == Some(true) { 0 } else { 1 },
        match gpu.kind.as_str() {
            "Discrete" => 0,
            "Integrated" => 1,
            _ => 2,
        },
    )
}

/// Localized warning for a slider setpoint that sits outside the firmware
/// clamp range. Returns `(out_of_range, message)`; message is empty when in
/// range.
pub fn warning_for(value: i32, fw_min: i32, fw_max: i32, unit: &str, lang: Lang) -> (bool, String) {
    if value < fw_min {
        (
            true,
            t!(
                "attr.clamp_below",
                locale = lang.code(),
                value = value,
                unit = unit,
                fw_min = fw_min
            )
            .into_owned(),
        )
    } else if value > fw_max {
        (
            true,
            t!(
                "attr.clamp_above",
                locale = lang.code(),
                value = value,
                unit = unit,
                fw_max = fw_max
            )
            .into_owned(),
        )
    } else {
        (false, String::new())
    }
}

fn translate_profile(name: &str, lang: Lang) -> String {
    let key = format!("profile.{name}");
    let translated = t!(&key, locale = lang.code());
    // t! returns the key itself when missing — use raw name in that case.
    if translated == key {
        name.to_string()
    } else {
        translated.into_owned()
    }
}

/// Read one coherent platform-profile observation through the typed daemon
/// boundary. Callers intentionally receive an error instead of falling back
/// to sysfs: the daemon is the sole application-level authority for this
/// state, and preserving the last UI value is safer than mixing authorities.
pub(crate) fn platform_profile_snapshot() -> Result<PlatformProfileSnapshot, client::ClientError> {
    client::connect_typed()?
        .platform_profile_state()
        .map(|response| response.snapshot)
}

fn profile_choice_index(choices: &[String], profile: &str, offset: i32) -> i32 {
    choices
        .iter()
        .position(|choice| choice == profile)
        .map(|index| index as i32 + offset)
        .unwrap_or_else(|| if offset == 0 { -1 } else { 0 })
}

fn fan_display_label(
    fan: Option<&sensors::FanReading>,
    fallback_index: usize,
    auxiliary_index: &mut usize,
) -> String {
    let Some(fan) = fan else {
        return t!("card.fan_n", n = fallback_index).into_owned();
    };
    match fan.role {
        Some(sensors::FanRole::Cpu) => t!("card.fan_cpu").into_owned(),
        Some(sensors::FanRole::Gpu) => t!("card.fan_gpu").into_owned(),
        Some(sensors::FanRole::Auxiliary) => {
            *auxiliary_index += 1;
            if let Some(id) = fan.firmware_id {
                t!(
                    "card.fan_aux_id",
                    n = *auxiliary_index,
                    id = format!("0x{id:08x}")
                )
                .into_owned()
            } else {
                t!("card.fan_aux_n", n = *auxiliary_index).into_owned()
            }
        }
        None => {
            if let Some(id) = fan.firmware_id {
                t!(
                    "card.fan_firmware",
                    channel = fan.channel,
                    id = format!("0x{id:08x}")
                )
                .into_owned()
            } else if let Some(label) = fan.driver_label.as_deref() {
                label.to_string()
            } else {
                t!("card.fan_n", n = fallback_index).into_owned()
            }
        }
    }
}

/// Snapshot preferring the daemon (root — reads true EC fan RPM), falling back
/// to a local read (fan speed limited by the yogafan floor).
pub fn snapshot() -> sensors::Snapshot {
    if let Some(proxy) = client::connect()
        && let Ok(json) = proxy.status()
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&json)
        && let Some(s) = v.get("sensors")
        && let Ok(snap) = serde_json::from_value(s.clone())
    {
        return snap;
    }
    sensors::snapshot().unwrap_or_default()
}

/// Periodic live metrics without the expensive full process inventory.
pub fn telemetry_snapshot() -> sensors::Snapshot {
    if let Some(proxy) = client::connect()
        && let Ok(json) = proxy.telemetry()
        && let Ok(snap) = serde_json::from_str(&json)
    {
        return snap;
    }
    sensors::telemetry_snapshot().unwrap_or_default()
}

/// Serialise concurrent snapshot samples — a Timer that fires while a previous
/// sample is still in flight would otherwise stack worker threads. First tick
/// wins, subsequent ticks are dropped until the in-flight one finishes.
static SAMPLING: AtomicBool = AtomicBool::new(false);
static TELEMETRY_SAMPLING: AtomicBool = AtomicBool::new(false);

fn refresh_with(app: &AppWindow, sampling: &'static AtomicBool, sample: fn() -> sensors::Snapshot) {
    if sampling
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let weak = app.as_weak();
    std::thread::spawn(move || {
        let snap = sample();
        // Both the telemetry and the profile observation cross D-Bus.  Keep
        // them on this worker: `upgrade_in_event_loop` must only project an
        // already-acquired snapshot into Slint properties, never wait for a
        // daemon lock or a system-bus timeout on the render/event loop.
        let profile_state = platform_profile_snapshot();
        let _ = weak.upgrade_in_event_loop(move |app| {
            apply_snapshot(&app, snap, profile_state);
            sampling.store(false, Ordering::Release);
        });
    });
}

/// Fire-and-forget full inventory for explicit refreshes and action read-back.
pub fn refresh_sensors(app: &AppWindow) {
    refresh_with(app, &SAMPLING, snapshot);
}

/// Fire-and-forget live telemetry for Dashboard/Battery timers.
pub fn refresh_telemetry(app: &AppWindow) {
    refresh_with(app, &TELEMETRY_SAMPLING, telemetry_snapshot);
}

fn apply_snapshot(
    app: &AppWindow,
    snap: sensors::Snapshot,
    profile_state: Result<PlatformProfileSnapshot, client::ClientError>,
) {
    app.set_cpu_temp(fmt(snap.cpu_temp_c));
    app.set_nvme_temp(fmt(snap.nvme_temp_c));
    app.set_battery(fmt(snap.battery_percent));
    app.set_ac_state(match snap.ac_online {
        Some(true) => "AC".into(),
        Some(false) => "BAT".into(),
        None => "—".into(),
    });
    app.set_conservation(snap.battery_conservation.unwrap_or(false));
    app.set_has_rapid_charge(snap.rapid_charge.is_some());
    app.set_rapid_charge(snap.rapid_charge.unwrap_or(false));
    app.set_has_fn_lock(snap.fn_lock.is_some());
    app.set_fn_lock(snap.fn_lock.unwrap_or(false));
    app.set_has_usb_charging(snap.usb_charging.is_some());
    app.set_usb_charging(snap.usb_charging.unwrap_or(false));
    app.set_has_camera_privacy(snap.camera_power.is_some());
    // UI: "Camera Privacy" = camera OFF, so we invert the raw camera_power state.
    app.set_camera_privacy(camera_privacy_state(
        snap.camera_power,
        app.get_camera_privacy_enabled(),
    ));

    // GPU control state is not telemetry: it arrives through the domain
    // snapshot in `gpu_view`, which is also the only writer of
    // `bridge_available`. Two asynchronous writers made the mode selector
    // appear and disappear depending on which refresh finished last.
    app.set_fan_curve_supported(snap.fan_curve.is_some());
    // Slint receives one complete ten-row model, never the three firmware
    // tables. Preserve the local model while dragging or while unapplied edits
    // exist so telemetry refresh cannot make a point jump.
    if let Some(curve) = &snap.fan_curve
        && !app.get_fan_curve_editing()
        && !app.get_fan_curve_dirty()
        && !app.get_fan_curve_previewing()
    {
        let presentation = fan_curve_presentation(&snap.fan_tables, curve);
        app.set_fan_curve_points(ModelRc::new(VecModel::from(
            presentation
                .points
                .iter()
                .map(|point| crate::FanCurvePoint {
                    index: point.index as i32,
                    level: point.level as i32,
                    cpu_temperature: point.cpu_temperature as i32,
                    gpu_temperature: point.gpu_temperature as i32,
                    cpu_rpm: point.cpu_rpm as i32,
                    gpu_rpm: point.gpu_rpm as i32,
                })
                .collect::<Vec<_>>(),
        )));
    }

    app.set_cpu_freq(fmt(snap.cpu_freq_mhz));
    app.set_cpu_util(fmt_f(snap.cpu_util_pct));
    app.set_cpu_power(fmt_f(snap.cpu_power_w));
    app.set_has_cpu_power(snap.cpu_power_w.is_some());
    app.set_cpu_power_frac(fraction_of_limit(snap.cpu_power_w, snap.cpu_power_limit_w));
    app.set_mem_used(fmt_f(snap.mem_used_gib));
    app.set_mem_total(fmt_f(snap.mem_total_gib));
    app.set_mem_temp(fmt(snap.memory_temp_c));
    app.set_has_mem_temp(snap.memory_temp_c.is_some());

    // ── Battery details ─────────────────────────────────────────────
    let lang = crate::i18n::effective_lang();
    let status_key = match snap.battery_status.as_deref() {
        Some("Charging") => "battery.status_charging",
        Some("Discharging") => "battery.status_discharging",
        Some("Full") => "battery.status_full",
        Some("Not charging") | Some("Idle") => "battery.status_idle",
        _ => "battery.status_unknown",
    };
    app.set_bat_status(t!(status_key, locale = lang.code()).as_ref().into());
    let battery_power_active =
        battery_power_is_active(snap.battery_status.as_deref(), snap.battery_power_w);
    app.set_has_bat_power(battery_power_active);
    app.set_bat_power(
        match snap.battery_power_w.filter(|_| battery_power_active) {
            Some(w) => format!("{:+.1} W", w).into(),
            None => "—".into(),
        },
    );
    app.set_system_power(match snap.system_power_w {
        Some(w) => format!("{w:.1} W").into(),
        None => "—".into(),
    });
    app.set_has_system_power(snap.system_power_w.is_some());
    app.set_bat_voltage(match snap.battery_voltage_v {
        Some(v) => format!("{v:.2} V").into(),
        None => "—".into(),
    });
    app.set_bat_energy_now(match snap.battery_energy_now_wh {
        Some(v) => format!("{v:.1} Wh").into(),
        None => "—".into(),
    });
    app.set_bat_energy_full(match snap.battery_energy_full_wh {
        Some(v) => format!("{v:.1} Wh").into(),
        None => "—".into(),
    });
    app.set_bat_energy_design(match snap.battery_energy_full_design_wh {
        Some(v) => format!("{v:.1} Wh").into(),
        None => "—".into(),
    });
    app.set_bat_cycles(match snap.battery_cycle_count {
        Some(v) => v.to_string().into(),
        None => "—".into(),
    });
    app.set_bat_temp(match snap.battery_temp_c {
        Some(t) => format!("{t} °C").into(),
        None => "—".into(),
    });
    app.set_bat_model(
        snap.battery_model
            .clone()
            .unwrap_or_else(|| "—".into())
            .into(),
    );
    app.set_bat_tech(match snap.battery_technology.as_deref() {
        // Kernel power_supply "technology" values; anything unknown shows raw.
        Some("lithium-polymer" | "Li-poly") => t!("battery.tech_li_poly", locale = lang.code())
            .as_ref()
            .into(),
        Some("lithium-ion" | "Li-ion") => t!("battery.tech_li_ion", locale = lang.code())
            .as_ref()
            .into(),
        Some(other) => other.into(),
        None => "—".into(),
    });
    match (
        snap.battery_energy_full_wh,
        snap.battery_energy_full_design_wh,
    ) {
        (Some(full), Some(design)) if design > 0.0 => {
            let frac = (full / design).clamp(0.0, 1.0);
            app.set_bat_health_pct(format!("{:.0}%", frac * 100.0).into());
            app.set_bat_health_frac(frac);
        }
        _ => {
            app.set_bat_health_pct("—".into());
            app.set_bat_health_frac(0.0);
        }
    }

    // A gauge is meaningful only with a firmware-declared ceiling. Never
    // substitute a model-specific or guessed RPM value.
    let fan_max_for = |_i: usize| -> Option<f32> {
        snap.fan_max_rpm
            .first()
            .copied()
            .filter(|&v| v > 0)
            .map(|v| v as f32)
    };
    let frac_pct = |v: Option<f32>| v.map(|x| (x / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0);
    let frac_temp = |v: Option<i64>| v.map(|x| (x as f32 / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0);
    // Rough max clocks for progress-bar normalization — good enough for a
    // visual indicator, not a spec-accurate reference.
    const MAX_CPU_FREQ_MHZ: f32 = 5500.0;
    const MAX_GPU_FREQ_MHZ: f32 = 2800.0;
    let frac_freq =
        |v: Option<i64>, max: f32| v.map(|x| (x as f32 / max).clamp(0.0, 1.0)).unwrap_or(0.0);
    app.set_cpu_util_frac(frac_pct(snap.cpu_util_pct));
    app.set_cpu_temp_frac(frac_temp(snap.cpu_temp_c));
    app.set_cpu_freq_frac(frac_freq(snap.cpu_freq_mhz, MAX_CPU_FREQ_MHZ));
    app.set_battery_frac(frac_pct(snap.battery_percent.map(|v| v as f32)));
    let mem_frac = match (snap.mem_used_gib, snap.mem_total_gib) {
        (Some(u), Some(t)) if t > 0.0 => (u / t).clamp(0.0, 1.0),
        _ => 0.0,
    };
    app.set_mem_frac(mem_frac);
    app.set_mem_temp_frac(
        snap.memory_temp_c
            .map(|value| (value as f32 / 100.0).clamp(0.0, 1.0))
            .unwrap_or(-1.0),
    );
    let displayed_fans: Vec<(i64, Option<&sensors::FanReading>)> = if snap.fan_readings.is_empty() {
        snap.fans.iter().copied().map(|rpm| (rpm, None)).collect()
    } else {
        snap.fan_readings
            .iter()
            .map(|fan| (fan.rpm, Some(fan)))
            .collect()
    };
    // Overall fan gauge = HIGHEST per-fan fraction. Firmware exposes one
    // cross-record ceiling (fan_max_rpm has a single element), so every
    // channel is normalised against that shared max.
    let peak_frac = displayed_fans
        .iter()
        .enumerate()
        .filter_map(|(i, &(rpm, _))| fan_max_for(i).map(|max| (rpm as f32 / max).clamp(0.0, 1.0)))
        .fold(0.0_f32, f32::max);
    app.set_fan_frac(peak_frac);

    // Per-fan model — every entry normalised against the shared firmware max.
    let mut auxiliary_index = 0;
    let fan_entries: Vec<FanEntry> = displayed_fans
        .iter()
        .enumerate()
        .map(|(i, &(rpm, fan))| FanEntry {
            label: fan_display_label(fan, i + 1, &mut auxiliary_index).into(),
            rpm: rpm.to_string().into(),
            // Negative hides the progress bar in MetricRow instead of
            // pretending an unverified ceiling is a percentage.
            fraction: fan_max_for(i)
                .map(|max| (rpm as f32 / max).clamp(0.0, 1.0))
                .unwrap_or(-1.0),
        })
        .collect();
    app.set_fans(ModelRc::new(VecModel::from(fan_entries)));

    // Extra temperatures — chassis / Wi-Fi / SSDs. Normalise the fraction
    // against a 100°C scale so the bar visually matches CPU/GPU temp bars.
    // Sensors ship i18n keys (chassis / wifi / nvme:<n> / drive:<n>) so
    // the label matches the GUI's chosen language, not the daemon's.
    let translate_temp_label = |key: &str| -> String {
        if let Some(idx) = key.strip_prefix("nvme:") {
            let n: u32 = idx.parse().unwrap_or(1);
            return t!("temp.nvme_n", locale = lang.code(), n = n).into_owned();
        }
        if let Some(idx) = key.strip_prefix("drive:") {
            let n: u32 = idx.parse().unwrap_or(1);
            return t!("temp.drive_n", locale = lang.code(), n = n).into_owned();
        }
        match key {
            "acpi" => t!("temp.acpi", locale = lang.code()).into_owned(),
            // Older daemons still send "chassis" for the ACPI zone.
            "chassis" => t!("temp.chassis", locale = lang.code()).into_owned(),
            "wifi" => t!("temp.wifi", locale = lang.code()).into_owned(),
            other => other.to_string(),
        }
    };
    let extra_temp_entries: Vec<TempEntry> = snap
        .extra_temps
        .iter()
        .map(|t| TempEntry {
            label: translate_temp_label(&t.label).into(),
            value: t.c.to_string().into(),
            fraction: (t.c as f32 / 100.0).clamp(0.0, 1.0),
        })
        .collect();
    app.set_extra_temps(ModelRc::new(VecModel::from(extra_temp_entries)));

    // Storage combines two distinct read-only sources without guessing:
    // block-device counters provide I/O/utilization, while filesystem usage
    // is present only when core proved a mount belongs to exactly one disk.
    let storage_entries: Vec<StorageEntry> = snap
        .storage
        .iter()
        .enumerate()
        .map(|(index, drive)| {
            let (used, used_unit) = fmt_binary_bytes(drive.filesystem_used_bytes, false);
            let (total, total_unit) = fmt_binary_bytes(drive.filesystem_total_bytes, false);
            let (read, read_unit) = fmt_binary_bytes(drive.read_bytes_per_sec, true);
            let (write, write_unit) = fmt_binary_bytes(drive.write_bytes_per_sec, true);
            let utilization_fraction = drive
                .active_time_fraction
                .filter(|value| value.is_finite() && *value >= 0.0)
                .map(|value| value.clamp(0.0, 1.0));
            StorageEntry {
                title: drive
                    .model
                    .as_deref()
                    .filter(|model| !model.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        format!("{} {}", t!("card.storage", locale = lang.code()), index + 1)
                    })
                    .into(),
                temperature: fmt(drive.temperature_c),
                capacity: if drive.filesystem_used_bytes.is_some()
                    && drive.filesystem_total_bytes.is_some()
                {
                    format!("{used} {used_unit} / {total} {total_unit}").into()
                } else {
                    "—".into()
                },
                capacity_frac: match (drive.filesystem_used_bytes, drive.filesystem_total_bytes) {
                    (Some(used), Some(total)) if total > 0 => {
                        (used as f64 / total as f64).clamp(0.0, 1.0) as f32
                    }
                    _ => -1.0,
                },
                read_rate: format!("{read} {read_unit}").into(),
                write_rate: format!("{write} {write_unit}").into(),
                utilization: utilization_fraction
                    .map(|value| format!("{:.0}", value * 100.0))
                    .unwrap_or_else(|| "—".into())
                    .into(),
                utilization_frac: utilization_fraction.unwrap_or(-1.0),
                temperature_frac: drive
                    .temperature_c
                    .map(|value| (value as f32 / 100.0).clamp(0.0, 1.0))
                    .unwrap_or(-1.0),
            }
        })
        .collect();
    app.set_storage(ModelRc::new(VecModel::from(storage_entries)));

    // One DomainCard per GPU. Put the firmware-selected boot VGA first, then
    // keep the discrete card ahead of the integrated card. Do not rely on
    // PCI/DRM enumeration order, which changes with boot topology.
    let mut gpu_snapshots = snap.gpus.clone();
    gpu_snapshots.sort_by_key(gpu_sort_key);
    // `subtitle` mirrors the vendor label the user sees; `has_vram` gates the
    // VRAM row so iGPUs (no dedicated pool) hide it without an "n/a"
    // placeholder.
    let gpu_entries: Vec<GpuEntry> = gpu_snapshots
        .iter()
        .map(|g| {
            let subtitle = g
                .model
                .clone()
                .unwrap_or_else(|| format!("{} {}", g.vendor, g.kind));
            let runtime_state = gpu_runtime_state(g);
            let active = runtime_state == GpuRuntimeState::Active;
            // The reason a GPU is or is not usable is the domain's verdict,
            // published as `dgpu_status_text`. Telemetry must not invent a
            // second explanation from driver binding: that produced cards
            // saying "driver not bound" when the real reason was the active
            // firmware mode. Integrated GPUs have no such policy, so their
            // runtime state is the whole story.
            let domain_status = app.get_dgpu_status_text().to_string();
            let status = if g.kind == "Discrete" && !domain_status.is_empty() {
                domain_status
            } else if active {
                t!("card.gpu_active", locale = lang.code()).into_owned()
            } else if runtime_state == GpuRuntimeState::Suspended {
                t!("card.gpu_suspended", locale = lang.code()).into_owned()
            } else {
                t!("card.gpu_state_unknown", locale = lang.code()).into_owned()
            };
            GpuEntry {
                subtitle: subtitle.into(),
                status: status.into(),
                active,
                boot_vga: g.boot_vga == Some(true),
                freq: fmt(g.freq_mhz),
                util: fmt_f(g.util_pct),
                power: fmt_f(g.power_w),
                temp: fmt(g.temp_c),
                vram_used: g
                    .vram_used_mb
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "—".into())
                    .into(),
                vram_total: g
                    .vram_total_mb
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "—".into())
                    .into(),
                freq_frac: frac_freq(g.freq_mhz, MAX_GPU_FREQ_MHZ),
                util_frac: frac_pct(g.util_pct),
                temp_frac: frac_temp(g.temp_c),
                vram_frac: match (g.vram_used_mb, g.vram_total_mb) {
                    (Some(u), Some(t)) if t > 0 => (u as f32 / t as f32).clamp(0.0, 1.0),
                    _ => 0.0,
                },
                power_frac: fraction_of_limit(g.power_w, g.power_limit_w),
                has_vram: g.vram_total_mb.is_some(),
            }
        })
        .collect();
    app.set_gpus(ModelRc::new(VecModel::from(gpu_entries)));
    match profile_state {
        Ok(profile_state) => {
            let current_index =
                profile_choice_index(&profile_state.choices, &profile_state.active, 0);
            debug_assert!(
                current_index >= 0,
                "typed client validates the active profile choice"
            );
            app.set_profile(profile_state.active.as_str().into());
            app.set_profile_index(current_index);
            let lang = crate::i18n::effective_lang();
            let choices: Vec<SharedString> = profile_state
                .choices
                .iter()
                .map(|choice| choice.as_str().into())
                .collect();
            let choices_display: Vec<SharedString> = profile_state
                .choices
                .iter()
                .map(|choice| translate_profile(choice, lang).into())
                .collect();
            // Power-source automation UI: option 0 disables, the rest mirror the
            // profile choices; stored values resolve back to an index so a stale
            // config entry (profile no longer offered) degrades to "off".
            let config = legionix_core::GuiConfig::load();
            let profile_index_of = |value: &str| -> i32 {
                if value.is_empty() {
                    0
                } else {
                    profile_choice_index(&profile_state.choices, value, 1)
                }
            };
            app.set_profile_on_ac_index(profile_index_of(&config.profile_on_ac));
            app.set_profile_on_battery_index(profile_index_of(&config.profile_on_battery));
            app.set_tray_icon_style_index(legionix_core::gui_config::tray_icon_style_index(
                &config.tray_icon_style,
            ) as i32);
            let mut auto_profile_options: Vec<SharedString> = vec![app.get_t().auto_profile_off];
            auto_profile_options.extend(choices_display.iter().cloned());
            app.set_auto_profile_options(ModelRc::new(VecModel::from(auto_profile_options)));
            let custom_profile_option = profile_state
                .choices
                .iter()
                .position(|choice| choice == "custom")
                .map(|index| index as i32 + 1)
                .unwrap_or(-1);
            app.set_custom_profile_option_index(custom_profile_option);
            app.set_custom_profile_available(
                profile_state
                    .choices
                    .iter()
                    .any(|choice| choice == "custom"),
            );
            let preset_names = preset::Store::load()
                .unwrap_or_default()
                .presets
                .into_iter()
                .map(|preset| preset.name)
                .collect::<Vec<_>>();
            let automation_preset_options = std::iter::once(app.get_t().auto_profile_off)
                .chain(
                    preset_names
                        .iter()
                        .map(|name| SharedString::from(name.as_str())),
                )
                .collect::<Vec<_>>();
            app.set_automation_preset_options(ModelRc::new(VecModel::from(
                automation_preset_options,
            )));
            let preset_index_of = |value: &str| -> i32 {
                preset_names
                    .iter()
                    .position(|name| name == value)
                    .map(|index| index as i32 + 1)
                    .unwrap_or(0)
            };
            app.set_preset_on_ac_index(preset_index_of(&config.preset_on_ac));
            app.set_preset_on_battery_index(preset_index_of(&config.preset_on_battery));
            let app_rules: Vec<crate::AppRuleRow> = config
                .app_profile_rules
                .iter()
                .map(|rule| crate::AppRuleRow {
                    pattern: rule.pattern.as_str().into(),
                    profile: translate_profile(&rule.profile, lang).into(),
                    preset: rule.preset.as_str().into(),
                })
                .collect();
            app.set_app_rules(ModelRc::new(VecModel::from(app_rules)));

            app.set_choices(ModelRc::new(VecModel::from(choices)));
            app.set_choices_display(ModelRc::new(VecModel::from(choices_display)));
        }
        Err(error) => {
            log::debug!("platform-profile refresh unavailable; preserving prior UI state: {error}");
        }
    }
}

fn battery_power_is_active(status: Option<&str>, power_w: Option<f32>) -> bool {
    matches!(status, Some("Charging" | "Discharging"))
        && power_w.is_some_and(|watts| watts.abs() >= 0.05)
}

fn camera_privacy_state(camera_power: Option<bool>, write_enabled: bool) -> bool {
    write_enabled && camera_power.is_some_and(|powered| !powered)
}

#[derive(Debug, PartialEq, Eq)]
struct FanCurveDisplayPoint {
    index: usize,
    level: u8,
    cpu_temperature: u32,
    gpu_temperature: u32,
    cpu_rpm: u32,
    gpu_rpm: u32,
}

#[derive(Debug, PartialEq, Eq)]
struct FanCurvePresentation {
    validated_layout: bool,
    points: Vec<FanCurveDisplayPoint>,
}

fn fan_curve_presentation(
    tables: &[sensors::FanTableSnapshot],
    levels: &[u8],
) -> FanCurvePresentation {
    let custom = tables
        .iter()
        .filter(|table| {
            table.mode == 0xff && table.speeds_rpm.len() == 10 && table.temps_c.len() == 10
        })
        .collect::<Vec<_>>();

    let find = |fan_id, sensor_id| {
        custom
            .iter()
            .copied()
            .find(|table| table.fan_id == fan_id && table.sensor_id == sensor_id)
    };
    let v3 = if custom.len() == 3 {
        match (find(1, 1), find(1, 4), find(2, 5)) {
            (Some(low), Some(high), Some(gpu)) => Some((low, high, gpu)),
            _ => None,
        }
    } else {
        None
    }
    .filter(|(low, high, gpu)| {
        let rpm_axis_valid = |table: &sensors::FanTableSnapshot| {
            table.speeds_rpm.first() < table.speeds_rpm.last()
                && table.speeds_rpm.windows(2).all(|pair| pair[0] <= pair[1])
        };
        low.temps_c[..3].iter().all(|temp| *temp < 127)
            && low.temps_c[..3].windows(2).all(|pair| pair[0] < pair[1])
            && low.temps_c[3..].iter().all(|temp| *temp == 127)
            && high.temps_c.iter().all(|temp| *temp < 127)
            && high.temps_c.windows(2).all(|pair| pair[0] <= pair[1])
            && gpu.temps_c.iter().all(|temp| *temp < 127)
            && gpu.temps_c.windows(2).all(|pair| pair[0] <= pair[1])
            && low.speeds_rpm == high.speeds_rpm
            && [*low, *high, *gpu].into_iter().all(rpm_axis_valid)
    });

    if let Some((low, high, gpu)) = v3 {
        let points = (0..10)
            .map(|stage| {
                let low_temperature = low.temps_c[stage];
                let cpu_temperature = if low_temperature == 127 {
                    high.temps_c[stage]
                } else {
                    low_temperature
                };
                FanCurveDisplayPoint {
                    index: stage + 1,
                    level: levels.get(stage).copied().unwrap_or(stage as u8 + 1),
                    cpu_temperature,
                    gpu_temperature: gpu.temps_c[stage],
                    cpu_rpm: high.speeds_rpm[stage],
                    gpu_rpm: gpu.speeds_rpm[stage],
                }
            })
            .collect();
        return FanCurvePresentation {
            validated_layout: true,
            points,
        };
    }

    FanCurvePresentation {
        validated_layout: false,
        points: (0..10)
            .map(|stage| FanCurveDisplayPoint {
                index: stage + 1,
                level: levels.get(stage).copied().unwrap_or(stage as u8 + 1),
                cpu_temperature: 0,
                gpu_temperature: 0,
                cpu_rpm: 0,
                gpu_rpm: 0,
            })
            .collect(),
    }
}

/// Read CPU model name via procfs and return a compact form (trims marketing
/// suffixes like "with Radeon Graphics").
fn cpu_model_short() -> Option<String> {
    use procfs::Current;
    let cpuinfo = match procfs::CpuInfo::current() {
        Ok(c) => c,
        Err(e) => {
            log::debug!("procfs cpuinfo failed: {e}");
            return None;
        }
    };
    let raw = cpuinfo.model_name(0)?.to_string();
    Some(
        raw.split(" with ")
            .next()
            .unwrap_or(&raw)
            .trim()
            .to_string(),
    )
}

pub fn refresh_models(app: &AppWindow) {
    if let Some(m) = cpu_model_short() {
        app.set_cpu_model(m.into());
    }
    let device = system::model_short();
    if !device.is_empty() {
        app.set_device_model(device.into());
    }
}

pub fn load_attrs(app: &AppWindow, lang: Lang) {
    let attrs = match attributes::list() {
        Ok(attrs) => {
            log::info!(
                "performance controls: {} firmware attributes exposed: {}",
                attrs.len(),
                attrs
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            attrs
        }
        Err(e) => {
            log::warn!(
                "performance controls unavailable: firmware attribute discovery failed: {e}"
            );
            Vec::new()
        }
    };
    let rows: Vec<AttrRow> = attrs
        .into_iter()
        .map(|a| {
            let (title, desc, unit) = match labels::label(&a.name, lang) {
                Some(l) => (l.title, l.desc, l.unit.to_string()),
                None => (a.display_name.clone(), String::new(), String::new()),
            };
            let live = a.current as i32;
            let fw_min = a.min as i32;
            let fw_max = a.max as i32;
            let value = live;
            let (out_of_range, warning) = warning_for(value, fw_min, fw_max, &unit, lang);
            let display_min = fw_min.min(value);
            let display_max = fw_max.max(value);
            AttrRow {
                name: a.name.as_str().into(),
                title: title.into(),
                desc: desc.into(),
                unit: unit.into(),
                value,
                min: display_min,
                max: display_max,
                fw_min,
                fw_max,
                step: a.increment.unwrap_or(1).max(1) as i32,
                live,
                reference: value,
                out_of_range,
                dirty: false,
                warning: warning.into(),
            }
        })
        .collect();
    let (gpu, cpu): (Vec<AttrRow>, Vec<AttrRow>) =
        rows.into_iter().partition(|r| r.name.starts_with("gpu"));
    app.set_cpu_attrs(ModelRc::new(VecModel::from(cpu)));
    app.set_gpu_attrs(ModelRc::new(VecModel::from(gpu)));
}

fn profile_tunable_rows(
    records: Vec<legionix_core::profile_tuning::ProfileTunable>,
    lang: Lang,
) -> Vec<AttrRow> {
    records
        .into_iter()
        .map(|record| {
            let label = labels::label(&record.name, lang);
            let title = label
                .as_ref()
                .map(|label| label.title.as_str())
                .unwrap_or(record.name.as_str());
            let profile = translate_profile(&record.profile, lang);
            AttrRow {
                name: format!("{:08x}", record.raw_id).into(),
                title: format!("{profile} · {title}").into(),
                desc: label
                    .as_ref()
                    .map(|label| label.desc.as_str())
                    .unwrap_or_default()
                    .into(),
                unit: label.map(|label| label.unit).unwrap_or_default().into(),
                value: record.current as i32,
                min: record.min as i32,
                max: record.max as i32,
                fw_min: record.min as i32,
                fw_max: record.max as i32,
                step: record.step as i32,
                live: record.current as i32,
                reference: record.current as i32,
                out_of_range: false,
                dirty: false,
                warning: "".into(),
            }
        })
        .collect()
}

pub fn set_profile_tunables(
    app: &AppWindow,
    records: Vec<legionix_core::profile_tuning::ProfileTunable>,
    lang: Lang,
) {
    app.set_firmware_profile_attrs(ModelRc::new(VecModel::from(profile_tunable_rows(
        records, lang,
    ))));
    app.set_firmware_profile_has_dirty(false);
}

pub fn load_profile_tunables(app: &AppWindow, lang: Lang) {
    let records = client::connect()
        .and_then(|proxy| proxy.profile_tunables().ok())
        .and_then(|json| serde_json::from_str(&json).ok())
        .or_else(|| legionix_core::profile_tuning::list().ok())
        .unwrap_or_default();
    set_profile_tunables(app, records, lang);
}

/// Update only the firmware-derived fields (live, fw bounds, warning,
/// out_of_range) on each existing row. Preserves the user's slider setpoint,
/// dirty flag and reference — so Apply/preset flows can refresh the "live"
/// column without wiping the in-progress UI state.
pub fn refresh_live(app: &AppWindow, lang: Lang) {
    let fresh: BTreeMap<String, legionix_core::firmware::attributes::Attribute> =
        attributes::list()
            .unwrap_or_default()
            .into_iter()
            .map(|a| (a.name.clone(), a))
            .collect();
    for model in [app.get_cpu_attrs(), app.get_gpu_attrs()] {
        for i in 0..model.row_count() {
            if let Some(mut row) = model.row_data(i)
                && let Some(a) = fresh.get(row.name.as_str())
            {
                let live = a.current as i32;
                let fw_min = a.min as i32;
                let fw_max = a.max as i32;
                row.live = live;
                row.fw_min = fw_min;
                row.fw_max = fw_max;
                row.step = a.increment.unwrap_or(1).max(1) as i32;
                row.min = fw_min.min(row.value).min(row.reference);
                row.max = fw_max.max(row.value).max(row.reference);
                let (oor, warn) = warning_for(row.value, fw_min, fw_max, row.unit.as_str(), lang);
                row.out_of_range = oor;
                row.warning = warn.into();
                model.set_row_data(i, row);
            }
        }
    }
}

pub fn load_sysinfo(app: &AppWindow, lang: Lang) {
    let rows: Vec<InfoRow> = system::collect(lang)
        .into_iter()
        .map(|it| InfoRow {
            key: t!(it.key, locale = lang.code()).as_ref().into(),
            value: it.value.into(),
        })
        .collect();
    app.set_sysinfo(ModelRc::new(VecModel::from(rows)));
}

fn firmware_reconciled_preset_store() -> Result<(preset::Store, Vec<Attribute>, String), String> {
    let profile = platform_profile_snapshot()
        .map_err(|error| format!("platform-profile state unavailable: {error}"))?
        .active;
    let live: Vec<Attribute> = attributes::list().unwrap_or_default();
    let fan_curve = legionix_core::profile::allows_attribute_writes(&profile)
        .then(|| legionix_core::wmi_bridge::get_fan_curve().ok())
        .flatten();
    let store = preset::Store::reconcile_effective_persisted(
        &profile,
        &live,
        fan_curve.as_ref().map(|curve| curve.as_slice()),
    )
    .unwrap_or_else(|error| {
        log::warn!("preset effective-state reconciliation failed: {error}");
        preset::Store::load().unwrap_or_default()
    });
    log::debug!(
        "preset effective-state: profile={profile}; selected={:?}; effective={:?}",
        store.active,
        store.effective_active
    );
    Ok((store, live, profile))
}

fn apply_effective_preset_state(
    app: &AppWindow,
    store: &preset::Store,
    live: &[Attribute],
) -> String {
    let active = store.active().cloned();
    let active_idx = active.as_ref().and_then(|item| {
        store
            .presets
            .iter()
            .position(|preset| preset.name == item.name)
    });
    let active_name = active_idx
        .and_then(|index| store.presets.get(index).map(|preset| preset.name.clone()))
        .unwrap_or_default();
    let preset_live_dirty = match active.as_ref() {
        Some(item) => item.attrs.iter().any(|(name, want)| {
            live.iter()
                .find(|attribute| &attribute.name == name)
                .map(|attribute| attribute.current != *want)
                .unwrap_or(false)
        }),
        None => false,
    };
    app.set_preset_live_dirty(preset_live_dirty);
    set_active_preset_tray_color(app, active.as_ref());
    app.set_active_preset_index(active_idx.map(|index| index as i32).unwrap_or(-1));
    app.set_active_preset_name(active_name.clone().into());
    active_name
}

/// Low-frequency runtime reconciliation that does not disturb the preset
/// currently selected or being edited in the UI.
pub fn refresh_effective_preset(app: &AppWindow) {
    let previous = app.get_active_preset_name().to_string();
    let (store, live, profile) = match firmware_reconciled_preset_store() {
        Ok(state) => state,
        Err(error) => {
            log::debug!(
                "effective preset refresh skipped without authoritative profile state: {error}"
            );
            return;
        }
    };
    let active_name = apply_effective_preset_state(app, &store, &live);
    if previous != active_name {
        log::info!(
            "firmware state changed effective preset: profile={profile}; {previous:?} -> {active_name:?}"
        );
    }
}

pub fn load_presets(app: &AppWindow) {
    static BASELINE_CAPTURE_STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if BASELINE_CAPTURE_STARTED.set(()).is_ok() {
        let weak = app.as_weak();
        std::thread::spawn(move || match baseline::refresh_store() {
            Ok(store) => {
                log::info!(
                    "firmware baseline inventory refreshed: {} compatibility capture(s)",
                    store.captures.len()
                );
                let _ = weak.upgrade_in_event_loop(|app| load_baseline_sources(&app));
            }
            Err(error) => log::debug!(
                "firmware baseline inventory unavailable; preserving any prior capture: {error}"
            ),
        });
    }
    load_baseline_sources(app);
    let (store, live) = match firmware_reconciled_preset_store() {
        Ok((store, live, _)) => (store, live),
        Err(error) => {
            log::debug!(
                "preset reconciliation skipped without authoritative profile state: {error}"
            );
            (
                preset::Store::load().unwrap_or_default(),
                attributes::list().unwrap_or_default(),
            )
        }
    };
    let names_raw: Vec<String> = store.presets.iter().map(|p| p.name.clone()).collect();
    let names: Vec<SharedString> = names_raw.iter().map(|name| name.as_str().into()).collect();
    let active_name = apply_effective_preset_state(app, &store, &live);
    let previous_selected = app.get_selected_preset_name().to_string();
    let previous_editor = app.get_editor_preset_name().to_string();
    let (selected_name, editor_name) = reconcile_preset_selection(
        &names_raw,
        &active_name,
        &previous_selected,
        &previous_editor,
    );
    let selected_idx = names_raw
        .iter()
        .position(|name| name == &selected_name)
        .map(|index| index as i32)
        .unwrap_or(-1);
    set_selected_preset_tray_color(app, store.find(&selected_name));
    app.set_presets(ModelRc::new(VecModel::from(names)));
    app.set_selected_preset_index(selected_idx);
    app.set_selected_preset_name(selected_name.into());
    app.set_editor_preset_name(editor_name.into());
}

fn set_active_preset_tray_color(app: &AppWindow, active: Option<&preset::Preset>) {
    let parsed = active
        .and_then(|item| item.tray_color.as_deref())
        .and_then(preset::parse_tray_color);
    let [r, g, b] = parsed.unwrap_or([0x8B, 0x6F, 0xB0]);
    // YIQ brightness is sufficient for choosing readable black/white control
    // text over arbitrary user-provided #RRGGBB accents.
    let use_dark_text = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 >= 160_000;
    app.set_active_preset_tray_color(slint::Color::from_rgb_u8(r, g, b));
    app.set_active_preset_has_tray_color(parsed.is_some());
    app.set_active_preset_dark_color_text(use_dark_text);
}

pub fn set_selected_preset_tray_color(app: &AppWindow, selected: Option<&preset::Preset>) {
    let parsed = selected
        .and_then(|item| item.tray_color.as_deref())
        .and_then(preset::parse_tray_color);
    let [r, g, b] = parsed.unwrap_or([0x8B, 0x6F, 0xB0]);
    app.set_selected_preset_tray_color(slint::Color::from_rgb_u8(r, g, b));
    app.set_selected_preset_has_tray_color(parsed.is_some());
    app.set_selected_preset_tray_color_hex(
        selected
            .and_then(|item| item.tray_color.as_deref())
            .and_then(preset::normalize_tray_color)
            .unwrap_or_default()
            .into(),
    );
}

fn reconcile_preset_selection(
    names: &[String],
    active: &str,
    selected: &str,
    editor: &str,
) -> (String, String) {
    let contains = |candidate: &str| names.iter().any(|name| name == candidate);
    let selected = if contains(selected) {
        selected.to_owned()
    } else if contains(active) {
        active.to_owned()
    } else {
        names.first().cloned().unwrap_or_default()
    };
    let editor = if contains(editor) {
        editor.to_owned()
    } else {
        String::new()
    };
    (selected, editor)
}

pub fn load_baseline_sources(app: &AppWindow) {
    let lang = crate::i18n::effective_lang();
    let sources = baseline::BaselineStore::load()
        .and_then(|store| {
            Ok(store
                .current_capture()?
                .map(|capture| capture.performance_defaults())
                .unwrap_or_default())
        })
        .unwrap_or_default()
        .into_iter();
    let mut keys = vec![SharedString::default()];
    let mut labels = vec![
        t!("preset.source_current", locale = lang.code())
            .as_ref()
            .into(),
    ];
    for source in sources {
        let profile = translate_profile(&source.profile, lang);
        let label = if source.complete {
            profile
        } else {
            t!(
                "preset.partial_source",
                locale = lang.code(),
                profile = profile
            )
            .into_owned()
        };
        keys.push(source.profile.into());
        labels.push(label.into());
    }
    app.set_preset_source_keys(ModelRc::new(VecModel::from(keys)));
    app.set_preset_source_labels(ModelRc::new(VecModel::from(labels)));
}

pub fn baseline_defaults(profile: &str) -> Result<baseline::PerformanceDefaults, String> {
    let store = baseline::BaselineStore::load().map_err(|error| error.to_string())?;
    let capture = store
        .current_capture()
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "no firmware baseline matches this machine and BIOS".to_owned())?;
    capture
        .performance_defaults()
        .into_iter()
        .find(|source| source.profile == profile)
        .ok_or_else(|| format!("no known firmware performance defaults for {profile}"))
}

#[derive(Clone, Copy)]
enum StatusTone {
    Info = 0,
    Success = 1,
    Warning = 2,
    Error = 3,
}

fn show_status(app: &AppWindow, text: impl Into<SharedString>, tone: StatusTone) {
    let text = localize_error(text.into());
    app.set_status_tone(tone as i32);
    app.set_status_action_kind(0);
    // Repeated identical messages still need to restart the toast timer.
    app.set_status_text("".into());
    app.set_status_text(text);
}

fn localize_error(text: SharedString) -> SharedString {
    let raw = text.as_str();
    if raw.contains(legionix_core::error_codes::CUSTOM_PROFILE_REQUIRES_AC)
        || raw.contains("custom profile requires AC power")
    {
        return t!("status.custom_profile_requires_ac").into_owned().into();
    }
    if raw.contains(legionix_core::error_codes::AC_STATE_UNKNOWN)
        || raw.contains("cannot confirm AC power for custom profile")
    {
        return t!("status.ac_state_unknown").into_owned().into();
    }
    text
}

fn looks_like_localized_error(text: &str) -> bool {
    let lang = crate::i18n::effective_lang();
    [
        t!("status.error", detail = "", locale = lang.code()).into_owned(),
        t!("status.errors", detail = "", locale = lang.code()).into_owned(),
    ]
    .into_iter()
    .map(|prefix| prefix.trim().to_string())
    .any(|prefix| !prefix.is_empty() && text.starts_with(&prefix))
}

pub fn status_line(app: &AppWindow, text: impl Into<SharedString>) {
    let text = localize_error(text.into());
    let tone = if looks_like_localized_error(text.as_str()) {
        StatusTone::Error
    } else {
        StatusTone::Info
    };
    show_status(app, text, tone);
}

pub fn status_success(app: &AppWindow, text: impl Into<SharedString>) {
    show_status(app, text, StatusTone::Success);
}

pub fn status_warning(app: &AppWindow, text: impl Into<SharedString>) {
    show_status(app, text, StatusTone::Warning);
}

pub fn status_error(app: &AppWindow, text: impl Into<SharedString>) {
    show_status(app, text, StatusTone::Error);
}

// ── Import helpers ────────────────────────────────────────────────────────────

/// How to handle a name collision during import.
pub enum Resolution {
    Skip,
    Overwrite,
    Rename(String),
}

/// Parse a legionix preset JSON file (array or single object) without touching
/// the store.
pub fn parse_file(path: &Path) -> Result<Vec<preset::Preset>, String> {
    let json = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    preset::Store::parse_presets(&json).map_err(|e| e.to_string())
}

/// Merge `imported` into the on-disk store using the provided `resolutions` map
/// (keyed by the preset name as it appeared in the imported file).  Presets
/// without a resolution entry are inserted as-is.  Returns the number of
/// presets actually written.
pub fn apply_import(
    imported: Vec<preset::Preset>,
    resolutions: &BTreeMap<String, Resolution>,
) -> Result<usize, String> {
    let mut store = preset::Store::load().map_err(|e| e.to_string())?;
    let mut added = 0usize;
    for mut p in imported {
        let orig_name = p.name.clone();
        if let Some(res) = resolutions.get(&orig_name) {
            match res {
                Resolution::Skip => continue,
                Resolution::Overwrite => {
                    store.presets.retain(|q| q.name != orig_name);
                }
                Resolution::Rename(new) => {
                    p.name = new.clone();
                }
            }
        }
        // Safety net: if a collision still exists append " (2)" iteratively.
        let base_name = p.name.clone();
        let mut n = 2u32;
        while store.presets.iter().any(|q| q.name == p.name) {
            p.name = format!("{} ({n})", base_name);
            n += 1;
        }
        store.presets.push(p);
        added += 1;
    }
    store.save().map_err(|e| e.to_string())?;
    Ok(added)
}

pub fn export_preset(name: &str, path: &Path) -> Result<(), String> {
    let store = preset::Store::load().map_err(|e| e.to_string())?;
    let Some(json) = store.export_one(name) else {
        return Err(format!("preset '{name}' not found"));
    };
    let json = json.map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

pub fn export_all(path: &Path) -> Result<(), String> {
    let store = preset::Store::load().map_err(|e| e.to_string())?;
    let json = store.export_all().map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

pub fn delete_preset(name: &str) -> Result<(), String> {
    let mut store = preset::Store::load().map_err(|e| e.to_string())?;
    let before = store.presets.len();
    store.presets.retain(|p| p.name != name);
    if store.presets.len() == before {
        return Err(format!("preset '{name}' not found"));
    }
    if store.active.as_deref() == Some(name) {
        store.active = None;
    }
    if store.effective_active.as_deref() == Some(name) {
        store.effective_active = None;
    }
    store.save().map_err(|e| e.to_string())?;
    Ok(())
}

/// Apply a complete visible preset state through the daemon transaction. The
/// caller may mark the preset active only when this returns `Ok`: malformed,
/// partial, clamped, skipped, rolled-back, or wrong-profile responses fail
/// closed.
pub fn apply_preset_state(
    attrs: &BTreeMap<String, i64>,
    verified_curve: Option<[u8; 10]>,
) -> Result<String, String> {
    let Some(proxy) = client::connect() else {
        return Err(t!("status.daemon_not_running").into_owned());
    };
    // NVIDIA controls disappear from the firmware attribute catalog when the
    // dGPU is powered down (for example immediately after a GPU-mode request).
    // They are optional in that state; sending them to the daemon would make
    // its transactional pre-snapshot fail before the usable part of the
    // custom preset can be applied.
    let effective_attrs: BTreeMap<_, _> = match attributes::list() {
        Ok(live) => attrs
            .iter()
            .filter(|(name, _)| {
                live.iter().any(|candidate| candidate.name == **name)
                    || !name.starts_with("gpu_nv_")
            })
            .map(|(name, value)| (name.clone(), *value))
            .collect(),
        Err(_) => attrs.clone(),
    };
    let payload = serde_json::to_string(&effective_attrs).map_err(|error| error.to_string())?;
    let curve = verified_curve
        .map(|levels| levels.to_vec())
        .unwrap_or_default();
    let response = proxy
        .apply_profile_state("custom", &payload, curve.clone())
        .map_err(|error| error.to_string())?;
    validate_profile_state_response(&response, &effective_attrs, !curve.is_empty())?;
    Ok(t!("status.applied", total = attrs.len()).into_owned())
}

fn validate_profile_state_response(
    response: &str,
    attrs: &BTreeMap<String, i64>,
    curve_requested: bool,
) -> Result<(), String> {
    let value: serde_json::Value =
        serde_json::from_str(response).map_err(|error| format!("malformed response: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "response is not an object".to_owned())?;
    if object.get("applied").and_then(serde_json::Value::as_bool) != Some(true) {
        let detail = object
            .get("error")
            .and_then(serde_json::Value::as_str)
            .filter(|detail| !detail.is_empty())
            .unwrap_or("daemon did not apply the complete preset state");
        return Err(detail.to_owned());
    }
    match object.get("error") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::String(error)) if error.is_empty() => {}
        Some(serde_json::Value::String(error)) => {
            return Err(format!(
                "daemon reported applied=true with an error: {error}"
            ));
        }
        Some(_) => return Err("daemon returned a malformed error field".into()),
    }
    if object.get("profile").and_then(serde_json::Value::as_str) != Some("custom")
        || object
            .get("observed_profile")
            .and_then(serde_json::Value::as_str)
            != Some("custom")
    {
        return Err("daemon did not confirm the custom profile".into());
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
    for outcome in outcomes {
        let name = outcome
            .get("attr")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "tunable outcome has no attribute name".to_owned())?;
        if !seen.insert(name.to_owned()) {
            return Err(format!("duplicate tunable outcome for {name:?}"));
        }
        let requested = attrs
            .get(name)
            .ok_or_else(|| format!("unexpected tunable outcome for {name:?}"))?;
        if outcome.get("value").and_then(serde_json::Value::as_i64) != Some(*requested) {
            return Err(format!("wrong value reported for {name:?}"));
        }
        if outcome.get("status").and_then(serde_json::Value::as_str) != Some("applied") {
            return Err(format!("tunable {name:?} was not fully applied"));
        }
    }
    let expected_curve = if curve_requested {
        "applied"
    } else {
        "not_requested"
    };
    if object.get("fan_curve").and_then(serde_json::Value::as_str) != Some(expected_curve) {
        return Err(format!(
            "fan curve outcome did not match {expected_curve:?}"
        ));
    }
    if object
        .get("rollback")
        .and_then(serde_json::Value::as_array)
        .is_none_or(|rollback| !rollback.is_empty())
    {
        return Err("daemon reported rollback during a successful apply".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use legionix_core::sensors::{FanReading, FanRole, FanTableSnapshot, GpuSnapshot};

    use super::{
        GpuRuntimeState, battery_power_is_active, camera_privacy_state, fan_curve_presentation,
        fan_display_label, fmt_binary_bytes, fraction_of_limit, gpu_runtime_state, gpu_sort_key,
        profile_choice_index, reconcile_preset_selection, validate_profile_state_response,
    };

    #[test]
    fn power_fraction_requires_an_authoritative_positive_limit() {
        assert_eq!(fraction_of_limit(Some(42.0), Some(80.0)), 0.525);
        assert_eq!(fraction_of_limit(Some(120.0), Some(80.0)), 1.0);
        assert_eq!(fraction_of_limit(Some(1.0), None), -1.0);
        assert_eq!(fraction_of_limit(None, Some(80.0)), -1.0);
        assert_eq!(fraction_of_limit(Some(1.0), Some(0.0)), -1.0);
        assert_eq!(fraction_of_limit(Some(f32::NAN), Some(80.0)), -1.0);
    }

    #[test]
    fn profile_choice_indices_do_not_invent_a_missing_choice() {
        let choices = vec!["low-power".into(), "balanced".into(), "custom".into()];
        assert_eq!(profile_choice_index(&choices, "balanced", 0), 1);
        assert_eq!(profile_choice_index(&choices, "custom", 1), 3);
        assert_eq!(profile_choice_index(&choices, "missing", 0), -1);
        assert_eq!(profile_choice_index(&choices, "missing", 1), 0);
    }

    #[test]
    fn storage_quantities_keep_zero_rate_distinct_from_unknown() {
        assert_eq!(fmt_binary_bytes(Some(0), true), ("0".into(), "B/s".into()));
        assert_eq!(
            fmt_binary_bytes(Some(1_073_741_824), false),
            ("1.0".into(), "GiB".into())
        );
        assert_eq!(fmt_binary_bytes(None, true), ("—".into(), "".into()));
    }

    #[test]
    fn battery_power_is_hidden_while_idle_or_full() {
        assert!(battery_power_is_active(Some("Charging"), Some(12.0)));
        assert!(battery_power_is_active(Some("Discharging"), Some(-18.0)));
        assert!(!battery_power_is_active(Some("Not charging"), Some(0.0)));
        assert!(!battery_power_is_active(Some("Full"), Some(1.0)));
        assert!(!battery_power_is_active(Some("Discharging"), Some(0.01)));
    }

    fn table(
        instance: u8,
        mode: u8,
        fan_id: u8,
        sensor_id: u8,
        speeds_rpm: Vec<u32>,
        temps_c: Vec<u32>,
    ) -> FanTableSnapshot {
        FanTableSnapshot {
            instance,
            mode,
            fan_id,
            sensor_id,
            speeds_rpm,
            temps_c,
        }
    }

    #[test]
    fn fan_labels_use_roles_and_keep_driver_identity() {
        legionix_core::set_locale("en");
        let cpu = FanReading {
            rpm: 4200,
            role: Some(FanRole::Cpu),
            driver_label: Some("CPU".into()),
            source: "legionix".into(),
            channel: 1,
            firmware_id: Some(0x0403_0001),
        };
        let auxiliary = FanReading {
            rpm: 4300,
            role: Some(FanRole::Auxiliary),
            driver_label: Some("Firmware fan 0x04030003".into()),
            source: "legionix".into(),
            channel: 3,
            firmware_id: Some(0x0403_0003),
        };
        let labelled = FanReading {
            rpm: 1200,
            role: None,
            driver_label: Some("Rear chassis".into()),
            source: "nct6687".into(),
            channel: 4,
            firmware_id: None,
        };
        let mut auxiliary_index = 0;
        assert_eq!(
            fan_display_label(Some(&cpu), 1, &mut auxiliary_index),
            "CPU fan"
        );
        assert_eq!(
            fan_display_label(Some(&auxiliary), 3, &mut auxiliary_index),
            "Auxiliary fan 1 · 0x04030003"
        );
        assert_eq!(
            fan_display_label(Some(&labelled), 4, &mut auxiliary_index),
            "Rear chassis"
        );
    }

    #[test]
    fn unavailable_camera_privacy_is_always_presented_off() {
        assert!(camera_privacy_state(Some(false), true));
        assert!(!camera_privacy_state(Some(true), true));
        assert!(!camera_privacy_state(Some(false), false));
        assert!(!camera_privacy_state(None, false));
    }

    #[test]
    fn curve_presentation_builds_one_complete_ten_point_model() {
        let cpu_rpms = vec![2100, 2400, 2500, 2900, 3300, 3500, 4200, 4600, 5800, 6400];
        let gpu_rpms = vec![2200, 2500, 2700, 3000, 3300, 3700, 4500, 4800, 6000, 6400];
        let tables = [
            table(
                9,
                0xff,
                1,
                4,
                cpu_rpms.clone(),
                vec![67, 67, 67, 67, 72, 76, 80, 83, 88, 92],
            ),
            table(
                10,
                0xff,
                1,
                1,
                cpu_rpms.clone(),
                vec![40, 45, 50, 127, 127, 127, 127, 127, 127, 127],
            ),
            table(
                11,
                0xff,
                2,
                5,
                gpu_rpms.clone(),
                vec![53, 53, 53, 53, 56, 59, 63, 68, 74, 74],
            ),
        ];
        let levels = [1, 3, 4, 5, 5, 6, 8, 10, 10, 10];
        let presentation = fan_curve_presentation(&tables, &levels);
        assert!(presentation.validated_layout);
        assert_eq!(
            presentation
                .points
                .iter()
                .map(|point| point.index)
                .collect::<Vec<_>>(),
            (1..=10).collect::<Vec<_>>()
        );
        assert_eq!(
            presentation
                .points
                .iter()
                .map(|point| point.level)
                .collect::<Vec<_>>(),
            levels
        );
        assert_eq!(
            presentation
                .points
                .iter()
                .map(|point| point.cpu_temperature)
                .collect::<Vec<_>>(),
            vec![40, 45, 50, 67, 72, 76, 80, 83, 88, 92]
        );
        assert_eq!(
            presentation
                .points
                .iter()
                .map(|point| point.gpu_temperature)
                .collect::<Vec<_>>(),
            vec![53, 53, 53, 53, 56, 59, 63, 68, 74, 74]
        );
        assert_eq!(
            presentation
                .points
                .iter()
                .map(|point| point.cpu_rpm)
                .collect::<Vec<_>>(),
            cpu_rpms
        );
        assert_eq!(
            presentation
                .points
                .iter()
                .map(|point| point.gpu_rpm)
                .collect::<Vec<_>>(),
            gpu_rpms
        );
    }

    #[test]
    fn curve_presentation_keeps_ten_stage_raw_fallback_when_v3_is_inconsistent() {
        let speeds = vec![2100; 10];
        let tables = [
            table(9, 0xff, 1, 4, speeds.clone(), vec![67; 10]),
            table(
                10,
                0xff,
                1,
                1,
                vec![2200; 10],
                vec![40, 45, 50, 126, 127, 127, 127, 127, 127, 127],
            ),
            table(11, 0xff, 2, 5, speeds, vec![53; 10]),
        ];
        let levels = [1, 3, 4, 5, 5, 6, 8, 10, 10, 10];
        let presentation = fan_curve_presentation(&tables, &levels);
        assert!(!presentation.validated_layout);
        assert_eq!(presentation.points.len(), 10);
        assert!(
            presentation
                .points
                .iter()
                .all(|point| point.cpu_temperature == 0
                    && point.gpu_temperature == 0
                    && point.cpu_rpm == 0
                    && point.gpu_rpm == 0)
        );
        assert_eq!(
            presentation
                .points
                .iter()
                .map(|point| point.level)
                .collect::<Vec<_>>(),
            levels
        );
    }

    fn gpu(power_state: Option<&str>, runtime_status: Option<&str>) -> GpuSnapshot {
        serde_json::from_value(serde_json::json!({
            "id": "0000:01:00.0",
            "vendor": "NVIDIA",
            "kind": "Discrete",
            "power_state": power_state,
            "runtime_status": runtime_status
        }))
        .expect("minimal GPU snapshot")
    }

    fn gpu_role(kind: &str, boot_vga: bool) -> GpuSnapshot {
        serde_json::from_value(serde_json::json!({
            "id": if kind == "Discrete" { "0000:01:00.0" } else { "0000:06:00.0" },
            "vendor": if kind == "Discrete" { "NVIDIA" } else { "AMD" },
            "kind": kind,
            "boot_vga": boot_vga,
        }))
        .expect("minimal GPU role snapshot")
    }

    #[test]
    fn dashboard_gpu_order_starts_with_boot_vga() {
        let mut gpus = vec![gpu_role("Discrete", false), gpu_role("Integrated", true)];
        gpus.sort_by_key(gpu_sort_key);
        assert_eq!(gpus[0].kind, "Integrated");
        assert_eq!(gpus[0].boot_vga, Some(true));
        assert_eq!(gpus[1].kind, "Discrete");
    }

    #[test]
    fn runtime_pm_state_is_consistent_for_all_d3_variants() {
        assert_eq!(
            gpu_runtime_state(&gpu(Some("D3cold"), Some("suspended"))),
            GpuRuntimeState::Suspended
        );
        assert_eq!(
            gpu_runtime_state(&gpu(Some("D3hot"), Some("suspended"))),
            GpuRuntimeState::Suspended
        );
        assert_eq!(
            gpu_runtime_state(&gpu(Some("D0"), Some("active"))),
            GpuRuntimeState::Active
        );
        assert_eq!(
            gpu_runtime_state(&gpu(Some("D3hot"), Some("resuming"))),
            GpuRuntimeState::Active
        );
        assert_eq!(
            gpu_runtime_state(&gpu(Some("D0"), Some("suspended"))),
            GpuRuntimeState::Suspended
        );
        assert_eq!(
            gpu_runtime_state(&gpu(Some("D0"), None)),
            GpuRuntimeState::Active
        );
        assert_eq!(
            gpu_runtime_state(&gpu(Some("D0"), Some("suspending"))),
            GpuRuntimeState::Unknown
        );
        assert_eq!(
            gpu_runtime_state(&gpu(None, None)),
            GpuRuntimeState::Unknown
        );
    }

    #[test]
    fn preset_reload_preserves_valid_editor_selection() {
        let names = vec!["Performance".into(), "Test".into(), "Other".into()];
        assert_eq!(
            reconcile_preset_selection(&names, "Performance", "Test", "Test"),
            ("Test".into(), "Test".into())
        );
        assert_eq!(
            reconcile_preset_selection(&names, "Performance", "Missing", "Test"),
            ("Performance".into(), "Test".into())
        );
        assert_eq!(
            reconcile_preset_selection(&names, "Performance", "Test", "Missing"),
            ("Test".into(), String::new())
        );
    }

    #[test]
    fn preset_apply_response_requires_exact_complete_confirmation() {
        let attrs: BTreeMap<String, i64> =
            [("ppt_pl1_spl".into(), 65), ("ppt_pl2_sppt".into(), 75)].into();
        let response = serde_json::json!({
            "applied": true,
            "profile": "custom",
            "observed_profile": "custom",
            "tunables": [
                {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"},
                {"attr": "ppt_pl2_sppt", "value": 75, "status": "applied"}
            ],
            "fan_curve": "not_requested",
            "rollback": []
        })
        .to_string();
        assert!(validate_profile_state_response(&response, &attrs, false).is_ok());

        let empty_attrs = BTreeMap::new();
        let profile_only_response = serde_json::json!({
            "applied": true,
            "profile": "custom",
            "observed_profile": "custom",
            "tunables": [],
            "fan_curve": "not_requested",
            "rollback": []
        })
        .to_string();
        assert!(
            validate_profile_state_response(&profile_only_response, &empty_attrs, false).is_ok()
        );

        for broken in [
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "custom",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"}
                ],
                "fan_curve": "not_requested",
                "rollback": []
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "custom",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"},
                    {"attr": "ppt_pl2_sppt", "value": 75, "status": "skipped"}
                ],
                "fan_curve": "not_requested",
                "rollback": []
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "performance",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"},
                    {"attr": "ppt_pl2_sppt", "value": 75, "status": "applied"}
                ],
                "fan_curve": "not_requested",
                "rollback": []
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "custom",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"},
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"}
                ],
                "fan_curve": "not_requested",
                "rollback": []
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "custom",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 64, "status": "applied"},
                    {"attr": "ppt_pl2_sppt", "value": 75, "status": "applied"}
                ],
                "fan_curve": "not_requested",
                "rollback": []
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "custom",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"},
                    {"attr": "ppt_pl2_sppt", "value": 75, "status": "applied"}
                ],
                "fan_curve": "failed",
                "rollback": []
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "custom",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"},
                    {"attr": "ppt_pl2_sppt", "value": 75, "status": "applied"}
                ],
                "fan_curve": "not_requested",
                "rollback": ["tunables"]
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "custom",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"},
                    {"attr": "ppt_pl2_sppt", "value": 75, "status": "applied"}
                ],
                "fan_curve": "not_requested",
                "error": "contradictory",
                "rollback": []
            }),
            serde_json::json!({
                "applied": true,
                "profile": "custom",
                "observed_profile": "custom",
                "tunables": [
                    {"attr": "ppt_pl1_spl", "value": 65, "status": "applied"},
                    {"attr": "ppt_pl2_sppt", "value": 75, "status": "applied"}
                ],
                "fan_curve": "not_requested",
                "error": true,
                "rollback": []
            }),
        ] {
            assert!(validate_profile_state_response(&broken.to_string(), &attrs, false).is_err());
        }
    }
}
