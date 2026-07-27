//! Early-boot and pre-session GPU configuration recovery.
//!
//! Persistent configuration stores intent and stable PCI identity.  Volatile
//! `/dev/dri/cardN` paths are derived from the current boot immediately before
//! a display manager or user compositor consumes them.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::gpu::GpuKind;

/// Explicit DRM-device ABIs used by the compositor families Legionix can
/// safely normalize before session startup.
pub const DRM_DEVICE_ENV_VARS: [&str; 3] =
    ["KWIN_DRM_DEVICES", "WLR_DRM_DEVICES", "AQ_DRM_DEVICES"];

pub const USER_INTENT_RELATIVE: &str = "legionix/gpu-primary.intent";
pub const LEGACY_USER_ENV_RELATIVE: &str = "environment.d/50-legionix-igpu-primary.conf";
pub const SYSTEM_INTENT_PATH: &str = "/var/lib/legionix/gpu-primary.intent";
pub const XORG_CONF_PATH: &str = "/etc/X11/xorg.conf.d/20-legionix-igpu-primary.conf";
pub const MUTTER_RUNTIME_RULES_PATH: &str = "/run/udev/rules.d/99-legionix-gpu-guard.rules";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardRole {
    Integrated,
    Discrete,
    Unknown,
}

impl From<GpuKind> for CardRole {
    fn from(value: GpuKind) -> Self {
        match value {
            GpuKind::Integrated => Self::Integrated,
            GpuKind::Discrete => Self::Discrete,
            GpuKind::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrmCard {
    pub card: String,
    pub dev_node: PathBuf,
    pub pci: String,
    pub driver: String,
    pub role: CardRole,
    pub boot_vga: bool,
    pub connected_outputs: Vec<String>,
    pub internal_panel_connected: bool,
    pub node_present: bool,
    pub mutter_ignored: bool,
    pub mutter_preferred_primary: bool,
}

impl DrmCard {
    fn display_capable(&self) -> bool {
        self.node_present && !self.driver.is_empty() && !self.connected_outputs.is_empty()
    }

    fn usable(&self) -> bool {
        self.node_present && !self.driver.is_empty()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrmTopology {
    pub cards: Vec<DrmCard>,
}

impl DrmTopology {
    pub fn scan() -> io::Result<Self> {
        Self::scan_at(Path::new("/sys/class/drm"), Path::new("/dev/dri"))
    }

    fn scan_at(drm_root: &Path, dev_root: &Path) -> io::Result<Self> {
        let entries: Vec<_> = fs::read_dir(drm_root)?.collect::<Result<_, _>>()?;
        let discovered_roles: HashMap<String, CardRole> = crate::gpu::discover()
            .into_iter()
            .map(|gpu| (gpu.id(), gpu.kind().into()))
            .collect();
        let mut cards = Vec::new();

        for entry in &entries {
            let card = entry.file_name().to_string_lossy().into_owned();
            if !is_card_name(&card) {
                continue;
            }
            let device = entry.path().join("device");
            let pci = fs::canonicalize(&device)
                .ok()
                .and_then(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            let driver = fs::read_link(device.join("driver"))
                .ok()
                .and_then(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            let vendor = read_trimmed(&device.join("vendor")).unwrap_or_default();
            let boot_vga = read_trimmed(&device.join("boot_vga")).as_deref() == Some("1");
            let mut connected_outputs = Vec::new();
            let mut internal_panel_connected = false;

            for connector in &entries {
                let name = connector.file_name().to_string_lossy().into_owned();
                if !name.starts_with(&format!("{card}-"))
                    || read_trimmed(&connector.path().join("status")).as_deref()
                        != Some("connected")
                {
                    continue;
                }
                if ["eDP", "LVDS", "DSI"]
                    .iter()
                    .any(|kind| name.starts_with(&format!("{card}-{kind}-")))
                {
                    internal_panel_connected = true;
                }
                connected_outputs.push(name);
            }
            connected_outputs.sort();

            let role = discovered_roles
                .get(&pci)
                .copied()
                .unwrap_or_else(|| fallback_role(&vendor, &driver, internal_panel_connected));
            let dev_node = dev_root.join(&card);
            let tags = udev_tags(&entry.path());
            cards.push(DrmCard {
                card,
                node_present: dev_node.exists(),
                dev_node,
                pci,
                driver,
                role,
                boot_vga,
                connected_outputs,
                internal_panel_connected,
                mutter_ignored: tags.contains("mutter-device-ignore"),
                mutter_preferred_primary: tags.contains("mutter-device-preferred-primary"),
            });
        }
        cards.sort_by(|left, right| left.card.cmp(&right.card));
        Ok(Self { cards })
    }

    fn viable_cards(&self) -> Vec<&DrmCard> {
        let connected: Vec<_> = self
            .cards
            .iter()
            .filter(|card| card.display_capable())
            .collect();
        if !connected.is_empty() {
            return connected;
        }
        let boot: Vec<_> = self
            .cards
            .iter()
            .filter(|card| card.usable() && card.boot_vga)
            .collect();
        if !boot.is_empty() {
            return boot;
        }
        self.cards.iter().filter(|card| card.usable()).collect()
    }

    /// Every DRM card that exists in this boot.  Connector state is deliberately
    /// not part of this set: outputs may be hot-plugged after the compositor
    /// starts, while KWin/wlroots only consume this device list at startup.
    fn usable_cards(&self) -> Vec<&DrmCard> {
        self.cards.iter().filter(|card| card.usable()).collect()
    }

    pub fn safe_device_order(&self, preferred_pci: Option<&str>) -> Vec<PathBuf> {
        let mut viable = self.usable_cards();
        let preferred_identity_exists = preferred_pci.is_some_and(|pci| {
            viable
                .iter()
                .any(|card| card.role == CardRole::Integrated && card.pci == pci)
        });
        viable.sort_by_key(|card| {
            // Firmware's boot_vga is the primary route selected for this boot.
            // Do not let a stale user intent or a hot-plugged connector override
            // an explicit dGPU-only/iGPU-only decision made before Linux starts.
            let boot_primary = !card.boot_vga;
            let preferred = card.role == CardRole::Integrated
                && preferred_pci
                    .map(|pci| !preferred_identity_exists || card.pci == pci)
                    .unwrap_or(true);
            (
                boot_primary,
                !preferred,
                !card.internal_panel_connected,
                card.card.clone(),
            )
        });
        viable
            .into_iter()
            .map(|card| card.dev_node.clone())
            .collect()
    }

    fn card_for_node(&self, node: &Path) -> Option<&DrmCard> {
        self.cards.iter().find(|card| card.dev_node == node)
    }

    fn preferred_integrated_pci(&self) -> Option<String> {
        self.cards
            .iter()
            .find(|card| card.role == CardRole::Integrated)
            .or_else(|| {
                self.cards.iter().find(|card| {
                    matches!(card.driver.as_str(), "amdgpu" | "radeon" | "i915" | "xe")
                        && card.role != CardRole::Discrete
                })
            })
            .map(|card| card.pci.clone())
            .filter(|pci| !pci.is_empty())
    }

    fn display_drivers(&self) -> BTreeSet<String> {
        self.viable_cards()
            .into_iter()
            .map(|card| normalize_driver(&card.driver))
            .filter(|driver| !driver.is_empty())
            .collect()
    }

    fn integrated_display_available(&self, preferred_pci: Option<&str>) -> bool {
        self.cards.iter().any(|card| {
            let matches_identity = preferred_pci
                .map(|pci| card.pci == pci)
                .unwrap_or(card.role == CardRole::Integrated);
            matches_identity && card.display_capable()
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuPrimaryIntent {
    pub pci: Option<String>,
}

impl GpuPrimaryIntent {
    pub fn load(path: &Path) -> io::Result<Option<Self>> {
        let raw = match fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut version = None;
        let mut role = None;
        let mut pci = None;
        for line in raw.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "version" => version = Some(value.trim()),
                "role" => role = Some(value.trim()),
                "pci" if !value.trim().is_empty() => pci = Some(value.trim().to_string()),
                _ => {}
            }
        }
        if version != Some("1") || role != Some("integrated") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported GPU primary intent at {}", path.display()),
            ));
        }
        Ok(Some(Self { pci }))
    }

    pub fn store(&self, path: &Path) -> io::Result<()> {
        let body = format!(
            "version=1\nrole=integrated\npci={}\n",
            self.pci.as_deref().unwrap_or_default()
        );
        atomic_write(path, body.as_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentPlan {
    pub assignments: Vec<(String, String)>,
    pub repaired: bool,
    pub detail: String,
}

impl EnvironmentPlan {
    pub fn render(&self) -> String {
        let mut output = String::new();
        for (key, value) in &self.assignments {
            output.push_str(key);
            output.push('=');
            output.push_str(value);
            output.push('\n');
        }
        output
    }
}

pub fn environment_plan(
    topology: &DrmTopology,
    intent: Option<&GpuPrimaryIntent>,
    overrides: &[(&str, Option<&str>)],
) -> EnvironmentPlan {
    let unsafe_override = overrides
        .iter()
        .any(|(_, value)| override_is_unsafe(topology, *value));
    let order = topology.safe_device_order(intent.and_then(|intent| intent.pci.as_deref()));
    let value = order
        .iter()
        .map(|path| path.to_string_lossy())
        .collect::<Vec<_>>()
        .join(":");
    if order.is_empty() {
        return EnvironmentPlan {
            assignments: Vec::new(),
            repaired: false,
            detail:
                "no usable DRM node yet; left compositor environment unchanged for native probing"
                    .into(),
        };
    }
    let detail = match (intent.is_some(), unsafe_override) {
        (true, false) => format!("resolved integrated-GPU intent to {value}"),
        (true, true) => {
            format!("resolved integrated-GPU intent and replaced unsafe device order with {value}")
        }
        (false, true) => format!("replaced unsafe compositor device order with {value}"),
        (false, false) => format!("selected current display-owner order {value}"),
    };
    EnvironmentPlan {
        assignments: DRM_DEVICE_ENV_VARS
            .iter()
            .map(|variable| ((*variable).into(), value.clone()))
            .collect(),
        repaired: unsafe_override,
        detail,
    }
}

pub fn run_user_environment_generator(home: &Path) -> io::Result<EnvironmentPlan> {
    let topology = DrmTopology::scan()?;
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"));
    let intent_path = config_dir.join(USER_INTENT_RELATIVE);
    let legacy_path = config_dir.join(LEGACY_USER_ENV_RELATIVE);
    let mut intent = match GpuPrimaryIntent::load(&intent_path) {
        Ok(intent) => intent,
        Err(error) => {
            eprintln!("legionix gpu guard: ignored invalid user intent: {error}");
            None
        }
    };
    if legacy_path.is_file() {
        if intent.is_none() {
            let pci = legacy_preferred_pci(&legacy_path, &topology)
                .or_else(|| topology.preferred_integrated_pci());
            let migrated = GpuPrimaryIntent { pci };
            match migrated.store(&intent_path) {
                Ok(()) => intent = Some(migrated),
                Err(error) => eprintln!(
                    "legionix gpu guard: could not persist migrated intent at {}: {error}",
                    intent_path.display()
                ),
            }
        }
        if intent.is_some() {
            match quarantine_in_place(&legacy_path, "legacy", false) {
                Ok(disabled) => eprintln!(
                    "legionix gpu guard: migrated legacy compositor pin to {}; disabled={}",
                    intent_path.display(),
                    disabled.display()
                ),
                Err(error) => eprintln!(
                    "legionix gpu guard: could not disable legacy pin {}: {error}",
                    legacy_path.display()
                ),
            }
        }
    }

    let repaired_sources = match repair_user_gpu_overrides(home, &config_dir, &topology) {
        Ok(repaired) => repaired,
        Err(error) => {
            eprintln!("legionix gpu guard: persistent user override scan degraded: {error}");
            0
        }
    };
    let kwin = std::env::var("KWIN_DRM_DEVICES").ok();
    let wlroots = std::env::var("WLR_DRM_DEVICES").ok();
    let aquamarine = std::env::var("AQ_DRM_DEVICES").ok();
    let mut plan = environment_plan(
        &topology,
        intent.as_ref(),
        &[
            ("KWIN_DRM_DEVICES", kwin.as_deref()),
            ("WLR_DRM_DEVICES", wlroots.as_deref()),
            ("AQ_DRM_DEVICES", aquamarine.as_deref()),
        ],
    );
    if repaired_sources > 0 {
        plan.repaired = true;
        plan.detail = format!(
            "{}; neutralized {repaired_sources} unsafe persistent user override(s)",
            plan.detail
        );
    }
    Ok(plan)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BootGuardReport {
    pub actions: Vec<String>,
    pub warnings: Vec<String>,
}

impl BootGuardReport {
    pub fn changed(&self) -> bool {
        !self.actions.is_empty()
    }
}

pub fn run_boot_guard(dry_run: bool) -> io::Result<BootGuardReport> {
    let mut report = BootGuardReport::default();
    let mut topology = DrmTopology::scan()?;
    let configured_mode = crate::wmi_bridge::get_gpu_mode().ok();
    let bios_graphics_mode = crate::wmi_bridge::get_bios_graphics_mode().ok();
    let discrete_display_mode = configured_mode == Some(crate::wmi_bridge::GpuMode::DGpuOnly)
        || bios_graphics_mode == Some(crate::wmi_bridge::BiosGraphicsMode::Discrete);
    let required_drivers = required_display_drivers(&topology, discrete_display_mode);

    if !required_drivers.is_empty() {
        repair_dangerous_xorg_configs(&required_drivers, dry_run, &mut report);
        repair_dangerous_modprobe_configs(&required_drivers, dry_run, &mut report);
        record_cmdline_conflict(&required_drivers, &mut report);
    }

    if discrete_display_mode
        && required_drivers.contains("nvidia")
        && !topology
            .cards
            .iter()
            .any(|card| normalize_driver(&card.driver) == "nvidia")
        && !dry_run
    {
        match crate::gpu::load_nvidia_modules() {
            Ok(()) => {
                report
                    .actions
                    .push("loaded and verified NVIDIA modules for dGPU-only boot".into());
                topology = DrmTopology::scan()?;
            }
            Err(error) => report.warnings.push(format!(
                "could not load NVIDIA modules for configured dGPU-only boot: {error}"
            )),
        }
    }

    reconcile_system_xorg_intent(&topology, dry_run, &mut report);
    reconcile_mutter_policy(&topology, dry_run, &mut report);
    Ok(report)
}

fn required_display_drivers(
    topology: &DrmTopology,
    discrete_display_mode: bool,
) -> BTreeSet<String> {
    let connected = topology
        .cards
        .iter()
        .filter(|card| card.display_capable())
        .map(|card| normalize_driver(&card.driver))
        .filter(|driver| !driver.is_empty())
        .collect::<BTreeSet<_>>();
    if !discrete_display_mode {
        return if connected.is_empty() {
            topology.display_drivers()
        } else {
            connected
        };
    }
    let mut drivers = topology
        .cards
        .iter()
        .filter(|card| {
            card.usable()
                && (card.role == CardRole::Discrete || card.boot_vga)
                && (card.display_capable() || card.boot_vga)
        })
        .map(|card| normalize_driver(&card.driver))
        .filter(|driver| !driver.is_empty())
        .collect::<BTreeSet<_>>();
    if drivers.is_empty() && !connected.is_empty() {
        // A firmware selector may describe the next boot while the current
        // DRM graph still reflects the settled route of this boot. Live
        // connected outputs are authoritative for keeping this session
        // launchable; the next boot will expose its new owner before the
        // guard runs again.
        return connected;
    }
    if drivers.is_empty() {
        // Current Legion firmware routes the discrete display path to NVIDIA.
        // This fallback is used only when a broken module policy prevented the
        // expected DRM card from appearing, so there is no live driver to infer.
        drivers.insert("nvidia".into());
    }
    drivers
}

pub fn reconcile_system_xorg_intent(
    topology: &DrmTopology,
    dry_run: bool,
    report: &mut BootGuardReport,
) {
    let intent_path = Path::new(SYSTEM_INTENT_PATH);
    let xorg_path = Path::new(XORG_CONF_PATH);
    let intent = match GpuPrimaryIntent::load(intent_path) {
        Ok(intent) => intent,
        Err(error) => {
            report.warnings.push(error.to_string());
            None
        }
    };
    let preferred_pci = intent
        .as_ref()
        .and_then(|intent| {
            intent.pci.as_ref().and_then(|pci| {
                topology
                    .cards
                    .iter()
                    .any(|card| card.role == CardRole::Integrated && card.pci == *pci)
                    .then(|| pci.clone())
            })
        })
        .or_else(|| topology.preferred_integrated_pci());
    if topology.integrated_display_available(preferred_pci.as_deref()) {
        if !dry_run {
            match atomic_write(xorg_path, crate::compositor::xorg_conf_body().as_bytes()) {
                Ok(()) => report.actions.push(format!(
                    "materialized safe iGPU-primary Xorg policy at {}",
                    xorg_path.display()
                )),
                Err(error) => report.warnings.push(format!(
                    "failed to materialize {}: {error}",
                    xorg_path.display()
                )),
            }
        } else {
            report.actions.push(format!(
                "would materialize safe iGPU-primary Xorg policy at {}",
                xorg_path.display()
            ));
        }
    } else if xorg_path.is_file() && file_has_legionix_marker(xorg_path) {
        if dry_run {
            report.actions.push(format!(
                "would suppress incompatible iGPU-primary Xorg policy {}",
                xorg_path.display()
            ));
        } else {
            match quarantine_in_place(xorg_path, "topology", false) {
                Ok(disabled) => report.actions.push(format!(
                    "suppressed incompatible iGPU-primary Xorg policy; backup={}",
                    disabled.display()
                )),
                Err(error) => report.warnings.push(format!(
                    "failed to suppress incompatible {}: {error}",
                    xorg_path.display()
                )),
            }
        }
    }
}

/// Reconcile Mutter/GDM's udev-based primary-GPU policy. Mutter has no
/// compositor environment variable: it consumes `mutter-device-ignore` and
/// `mutter-device-preferred-primary` tags before considering builtin-panel,
/// platform-device and boot-VGA evidence.
pub fn reconcile_mutter_policy(
    topology: &DrmTopology,
    dry_run: bool,
    report: &mut BootGuardReport,
) {
    let intent = match GpuPrimaryIntent::load(Path::new(SYSTEM_INTENT_PATH)) {
        Ok(intent) => intent,
        Err(error) => {
            report.warnings.push(error.to_string());
            None
        }
    };
    let rules = mutter_recovery_rules(topology, intent.as_ref());

    let path = Path::new(MUTTER_RUNTIME_RULES_PATH);
    if dry_run {
        if rules.is_empty() {
            if path.is_file() {
                report.actions.push(format!(
                    "would remove stale Mutter recovery policy {}",
                    path.display()
                ));
            }
        } else {
            report.actions.push(format!(
                "would apply Mutter/GDM runtime recovery rules: {}",
                rules.join("; ")
            ));
        }
        return;
    }

    let changed = if rules.is_empty() {
        match fs::remove_file(path) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => {
                report
                    .warnings
                    .push(format!("failed to remove {}: {error}", path.display()));
                false
            }
        }
    } else {
        let body = format!(
            "# Generated by Legionix for this boot; /run is ephemeral.\n{}\n",
            rules.join("\n")
        );
        match atomic_write(path, body.as_bytes()) {
            Ok(()) => true,
            Err(error) => {
                report
                    .warnings
                    .push(format!("failed to write {}: {error}", path.display()));
                false
            }
        }
    };
    if !changed {
        return;
    }

    let reload = std::process::Command::new("udevadm")
        .args(["control", "--reload-rules"])
        .status();
    if !matches!(reload, Ok(status) if status.success()) {
        report
            .warnings
            .push("udevadm control --reload-rules failed".into());
        return;
    }
    for card in &topology.cards {
        let result = std::process::Command::new("udevadm")
            .args(["trigger", "--action=change"])
            .arg(format!("/sys/class/drm/{}", card.card))
            .status();
        if !matches!(result, Ok(status) if status.success()) {
            report
                .warnings
                .push(format!("failed to retrigger udev policy for {}", card.card));
        }
    }
    report.actions.push(if rules.is_empty() {
        "removed stale Legionix Mutter/GDM runtime policy and retriggered DRM devices".into()
    } else {
        format!(
            "applied Mutter/GDM runtime recovery policy and retriggered DRM devices: {}",
            rules.join("; ")
        )
    });
}

fn mutter_recovery_rules(topology: &DrmTopology, intent: Option<&GpuPrimaryIntent>) -> Vec<String> {
    let viable = topology.viable_cards();
    let preferred = intent
        .and_then(|intent| {
            topology.cards.iter().find(|card| {
                if !card.display_capable() || card.role != CardRole::Integrated {
                    return false;
                }
                intent
                    .pci
                    .as_deref()
                    .map(|pci| card.pci == pci)
                    .unwrap_or(card.role == CardRole::Integrated)
            })
        })
        .or_else(|| {
            topology
                .cards
                .iter()
                .find(|card| card.display_capable() && card.role == CardRole::Integrated)
        });
    let mut rules = Vec::new();
    for card in &topology.cards {
        let is_viable = viable.iter().any(|candidate| candidate.card == card.card);
        if is_viable && card.mutter_ignored {
            rules.push(format!(
                "SUBSYSTEM==\"drm\", KERNEL==\"{}\", TAG-=\"mutter-device-ignore\"",
                card.card
            ));
        }
        if card.mutter_preferred_primary
            && (!is_viable || preferred.is_some_and(|preferred| preferred.card != card.card))
        {
            rules.push(format!(
                "SUBSYSTEM==\"drm\", KERNEL==\"{}\", TAG-=\"mutter-device-preferred-primary\"",
                card.card
            ));
        }
    }
    if let Some(preferred) = preferred
        && !preferred.mutter_preferred_primary
    {
        rules.push(format!(
            "SUBSYSTEM==\"drm\", KERNEL==\"{}\", TAG+=\"mutter-device-preferred-primary\"",
            preferred.card
        ));
    }
    rules
}

fn repair_dangerous_xorg_configs(
    required_drivers: &BTreeSet<String>,
    dry_run: bool,
    report: &mut BootGuardReport,
) {
    let mut conflicts = Vec::new();
    for path in xorg_config_candidates() {
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(error) => {
                report
                    .warnings
                    .push(format!("cannot inspect {}: {error}", path.display()));
                continue;
            }
        };
        let ignored = xorg_ignored_drivers(&raw)
            .intersection(required_drivers)
            .cloned()
            .collect::<BTreeSet<_>>();
        if !ignored.is_empty() {
            conflicts.push((path, ignored));
        }
    }
    let ignored_union = conflicts
        .iter()
        .flat_map(|(_, drivers)| drivers.iter().cloned())
        .collect::<BTreeSet<_>>();
    if !covers_all_required(required_drivers, &ignored_union) {
        return;
    }
    for (path, ignored) in conflicts {
        let ignored = ignored.into_iter().collect::<Vec<_>>().join(",");
        if dry_run {
            report.actions.push(format!(
                "would quarantine {} because effective Xorg policy leaves no display driver; ignored={ignored}",
                path.display()
            ));
            continue;
        }
        match quarantine_in_place(&path, "no-display", false) {
            Ok(disabled) => report.actions.push(format!(
                "quarantined Xorg policy that left no display driver; ignored={ignored}; backup={}",
                disabled.display()
            )),
            Err(error) => report
                .warnings
                .push(format!("failed to quarantine {}: {error}", path.display())),
        }
    }
}

fn repair_dangerous_modprobe_configs(
    required_drivers: &BTreeSet<String>,
    dry_run: bool,
    report: &mut BootGuardReport,
) {
    let mut conflicts = Vec::new();
    for path in modprobe_config_candidates() {
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(error) => {
                report
                    .warnings
                    .push(format!("cannot inspect {}: {error}", path.display()));
                continue;
            }
        };
        let blocked = required_drivers
            .iter()
            .filter(|driver| modprobe_blocks_driver(&raw, driver))
            .cloned()
            .collect::<BTreeSet<_>>();
        if !blocked.is_empty() {
            conflicts.push((path, blocked));
        }
    }
    let blocked_union = conflicts
        .iter()
        .flat_map(|(_, drivers)| drivers.iter().cloned())
        .collect::<BTreeSet<_>>();
    if !covers_all_required(required_drivers, &blocked_union) {
        return;
    }
    for (path, blocked) in conflicts {
        let blocked = blocked.into_iter().collect::<Vec<_>>().join(",");
        if dry_run {
            report.actions.push(format!(
                "would quarantine {} because effective module policy leaves no display driver; blocked={blocked}",
                path.display()
            ));
            continue;
        }
        match quarantine_in_place(&path, "no-display", false) {
            Ok(disabled) => report.actions.push(format!(
                "quarantined module policy that left no display driver; blocked={blocked}; backup={}",
                disabled.display()
            )),
            Err(error) => report
                .warnings
                .push(format!("failed to quarantine {}: {error}", path.display())),
        }
    }
}

fn covers_all_required(required: &BTreeSet<String>, blocked: &BTreeSet<String>) -> bool {
    !required.is_empty() && required.iter().all(|driver| blocked.contains(driver))
}

fn record_cmdline_conflict(required_drivers: &BTreeSet<String>, report: &mut BootGuardReport) {
    let Ok(cmdline) = fs::read_to_string("/proc/cmdline") else {
        return;
    };
    let blocked = required_drivers
        .iter()
        .filter(|driver| cmdline_blocks_driver(&cmdline, driver))
        .cloned()
        .collect::<Vec<_>>();
    if blocked.len() == required_drivers.len() {
        report.warnings.push(format!(
            "kernel command line blocks every usable display driver ({}); persistent bootloader configuration requires manual repair",
            blocked.join(",")
        ));
    }
}

fn override_is_unsafe(topology: &DrmTopology, value: Option<&str>) -> bool {
    let Some(value) = value else {
        return false;
    };
    if value.trim().is_empty() {
        return true;
    }
    let mut selected = Vec::new();
    for raw in value.split(':').filter(|part| !part.is_empty()) {
        let path = Path::new(raw);
        let Some(card) = topology.card_for_node(path) else {
            return true;
        };
        if !card.usable() {
            return true;
        }
        selected.push(card);
    }
    if selected.is_empty() {
        return true;
    }
    let viable = topology.viable_cards();
    let Some(expected_primary) = topology.safe_device_order(None).first().cloned() else {
        return true;
    };
    selected
        .first()
        .is_none_or(|card| card.dev_node != expected_primary)
        || viable
            .iter()
            .any(|viable| !selected.iter().any(|selected| selected.card == viable.card))
}

fn repair_user_gpu_overrides(
    home: &Path,
    config_dir: &Path,
    topology: &DrmTopology,
) -> io::Result<usize> {
    let mut candidates = vec![
        home.join(".profile"),
        home.join(".bash_profile"),
        home.join(".bash_login"),
        home.join(".zprofile"),
        home.join(".xprofile"),
        config_dir.join("uwsm/env"),
        config_dir.join("uwsm/env-hyprland"),
        config_dir.join("sway/config"),
        config_dir.join("river/init"),
    ];
    collect_regular_files(&config_dir.join("environment.d"), 1, &mut candidates);
    collect_regular_files(&config_dir.join("plasma-workspace/env"), 1, &mut candidates);
    collect_regular_files(&config_dir.join("hypr"), 4, &mut candidates);
    candidates.sort();
    candidates.dedup();

    let mut repaired = 0;
    for path in candidates {
        if !path.is_file()
            || inactive_config_copy(&path)
            || fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            continue;
        }
        let metadata = fs::metadata(&path)?;
        if metadata.len() > 1024 * 1024 {
            continue;
        }
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == io::ErrorKind::InvalidData => continue,
            Err(error) => return Err(error),
        };
        let mut changed = false;
        let mut output = String::with_capacity(raw.len());
        for line in raw.split_inclusive('\n') {
            let without_newline = line.strip_suffix('\n').unwrap_or(line);
            if standalone_gpu_override(without_newline)
                .is_some_and(|(_, value)| override_is_unsafe(topology, Some(value)))
            {
                changed = true;
                repaired += 1;
                continue;
            }
            output.push_str(line);
        }
        if !changed {
            continue;
        }
        let backup = backup_path(&path, "unsafe-gpu-override");
        fs::copy(&path, &backup)?;
        atomic_write_with_permissions(&path, output.as_bytes(), metadata.permissions())?;
        eprintln!(
            "legionix gpu guard: neutralized unsafe GPU override in {}; backup={}",
            path.display(),
            backup.display()
        );
    }
    Ok(repaired)
}

fn inactive_config_copy(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    name.contains(".disabled")
        || name.contains(".legionix-disabled-")
        || name.ends_with(".bak")
        || name.ends_with(".backup")
        || name.ends_with('~')
}

fn standalone_gpu_override(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }

    let shell = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
    if let Some((key, value)) = shell.split_once('=')
        && DRM_DEVICE_ENV_VARS.contains(&key.trim())
    {
        let value = trim_config_value(value);
        if value.chars().any(char::is_whitespace)
            || value.contains(';')
            || value.contains('&')
            || value.contains('|')
        {
            return None;
        }
        return Some((key.trim(), value));
    }

    let (directive, value) = trimmed.split_once('=')?;
    if !directive.trim().eq_ignore_ascii_case("env") {
        return None;
    }
    let (key, value) = value.split_once(',')?;
    let key = key.trim();
    DRM_DEVICE_ENV_VARS
        .contains(&key)
        .then(|| (key, trim_config_value(value)))
}

fn trim_config_value(value: &str) -> &str {
    value
        .trim()
        .trim_matches(|character| character == '"' || character == '\'')
}

fn legacy_preferred_pci(path: &Path, topology: &DrmTopology) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    raw.lines()
        .filter_map(|line| {
            line.strip_prefix("KWIN_DRM_DEVICES=")
                .or_else(|| line.strip_prefix("WLR_DRM_DEVICES="))
                .or_else(|| line.strip_prefix("AQ_DRM_DEVICES="))
        })
        .flat_map(|value| value.split(':'))
        .find_map(|node| topology.card_for_node(Path::new(node)))
        .map(|card| card.pci.clone())
        .filter(|pci| !pci.is_empty())
}

fn fallback_role(vendor: &str, driver: &str, internal_panel: bool) -> CardRole {
    match vendor.trim().to_ascii_lowercase().as_str() {
        "0x10de" => CardRole::Discrete,
        "0x8086" => CardRole::Integrated,
        "0x1002" if internal_panel => CardRole::Integrated,
        _ if matches!(driver, "i915" | "xe") => CardRole::Integrated,
        _ => CardRole::Unknown,
    }
}

fn is_card_name(name: &str) -> bool {
    name.strip_prefix("card").is_some_and(|suffix| {
        !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
    })
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().to_string())
}

fn udev_tags(sysfs_path: &Path) -> BTreeSet<String> {
    let Ok(output) = std::process::Command::new("udevadm")
        .args(["info", "--query=property", "--path"])
        .arg(sysfs_path)
        .output()
    else {
        return BTreeSet::new();
    };
    if !output.status.success() {
        return BTreeSet::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            line.strip_prefix("CURRENT_TAGS=")
                .or_else(|| line.strip_prefix("TAGS="))
        })
        .flat_map(|value| value.split(':'))
        .filter(|tag| !tag.is_empty())
        .map(str::to_string)
        .collect()
}

fn normalize_driver(driver: &str) -> String {
    let lower = driver.trim().trim_matches('"').to_ascii_lowercase();
    match lower.as_str() {
        "nvidia-drm" | "nvidia_drm" => "nvidia".into(),
        other => other.into(),
    }
}

fn xorg_ignored_drivers(raw: &str) -> BTreeSet<String> {
    let mut in_output_section = false;
    let mut ignored = false;
    let mut match_drivers: Vec<String> = Vec::new();
    let mut result = BTreeSet::new();
    for line in raw.lines() {
        let fields = config_fields(line);
        if fields.is_empty() {
            continue;
        }
        if fields[0].eq_ignore_ascii_case("section") {
            in_output_section = fields
                .get(1)
                .is_some_and(|kind| kind.eq_ignore_ascii_case("OutputClass"));
            ignored = false;
            match_drivers.clear();
            continue;
        }
        if fields[0].eq_ignore_ascii_case("endsection") {
            if in_output_section && ignored {
                result.extend(
                    match_drivers
                        .iter()
                        .map(|driver| normalize_driver(driver))
                        .filter(|driver| !driver.is_empty()),
                );
            }
            in_output_section = false;
            continue;
        }
        if !in_output_section {
            continue;
        }
        if fields[0].eq_ignore_ascii_case("matchdriver") {
            match_drivers.extend(
                fields
                    .iter()
                    .skip(1)
                    .flat_map(|value| value.split('|'))
                    .map(str::to_string),
            );
        } else if fields[0].eq_ignore_ascii_case("option")
            && fields
                .get(1)
                .is_some_and(|option| option.eq_ignore_ascii_case("IgnoreDevice"))
            && fields.get(2).is_some_and(|value| {
                matches!(
                    value.to_ascii_lowercase().as_str(),
                    "true" | "yes" | "on" | "1"
                )
            })
        {
            ignored = true;
        }
    }
    result
}

fn modprobe_blocks_driver(raw: &str, required_driver: &str) -> bool {
    raw.lines().any(|line| {
        let fields = config_fields(line);
        let Some(module) = fields.get(1) else {
            return false;
        };
        if !module_matches_driver(module, required_driver) {
            return false;
        }
        if fields[0].eq_ignore_ascii_case("blacklist") {
            return true;
        }
        fields[0].eq_ignore_ascii_case("install")
            && fields.iter().skip(2).any(|field| {
                let command = Path::new(field)
                    .file_name()
                    .and_then(OsStr::to_str)
                    .unwrap_or(field);
                matches!(command, "false" | "true" | ":")
            })
    })
}

fn cmdline_blocks_driver(cmdline: &str, required_driver: &str) -> bool {
    cmdline.split_ascii_whitespace().any(|argument| {
        [
            "module_blacklist=",
            "modprobe.blacklist=",
            "rd.driver.blacklist=",
        ]
        .iter()
        .find_map(|prefix| argument.strip_prefix(prefix))
        .is_some_and(|modules| {
            modules
                .split(',')
                .any(|module| module_matches_driver(module, required_driver))
        })
    })
}

fn module_matches_driver(module: &str, driver: &str) -> bool {
    if driver == "nvidia" {
        module == "nvidia" || module.starts_with("nvidia_")
    } else {
        module == driver
    }
}

fn config_fields(line: &str) -> Vec<String> {
    line.split('#')
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .map(|field| field.trim_matches('"').to_string())
        .collect()
}

fn xorg_config_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let main = PathBuf::from("/etc/X11/xorg.conf");
    if main.is_file() {
        paths.push(main);
    }
    for dir in [
        "/etc/X11/xorg.conf.d",
        "/usr/local/share/X11/xorg.conf.d",
        "/usr/share/X11/xorg.conf.d",
    ] {
        collect_conf_files(Path::new(dir), &mut paths);
    }
    paths.sort();
    paths.dedup();
    paths
}

fn modprobe_config_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for dir in [
        "/etc/modprobe.d",
        "/run/modprobe.d",
        "/usr/local/lib/modprobe.d",
        "/usr/lib/modprobe.d",
        "/lib/modprobe.d",
    ] {
        collect_conf_files(Path::new(dir), &mut paths);
    }
    paths.sort();
    paths.dedup();
    paths
}

fn collect_conf_files(dir: &Path, paths: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension() == Some(OsStr::new("conf")) && path.is_file() {
            paths.push(fs::canonicalize(&path).unwrap_or(path));
        }
    }
}

fn collect_regular_files(dir: &Path, remaining_depth: usize, paths: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            paths.push(path);
        } else if remaining_depth > 1 && path.is_dir() {
            collect_regular_files(&path, remaining_depth - 1, paths);
        }
    }
}

fn file_has_legionix_marker(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .is_some_and(|raw| raw.lines().take(3).any(|line| line.contains("legionix")))
}

fn quarantine_in_place(path: &Path, reason: &str, dry_run: bool) -> io::Result<PathBuf> {
    let disabled = backup_path(path, reason);
    if !dry_run {
        fs::rename(path, &disabled)?;
    }
    Ok(disabled)
}

fn backup_path(path: &Path, reason: &str) -> PathBuf {
    let file_name = path
        .file_name()
        .unwrap_or_else(|| OsStr::new("gpu-config"))
        .to_string_lossy();
    let boot = read_trimmed(Path::new("/proc/sys/kernel/random/boot_id"))
        .unwrap_or_else(|| std::process::id().to_string());
    let short_boot: String = boot
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .take(12)
        .collect();
    let mut disabled = path.with_file_name(format!(
        "{file_name}.legionix-disabled-{reason}-{short_boot}"
    ));
    if disabled.exists() {
        disabled = path.with_file_name(format!(
            "{file_name}.legionix-disabled-{reason}-{short_boot}-{}",
            std::process::id()
        ));
    }
    disabled
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let permissions = fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions());
    atomic_write_inner(path, bytes, permissions)
}

fn atomic_write_with_permissions(
    path: &Path,
    bytes: &[u8],
    permissions: fs::Permissions,
) -> io::Result<()> {
    atomic_write_inner(path, bytes, Some(permissions))
}

fn atomic_write_inner(
    path: &Path,
    bytes: &[u8],
    permissions: Option<fs::Permissions>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".{}.legionix-tmp-{}",
        path.file_name()
            .and_then(OsStr::to_str)
            .unwrap_or("gpu-config"),
        std::process::id()
    ));
    fs::write(&temporary, bytes)?;
    if let Some(permissions) = permissions {
        fs::set_permissions(&temporary, permissions)?;
    }
    fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_ID: AtomicU64 = AtomicU64::new(0);

    fn test_root(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "legionix-gpu-guard-{name}-{}-{}",
            std::process::id(),
            TEST_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn card(
        card: &str,
        pci: &str,
        driver: &str,
        role: CardRole,
        connected: &[&str],
        boot_vga: bool,
    ) -> DrmCard {
        DrmCard {
            card: card.into(),
            dev_node: PathBuf::from(format!("/dev/dri/{card}")),
            pci: pci.into(),
            driver: driver.into(),
            role,
            boot_vga,
            connected_outputs: connected.iter().map(|value| (*value).into()).collect(),
            internal_panel_connected: connected
                .iter()
                .any(|value| value.contains("eDP") || value.contains("LVDS")),
            node_present: true,
            mutter_ignored: false,
            mutter_preferred_primary: false,
        }
    }

    fn discrete_topology() -> DrmTopology {
        DrmTopology {
            cards: vec![
                card(
                    "card0",
                    "0000:06:00.0",
                    "amdgpu",
                    CardRole::Integrated,
                    &[],
                    false,
                ),
                card(
                    "card1",
                    "0000:01:00.0",
                    "nvidia",
                    CardRole::Discrete,
                    &["card1-eDP-1", "card1-HDMI-A-1"],
                    true,
                ),
            ],
        }
    }

    #[test]
    fn stale_card_pin_is_replaced_with_all_current_drm_devices() {
        let topology = discrete_topology();
        let intent = GpuPrimaryIntent {
            pci: Some("0000:06:00.0".into()),
        };
        let plan = environment_plan(
            &topology,
            Some(&intent),
            &[
                ("KWIN_DRM_DEVICES", Some("/dev/dri/card2")),
                ("WLR_DRM_DEVICES", Some("/dev/dri/card2")),
                ("AQ_DRM_DEVICES", Some("/dev/dri/card2")),
            ],
        );
        assert_eq!(
            plan.assignments,
            vec![
                (
                    "KWIN_DRM_DEVICES".into(),
                    "/dev/dri/card1:/dev/dri/card0".into()
                ),
                (
                    "WLR_DRM_DEVICES".into(),
                    "/dev/dri/card1:/dev/dri/card0".into()
                ),
                (
                    "AQ_DRM_DEVICES".into(),
                    "/dev/dri/card1:/dev/dri/card0".into()
                ),
            ]
        );
        assert!(plan.repaired);
    }

    #[test]
    fn integrated_preference_returns_after_switchable_card_renumbering() {
        let topology = DrmTopology {
            cards: vec![
                card(
                    "card1",
                    "0000:01:00.0",
                    "nvidia",
                    CardRole::Discrete,
                    &["card1-HDMI-A-1"],
                    false,
                ),
                card(
                    "card2",
                    "0000:06:00.0",
                    "amdgpu",
                    CardRole::Integrated,
                    &["card2-eDP-1"],
                    true,
                ),
            ],
        };
        let order = topology.safe_device_order(Some("0000:06:00.0"));
        assert_eq!(
            order,
            vec![
                PathBuf::from("/dev/dri/card2"),
                PathBuf::from("/dev/dri/card1")
            ]
        );
    }

    #[test]
    fn automatic_plan_keeps_non_connected_cards_for_hotplug() {
        let topology = discrete_topology();
        let plan = environment_plan(
            &topology,
            None,
            &[
                ("KWIN_DRM_DEVICES", Some("/dev/dri/card1")),
                ("WLR_DRM_DEVICES", Some("/dev/dri/card1")),
                ("AQ_DRM_DEVICES", Some("/dev/dri/card1")),
            ],
        );
        assert_eq!(
            plan.assignments,
            vec![
                (
                    "KWIN_DRM_DEVICES".into(),
                    "/dev/dri/card1:/dev/dri/card0".into()
                ),
                (
                    "WLR_DRM_DEVICES".into(),
                    "/dev/dri/card1:/dev/dri/card0".into()
                ),
                (
                    "AQ_DRM_DEVICES".into(),
                    "/dev/dri/card1:/dev/dri/card0".into()
                ),
            ]
        );
        assert!(!plan.repaired);
    }

    #[test]
    fn automatic_plan_prefers_igpu_without_hiding_connected_dgpu() {
        let topology = DrmTopology {
            cards: vec![
                card(
                    "card1",
                    "0000:01:00.0",
                    "nvidia",
                    CardRole::Discrete,
                    &["card1-HDMI-A-1"],
                    false,
                ),
                card(
                    "card2",
                    "0000:06:00.0",
                    "amdgpu",
                    CardRole::Integrated,
                    &["card2-eDP-1"],
                    true,
                ),
            ],
        };
        let plan = environment_plan(&topology, None, &[]);
        assert_eq!(
            plan.assignments,
            vec![
                (
                    "KWIN_DRM_DEVICES".into(),
                    "/dev/dri/card2:/dev/dri/card1".into()
                ),
                (
                    "WLR_DRM_DEVICES".into(),
                    "/dev/dri/card2:/dev/dri/card1".into()
                ),
                (
                    "AQ_DRM_DEVICES".into(),
                    "/dev/dri/card2:/dev/dri/card1".into()
                ),
            ]
        );
        assert!(!plan.repaired);
    }

    #[test]
    fn d_gpu_boot_route_wins_over_integrated_intent() {
        let topology = discrete_topology();
        let intent = GpuPrimaryIntent {
            pci: Some("0000:06:00.0".into()),
        };
        let plan = environment_plan(&topology, Some(&intent), &[]);
        assert_eq!(plan.assignments[0].1, "/dev/dri/card1:/dev/dri/card0");
    }

    #[test]
    fn dgpu_first_override_is_repaired_when_igpu_can_drive_a_display() {
        let topology = DrmTopology {
            cards: vec![
                card(
                    "card1",
                    "0000:01:00.0",
                    "nvidia",
                    CardRole::Discrete,
                    &["card1-HDMI-A-1"],
                    false,
                ),
                card(
                    "card2",
                    "0000:06:00.0",
                    "amdgpu",
                    CardRole::Integrated,
                    &["card2-eDP-1"],
                    true,
                ),
            ],
        };
        let plan = environment_plan(
            &topology,
            None,
            &[("KWIN_DRM_DEVICES", Some("/dev/dri/card1:/dev/dri/card2"))],
        );
        assert!(plan.repaired);
        assert_eq!(plan.assignments[0].1, "/dev/dri/card2:/dev/dri/card1");
    }

    #[test]
    fn empty_topology_does_not_set_empty_wlroots_or_aquamarine_filter() {
        let plan = environment_plan(
            &DrmTopology::default(),
            None,
            &[("WLR_DRM_DEVICES", Some("/dev/dri/card9"))],
        );
        assert!(plan.assignments.is_empty());
        assert!(!plan.repaired);
    }

    #[test]
    fn empty_explicit_filter_is_replaced_when_a_display_owner_exists() {
        let plan = environment_plan(&discrete_topology(), None, &[("WLR_DRM_DEVICES", Some(""))]);
        assert_eq!(
            plan.assignments
                .iter()
                .find(|(key, _)| key == "WLR_DRM_DEVICES")
                .map(|(_, value)| value.as_str()),
            Some("/dev/dri/card1:/dev/dri/card0")
        );
        assert!(plan.repaired);
    }

    #[test]
    fn persistent_user_overrides_are_neutralized_without_touching_safe_values() {
        let root = test_root("user-overrides");
        let config = root.join(".config");
        let environment_d = config.join("environment.d");
        let hypr = config.join("hypr");
        fs::create_dir_all(&environment_d).unwrap();
        fs::create_dir_all(&hypr).unwrap();
        let env_file = environment_d.join("80-gpu.conf");
        let disabled_file = environment_d.join("old-gpu.conf.disabled");
        let hypr_file = hypr.join("hyprland.conf");
        let profile = root.join(".profile");
        fs::write(&env_file, "KEEP_ME=yes\nWLR_DRM_DEVICES=/dev/dri/card9\n").unwrap();
        fs::write(
            &hypr_file,
            "monitor=,preferred,auto,1\nenv = AQ_DRM_DEVICES, /dev/dri/card8\n",
        )
        .unwrap();
        fs::write(&disabled_file, "WLR_DRM_DEVICES=/dev/dri/card9\n").unwrap();
        fs::write(&profile, "export KWIN_DRM_DEVICES=/dev/dri/card1\n").unwrap();

        let repaired = repair_user_gpu_overrides(&root, &config, &discrete_topology()).unwrap();
        assert_eq!(repaired, 2);
        assert_eq!(fs::read_to_string(&env_file).unwrap(), "KEEP_ME=yes\n");
        assert_eq!(
            fs::read_to_string(&hypr_file).unwrap(),
            "monitor=,preferred,auto,1\n"
        );
        assert_eq!(
            fs::read_to_string(&profile).unwrap(),
            "export KWIN_DRM_DEVICES=/dev/dri/card1\n"
        );
        assert_eq!(
            fs::read_to_string(&disabled_file).unwrap(),
            "WLR_DRM_DEVICES=/dev/dri/card9\n"
        );
        assert!(
            fs::read_dir(&environment_d)
                .unwrap()
                .flatten()
                .any(|entry| entry
                    .file_name()
                    .to_string_lossy()
                    .contains("legionix-disabled-unsafe-gpu-override"))
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mutter_rules_restore_viable_gpu_and_only_prefer_available_igpu() {
        let mut discrete = discrete_topology();
        discrete.cards[1].mutter_ignored = true;
        let intent = GpuPrimaryIntent {
            pci: Some("0000:06:00.0".into()),
        };
        let rules = mutter_recovery_rules(&discrete, Some(&intent));
        assert_eq!(
            rules,
            vec![
                "SUBSYSTEM==\"drm\", KERNEL==\"card1\", TAG-=\"mutter-device-ignore\"".to_string()
            ]
        );

        let mut switchable = discrete;
        switchable.cards[0].connected_outputs = vec!["card0-eDP-1".into()];
        switchable.cards[0].internal_panel_connected = true;
        switchable.cards[1].mutter_ignored = false;
        let rules = mutter_recovery_rules(&switchable, Some(&intent));
        assert!(rules.iter().any(|rule| {
            rule == "SUBSYSTEM==\"drm\", KERNEL==\"card0\", TAG+=\"mutter-device-preferred-primary\""
        }));
        assert!(
            mutter_recovery_rules(&switchable, None)
                .iter()
                .any(|rule| rule
                    == "SUBSYSTEM==\"drm\", KERNEL==\"card0\", TAG+=\"mutter-device-preferred-primary\""),
            "GNOME/Mutter must receive the same automatic iGPU-primary policy"
        );
    }

    #[test]
    fn policy_is_dangerous_only_when_every_viable_driver_is_blocked() {
        let required = BTreeSet::from(["amdgpu".into(), "nvidia".into()]);
        assert!(!covers_all_required(
            &required,
            &BTreeSet::from(["nvidia".into()])
        ));
        assert!(covers_all_required(
            &required,
            &BTreeSet::from(["amdgpu".into(), "nvidia".into()])
        ));
    }

    #[test]
    fn discrete_mode_uses_the_live_display_driver_before_nvidia_fallback() {
        let mut nouveau = discrete_topology();
        nouveau.cards[1].driver = "nouveau".into();
        assert_eq!(
            required_display_drivers(&nouveau, true),
            BTreeSet::from(["nouveau".into()])
        );

        let missing = DrmTopology {
            cards: vec![card(
                "card0",
                "0000:06:00.0",
                "amdgpu",
                CardRole::Integrated,
                &[],
                false,
            )],
        };
        assert_eq!(
            required_display_drivers(&missing, true),
            BTreeSet::from(["nvidia".into()])
        );

        let queued_next_boot = DrmTopology {
            cards: vec![
                card(
                    "card0",
                    "0000:06:00.0",
                    "amdgpu",
                    CardRole::Integrated,
                    &["card0-eDP-1"],
                    true,
                ),
                card(
                    "card1",
                    "0000:01:00.0",
                    "nvidia",
                    CardRole::Discrete,
                    &[],
                    false,
                ),
            ],
        };
        assert_eq!(
            required_display_drivers(&queued_next_boot, true),
            BTreeSet::from(["amdgpu".into()]),
            "current connected display owner wins over a queued next-boot route"
        );
    }

    #[test]
    fn xorg_ignore_device_conflict_matches_normalized_driver() {
        let raw = r#"
Section "OutputClass"
    Identifier "force-amd"
    MatchDriver "nvidia-drm"
    Option "IgnoreDevice" "true"
EndSection
"#;
        let ignored = xorg_ignored_drivers(raw);
        assert!(ignored.contains("nvidia"));
        assert!(!ignored.contains("amdgpu"));
    }

    #[test]
    fn modprobe_and_cmdline_conflicts_are_driver_scoped() {
        assert!(modprobe_blocks_driver("blacklist nvidia_drm\n", "nvidia"));
        assert!(modprobe_blocks_driver(
            "install amdgpu /bin/false\n",
            "amdgpu"
        ));
        assert!(!modprobe_blocks_driver("blacklist nouveau\n", "nvidia"));
        assert!(cmdline_blocks_driver(
            "quiet rd.driver.blacklist=nvidia,nvidia_drm",
            "nvidia"
        ));
    }
}
