use std::path::PathBuf;

use clap::{Parser, Subcommand};
use legionix_core::{attributes, baseline, llt, preset, profile::ProfileInterface, sensors};

#[derive(Parser)]
#[command(
    name = "legionix",
    version = legionix_core::BUILD_VERSION,
    about = "Control Lenovo Legion laptops via the in-tree lenovo-wmi drivers"
)]
struct Cli {
    /// Print machine-readable JSON where applicable
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show profile, sensors and firmware tunables
    Status,
    /// Get or set the platform profile
    Profile {
        /// Profile to set (omit to print the current one)
        name: Option<String>,
    },
    /// Get or set a firmware tunable (temperature/power limits etc.)
    Attr {
        /// Attribute name (omit to list all)
        name: Option<String>,
        /// Value to set (requires root; applies in the `custom` profile)
        value: Option<i64>,
    },
    /// Manage tunable presets
    Preset {
        #[command(subcommand)]
        action: PresetAction,
    },
    /// Inspect or refresh firmware-declared stock profile baselines
    Baseline {
        #[command(subcommand)]
        action: BaselineAction,
    },
    /// Import presets from a Lenovo Legion Toolkit (Windows) backup
    Import {
        /// Backup directory (or direct path to godmode.json)
        path: PathBuf,
    },
    /// Get or set battery conservation mode (charge cap)
    Battery {
        /// `on` or `off` (omit to print the current state)
        state: Option<String>,
    },
    /// Inspect or generate early-session GPU recovery policy
    GpuGuard {
        #[command(subcommand)]
        action: GpuGuardAction,
    },
}

#[derive(Subcommand)]
enum PresetAction {
    /// List stored presets
    List,
    /// Show a preset
    Show { name: String },
    /// Apply a preset's tunables (requires root; effective in `custom` profile)
    Apply { name: String },
    /// Snapshot current tunables into a preset
    Save { name: String },
}

#[derive(Subcommand)]
enum BaselineAction {
    /// Capture stock profile defaults and fan-table evidence without switching profiles
    Capture,
    /// Show stored immutable baseline captures
    Show,
}

#[derive(Subcommand)]
enum GpuGuardAction {
    /// Emit systemd user-environment generator assignments
    Environment,
    /// Read current topology and report boot repairs without applying them
    Check,
}

fn main() {
    let cli = Cli::parse();
    if let Err(err) = run(cli) {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Command::Status => status(cli.json),
        Command::Profile { name } => profile_cmd(name, cli.json),
        Command::Attr { name, value } => attr_cmd(name, value, cli.json),
        Command::Preset { action } => preset_cmd(action, cli.json),
        Command::Baseline { action } => baseline_cmd(action, cli.json),
        Command::Import { path } => import_cmd(&path),
        Command::Battery { state } => battery_cmd(state),
        Command::GpuGuard { action } => gpu_guard_cmd(action),
    }
}

fn gpu_guard_cmd(action: GpuGuardAction) -> Result<(), Box<dyn std::error::Error>> {
    match action {
        GpuGuardAction::Environment => {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .ok_or("HOME is unavailable")?;
            let plan = legionix_core::gpu_guard::run_user_environment_generator(&home)?;
            eprintln!("legionix gpu guard: {}", plan.detail);
            print!("{}", plan.render());
        }
        GpuGuardAction::Check => {
            let report = legionix_core::gpu_guard::run_boot_guard(true)?;
            if report.actions.is_empty() && report.warnings.is_empty() {
                println!("GPU configuration is coherent with current DRM topology");
            }
            for action in report.actions {
                println!("{action}");
            }
            for warning in report.warnings {
                eprintln!("warning: {warning}");
            }
        }
    }
    Ok(())
}

fn baseline_cmd(action: BaselineAction, json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let store = match action {
        BaselineAction::Capture => baseline::refresh_store()?,
        BaselineAction::Show => baseline::BaselineStore::load()?,
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&store)?);
        return Ok(());
    }
    if store.captures.is_empty() {
        println!("no firmware baseline captures available");
        return Ok(());
    }
    for capture in &store.captures {
        println!(
            "{}  BIOS {}  kernel {}",
            capture.provenance.product_name,
            capture.provenance.bios_version,
            capture.provenance.kernel_release
        );
        for (label, profile) in &capture.profiles {
            println!(
                "  {label:12} mode=0x{:02x} attrs={} fan_tables={} performance={} fan_curve={}",
                profile.raw_mode,
                profile.attrs.len(),
                profile.fan_tables.len(),
                if profile.performance_complete {
                    "complete"
                } else {
                    "partial"
                },
                if profile.fan_curve_complete {
                    "complete"
                } else {
                    "partial"
                },
            );
        }
    }
    Ok(())
}

fn battery_cmd(state: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    use legionix_core::battery;
    match state.as_deref() {
        None => println!(
            "conservation: {}",
            if battery::conservation()? {
                "on"
            } else {
                "off"
            }
        ),
        Some(s @ ("on" | "off")) => {
            let enabled = s == "on";
            match legionix_core::client::connect() {
                Some(proxy) => proxy.set_battery_conservation(enabled)?,
                None => battery::set_conservation(enabled)?,
            }
            println!("conservation set: {s}");
        }
        Some(other) => return Err(format!("expected on|off, got '{other}'").into()),
    }
    Ok(())
}

fn preset_cmd(action: PresetAction, json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut store = preset::Store::load()?;
    match action {
        PresetAction::List => {
            if json {
                println!("{}", serde_json::to_string_pretty(&store)?);
            } else if store.presets.is_empty() {
                println!(
                    "no presets (use `legionix preset save <name>` or `legionix import <dir>`)"
                );
            } else {
                for p in &store.presets {
                    let marker = if store.active.as_deref() == Some(&p.name) {
                        "*"
                    } else {
                        " "
                    };
                    println!("{marker} {}  ({} tunables)", p.name, p.attrs.len());
                }
            }
        }
        PresetAction::Show { name } => {
            let p = store.find(&name).ok_or(format!("no preset '{name}'"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(p)?);
            } else {
                for (attr, value) in &p.attrs {
                    println!("{attr:16} {value}");
                }
                if let Some(ft) = &p.fan_table {
                    println!("fan_table        {ft:?}  (reference only — not applied)");
                }
            }
        }
        PresetAction::Apply { name } => {
            let p = store
                .find(&name)
                .ok_or(format!("no preset '{name}'"))?
                .clone();
            let failed = match legionix_core::client::connect() {
                Some(proxy) => apply_via_daemon(&proxy, &p)?,
                None => apply_direct(&p)?,
            };
            store.active = Some(name.clone());
            store.save()?;
            if failed {
                return Err("some tunables failed to apply (see above)".into());
            }
            println!("preset '{name}' applied — effective in the `custom` platform profile");
        }
        PresetAction::Save { name } => {
            let p = preset::from_current(&name)?;
            store.upsert(p);
            store.save()?;
            println!("saved current tunables as '{name}'");
        }
    }
    Ok(())
}

/// Apply through legionixd (polkit authorizes — no sudo). Returns `true` if
/// any tunable failed.
fn apply_via_daemon(
    proxy: &legionix_core::client::ManagerProxyBlocking<'_>,
    p: &preset::Preset,
) -> Result<bool, Box<dyn std::error::Error>> {
    let outcomes_json = proxy.apply_tunables(&serde_json::to_string(&p.attrs)?)?;
    let outcomes: Vec<serde_json::Value> = serde_json::from_str(&outcomes_json)?;
    let mut failed = false;
    for o in &outcomes {
        let attr = o["attr"].as_str().unwrap_or("?");
        let value = o["value"].as_i64().unwrap_or_default();
        let detail = o["detail"].as_str().unwrap_or("");
        match o["status"].as_str().unwrap_or("?") {
            "applied" => println!("  {attr:16} -> {value}"),
            "clamped" => {
                println!("  {attr:16} -> {detail}  (clamped from {value}, firmware limit)")
            }
            "unchanged" => println!("  {attr:16} =  {detail}  (already set)"),
            "skipped" => println!("  {attr:16} -> {value}  skipped: {detail}"),
            _ => {
                failed = true;
                println!("  {attr:16} -> {value}  FAILED: {detail}");
            }
        }
    }
    Ok(failed)
}

/// Direct sysfs fallback (requires root). Returns `true` if any tunable failed.
fn apply_direct(p: &preset::Preset) -> Result<bool, Box<dyn std::error::Error>> {
    // tunables are only writable while the `custom` profile is active
    let iface = ProfileInterface::discover()?;
    if iface.current()? != "custom" {
        let snap = sensors::snapshot()?;
        if snap.ac_online == Some(false) {
            return Err("custom profile requires AC power — plug in the charger".into());
        }
        iface.set("custom")?;
        println!("platform profile -> custom");
    }
    let mut failed = false;
    for o in preset::apply(p) {
        match &o.status {
            preset::ApplyStatus::Applied => println!("  {:16} -> {}", o.attr, o.value),
            preset::ApplyStatus::Clamped(v) => {
                println!(
                    "  {:16} -> {}  (clamped from {}, firmware limit)",
                    o.attr, v, o.value
                )
            }
            preset::ApplyStatus::Skipped(why) => {
                println!("  {:16} -> {}  skipped: {why}", o.attr, o.value)
            }
            preset::ApplyStatus::Failed(e) => {
                failed = true;
                println!("  {:16} -> {}  FAILED: {e}", o.attr, o.value);
            }
        }
    }
    Ok(failed)
}

fn import_cmd(path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let imported = llt::import(path)?;
    let mut store = preset::Store::load()?;
    for p in &imported.presets {
        println!(
            "imported '{}': {} tunables{}",
            p.name,
            p.attrs.len(),
            if p.fan_table.is_some() {
                " + fan table (reference only)"
            } else {
                ""
            }
        );
        store.upsert(p.clone());
    }
    if let Some(active) = &imported.active {
        println!(
            "LLT active preset: '{active}' (apply with `sudo legionix preset apply '{active}'`)"
        );
    }
    store.save()?;
    Ok(())
}

/// Sensors preferring the daemon (root — reads true EC fan RPM), falling back
/// to a local read.
fn snapshot() -> sensors::Snapshot {
    if let Some(proxy) = legionix_core::client::connect()
        && let Ok(json) = proxy.status()
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&json)
        && let Some(s) = v.get("sensors")
        && let Ok(snap) = serde_json::from_value(s.clone())
    {
        return snap;
    }
    sensors::snapshot().unwrap_or_default()
}

fn format_fans(snap: &sensors::Snapshot) -> String {
    if !snap.fan_readings.is_empty() {
        let mut auxiliary_index = 0;
        let values = snap
            .fan_readings
            .iter()
            .map(|fan| {
                let label = match fan.role {
                    Some(sensors::FanRole::Cpu) => "CPU".to_string(),
                    Some(sensors::FanRole::Gpu) => "GPU".to_string(),
                    Some(sensors::FanRole::Auxiliary) => {
                        auxiliary_index += 1;
                        fan.firmware_id.map_or_else(
                            || format!("auxiliary {auxiliary_index}"),
                            |id| format!("auxiliary {auxiliary_index} [0x{id:08x}]"),
                        )
                    }
                    None => fan
                        .driver_label
                        .clone()
                        .unwrap_or_else(|| format!("{} fan{}", fan.source, fan.channel)),
                };
                format!("{label} {}", fan.rpm)
            })
            .collect::<Vec<_>>()
            .join(" / ");
        return format!("{values} RPM");
    }
    if snap.fans.is_empty() {
        "—".to_string()
    } else {
        snap.fans
            .iter()
            .map(|rpm| rpm.to_string())
            .collect::<Vec<_>>()
            .join("/")
            + " RPM"
    }
}

fn status(json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let iface = ProfileInterface::discover()?;
    let snap = snapshot();
    let attrs = attributes::list().unwrap_or_default();

    if json {
        let value = serde_json::json!({
            "profile": iface.current()?,
            "choices": iface.choices,
            "sensors": snap,
            "attributes": attrs,
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }

    println!(
        "profile:   {}  (choices: {})",
        iface.current()?,
        iface.choices.join(" ")
    );
    let fmt = |v: Option<i64>, unit: &str| {
        v.map(|x| format!("{x}{unit}"))
            .unwrap_or_else(|| "n/a".into())
    };
    let gpu_summary = if snap.gpus.is_empty() {
        "n/a".to_string()
    } else {
        snap.gpus
            .iter()
            .filter_map(|g| g.temp_c.map(|t| format!("{t}°C")))
            .collect::<Vec<_>>()
            .join("/")
    };
    println!(
        "sensors:   CPU {}  GPU {}  NVMe {}  fans {}  AC {}  bat {}",
        fmt(snap.cpu_temp_c, "°C"),
        gpu_summary,
        fmt(snap.nvme_temp_c, "°C"),
        format_fans(&snap),
        snap.ac_online
            .map(|b| if b { "on" } else { "off" })
            .unwrap_or("n/a"),
        fmt(snap.battery_percent, "%"),
    );
    if !attrs.is_empty() {
        println!("tunables (apply in `custom` profile):");
        for a in attrs {
            println!(
                "  {:16} {:>5}   [{}..{}] default {}",
                a.name, a.current, a.min, a.max, a.default
            );
        }
    }
    Ok(())
}

fn profile_cmd(name: Option<String>, json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let iface = ProfileInterface::discover()?;
    match name {
        None => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({ "profile": iface.current()?, "choices": iface.choices })
                );
            } else {
                println!("{}", iface.current()?);
            }
        }
        Some(profile) => {
            match legionix_core::client::connect() {
                Some(proxy) => proxy.set_profile(&profile)?,
                None => iface.set(&profile)?,
            }
            println!("profile set: {profile}");
        }
    }
    Ok(())
}

fn attr_cmd(
    name: Option<String>,
    value: Option<i64>,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    match (name, value) {
        (None, _) => {
            let attrs = attributes::list()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&attrs)?);
            } else {
                for a in &attrs {
                    println!(
                        "{:16} {:>5}   [{}..{}] default {}   {}",
                        a.name, a.current, a.min, a.max, a.default, a.display_name
                    );
                }
            }
        }
        (Some(name), None) => {
            let attr = attributes::get(&name)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&attr)?);
            } else {
                println!("{}", attr.current);
            }
        }
        (Some(name), Some(value)) => {
            match legionix_core::client::connect() {
                Some(proxy) => proxy.set_attribute(&name, value)?,
                None => attributes::set(&name, value)?,
            }
            println!("{name} set: {value}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use legionix_core::sensors::{FanReading, FanRole, Snapshot};

    use super::format_fans;

    #[test]
    fn status_formats_semantic_fan_roles_and_technical_ids() {
        let snapshot = Snapshot {
            fans: vec![4100, 4200, 1800],
            fan_readings: vec![
                FanReading {
                    rpm: 4100,
                    role: Some(FanRole::Cpu),
                    driver_label: Some("CPU".into()),
                    source: "legionix".into(),
                    channel: 1,
                    firmware_id: Some(0x0403_0001),
                },
                FanReading {
                    rpm: 4200,
                    role: Some(FanRole::Gpu),
                    driver_label: Some("GPU".into()),
                    source: "legionix".into(),
                    channel: 2,
                    firmware_id: Some(0x0403_0002),
                },
                FanReading {
                    rpm: 1800,
                    role: Some(FanRole::Auxiliary),
                    driver_label: Some("Firmware fan 0x04030003".into()),
                    source: "legionix".into(),
                    channel: 3,
                    firmware_id: Some(0x0403_0003),
                },
            ],
            ..Snapshot::default()
        };
        assert_eq!(
            format_fans(&snapshot),
            "CPU 4100 / GPU 4200 / auxiliary 1 [0x04030003] 1800 RPM"
        );
    }
}
