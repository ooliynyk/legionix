//! The GPU snapshot the rest of the product consumes.
//!
//! This is the whole vocabulary available to the daemon API and the UI: no
//! sysfs path, kernel module name or PCI power-state string crosses this
//! boundary.

use serde::{Deserialize, Serialize};

use super::mode::{GpuMode, TransitionEffect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuRole {
    Integrated,
    Discrete,
}

/// Whether the vendor driver currently owns the device.
///
/// `Unknown` is reserved for an incomplete scan and never merged into
/// `Unbound`: a product action that could remove a live display must be able
/// to tell "proved nothing owns it" from "could not tell".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriverBinding {
    Bound,
    Unbound,
    Unknown,
}

/// Runtime power state as reported by the kernel's PM layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerState {
    Active,
    Suspended,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputKind {
    /// Built-in panel (eDP, LVDS, DSI).
    Internal,
    Hdmi,
    /// DisplayPort, including USB-C alternate mode on the integrated GPU.
    DisplayPort,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputState {
    Connected,
    Disconnected,
    Unknown,
}

/// One display connector and the GPU that physically owns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayOutput {
    pub name: String,
    pub kind: OutputKind,
    pub owner: GpuRole,
    pub state: OutputState,
    /// Whether a modeset is active. `None` means the kernel attribute could
    /// not be read; a gate must then treat the output as possibly lit.
    pub enabled: Option<bool>,
}

impl DisplayOutput {
    /// True unless the kernel proved the connector dark. An unreadable
    /// attribute counts as lit, because that is the safe direction for any
    /// decision that could remove a display.
    pub fn possibly_lit(&self) -> bool {
        self.state != OutputState::Disconnected && self.enabled != Some(false)
    }
}

/// One display-class GPU present on the PCI bus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuDevice {
    /// Stable PCI address; the only device identity that survives a reboot.
    pub address: String,
    pub role: GpuRole,
    pub vendor: String,
    pub model: Option<String>,
    pub driver: DriverBinding,
    pub power: PowerState,
    /// True when firmware selected this device as the boot display owner.
    /// This is what compositors natively use to pick their primary GPU.
    pub boot_display_owner: bool,
}

/// Facts about the discrete GPU's kernel driver, independent of firmware
/// policy and of PCI power state.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DriverStatus {
    pub modules_loaded: Vec<String>,
    pub blocked_at_boot: bool,
}

/// Exact ownership of the NVIDIA display function for recovery decisions.
/// A foreign binding is observed but never replaced by Legionix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscreteDriverBinding {
    Nvidia,
    Unbound,
    Foreign,
    Unknown,
}

/// Fresh, authoritative evidence for the one-shot discrete graphics recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscreteRecoveryState {
    pub observation_complete: bool,
    pub firmware_mode: Option<GpuMode>,
    pub managed_boot_blacklisted: bool,
    pub foreign_boot_blacklisted: bool,
    pub pending_mode: Option<GpuMode>,
    pub boot_blacklisted: bool,
    pub modules_loaded: Vec<String>,
    pub binding: DiscreteDriverBinding,
    pub nvidia_drm_available: bool,
    pub enabled_now: bool,
    pub recovery_required: bool,
    /// Core-owned UI eligibility. False for ambiguous/missing NVIDIA
    /// identity, foreign binding/boot policy, or an unrepairable firmware
    /// transition; clients never reconstruct this gate.
    pub can_enable_discrete_graphics: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum DiscreteRecoveryAction {
    RestoreFirmwareMode { mode: GpuMode },
    RemoveManagedBootBlacklist,
    LoadNvidiaModules,
    ReprobeNvidiaDevices,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscreteRecoveryActionStatus {
    Completed,
    Failed,
}

/// Cause-level failures safe to present to a user. Mechanical adapter errors
/// remain in daemon logs and never become display copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscreteRecoveryFailure {
    FirmwareModeUnavailable,
    FirmwareModeRefused,
    BootPolicyStillBlocksDriver,
    ModulesUnavailable,
    BindingUnavailable,
    DrmUnavailable,
    ObservationUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscreteRecoveryActionResult {
    pub action: DiscreteRecoveryAction,
    pub status: DiscreteRecoveryActionStatus,
    pub failure: Option<DiscreteRecoveryFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscreteRecoveryOutcome {
    EnabledNow,
    RebootRequired,
    Partial,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscreteRecoveryResult {
    pub outcome: DiscreteRecoveryOutcome,
    pub before: DiscreteRecoveryState,
    pub after: DiscreteRecoveryState,
    pub actions: Vec<DiscreteRecoveryActionResult>,
}

impl DriverStatus {
    pub fn loaded(&self) -> bool {
        !self.modules_loaded.is_empty()
    }
}

/// A process holding the discrete GPU open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuConsumer {
    pub pid: u32,
    pub name: String,
    /// Session or system components that must not be terminated to free the
    /// device; only a logout or a reboot releases them.
    pub system_owned: bool,
}

/// Mechanical process identity collected during one explicit holder scan.
/// Optional fields stay optional so a process racing with `/proc` reads is
/// visible but can never accidentally become actionable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerProcessFact {
    pub pid: u32,
    pub ppid: Option<u32>,
    pub start_time_ticks: Option<u64>,
    pub uid: Option<u32>,
    pub comm: String,
    pub exe: Option<String>,
    pub command: Option<Vec<String>>,
    pub cgroup: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DgpuOpenNodeDetail {
    pub fd: u32,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerHolderFact {
    pub process: ConsumerProcessFact,
    pub open_nodes: Vec<DgpuOpenNodeDetail>,
    pub ancestors: Vec<ConsumerProcessFact>,
    pub ancestor_chain_complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerFactScan {
    pub holders: Vec<ConsumerHolderFact>,
    pub scan_complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsumerCaller {
    pub uid: u32,
    pub pid: u32,
}

/// Stable token a process-control layer must re-check against a fresh scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DgpuConsumerIdentity {
    pub boot_id: String,
    pub root_pid: u32,
    pub start_time_ticks: u64,
    pub uid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DgpuConsumerProtection {
    ScanIncomplete,
    MissingProcessFacts,
    AmbiguousParentChain,
    ForeignUser,
    RootOwned,
    SessionOrSystemProcess,
    CallerProcess,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DgpuHolderDetail {
    pub pid: u32,
    pub start_time_ticks: Option<u64>,
    pub name: String,
    pub open_nodes: Vec<DgpuOpenNodeDetail>,
}

/// One logical user application or one protected/system holder group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DgpuConsumerGroup {
    /// Present only for a positively proved caller-owned application.
    pub identity: Option<DgpuConsumerIdentity>,
    /// Root PID selected by the grouping scan. It is zero after protected
    /// redaction, except for a positively proved same-UID session/system
    /// group where it is a read-only diagnostic and never an action target.
    pub root_pid: u32,
    pub uid: Option<u32>,
    pub name: String,
    pub executable: Option<String>,
    pub command: Option<Vec<String>>,
    pub cgroup: Option<Vec<String>>,
    pub holders: Vec<DgpuHolderDetail>,
    /// `None` means mechanically eligible for a later authorization layer.
    /// Core never authorizes or signals a process itself.
    pub protection: Option<DgpuConsumerProtection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DgpuConsumerInventory {
    pub boot_id: String,
    pub scan_complete: bool,
    pub groups: Vec<DgpuConsumerGroup>,
}

fn comm_matches(name: &str, expected: &str) -> bool {
    const TASK_COMM_VISIBLE_BYTES: usize = 15;
    let name = name.trim();
    name.eq_ignore_ascii_case(expected)
        || (expected.len() > TASK_COMM_VISIBLE_BYTES
            && expected.is_ascii()
            && name.eq_ignore_ascii_case(&expected[..TASK_COMM_VISIBLE_BYTES]))
}

/// A process name is only ever additional protection. A name match never
/// establishes application ownership or eligibility.
pub fn is_protected_process_name(name: &str) -> bool {
    [
        "systemd",
        "init",
        "dbus-daemon",
        "dbus-broker",
        "systemd-logind",
        "seatd",
        "elogind",
        "greetd",
        "nvidia-powerd",
        "nvidia-persistenced",
        "kwin_wayland",
        "kwin_wayland_wrapper",
        "kwin_x11",
        "kwin",
        "plasmashell",
        "mutter",
        "mutter-x11-frames",
        "gnome-shell",
        "sway",
        "swaybg",
        "Hyprland",
        "river",
        "niri",
        "cosmic-comp",
        "weston",
        "labwc",
        "wayfire",
        "Xorg",
        "Xwayland",
        "cinnamon",
        "cinnamon-launcher",
        "xfwm4",
        "xfce4-session",
        "xdg-desktop-portal",
        "xdg-desktop-portal-wlr",
        "xdg-desktop-portal-gnome",
        "xdg-desktop-portal-kde",
        "xdg-desktop-portal-hyprland",
        "pipewire",
        "wireplumber",
        "sddm",
        "sddm-greeter",
        "sddm-helper",
        "gdm",
        "gdm-session-worker",
        "gdm-x-session",
        "gdm-wayland-session",
        "lightdm",
        "ly",
    ]
    .iter()
    .any(|expected| comm_matches(name, expected))
}

/// What the product told firmware to do and whether that boot happened yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeExpectation {
    pub mode: GpuMode,
    /// Boot in which the request was made; a different current boot means the
    /// restart the request needed has already happened.
    pub boot_id: String,
}

/// Domain-level statements about the current state. The UI localizes these;
/// it never composes a hardware sentence itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Advisory {
    /// A requested mode is written to firmware but this boot still runs the
    /// old route.
    RebootRequiredForMode { mode: GpuMode },
    /// The discrete GPU is present but no vendor driver owns it, so none of
    /// its outputs can light up. Only reported when the active mode expects
    /// the GPU to work.
    DriverUnbound,
    /// The discrete GPU is deliberately unused because iGPU-only is active.
    /// This is the working state of that mode, not a problem.
    DiscreteOffByPolicy { mode: GpuMode },
    /// The HDMI port is wired to the discrete GPU, so iGPU-only leaves it
    /// dark and external displays must use USB-C.
    HdmiOnDiscrete,
    /// Firmware selected the discrete GPU as the boot display owner, so the
    /// desktop renders on it. Reported, never silently overridden.
    DesktopOnDiscrete,
    /// A boot blacklist prevents the driver the active mode needs.
    BlacklistConflictsWithMode { mode: GpuMode },
    /// The integrated GPU is boot_vga, but NVIDIA's framebuffer is still
    /// configured. Disabling it lets the discrete GPU suspend after HDMI is
    /// unplugged without changing display routing.
    NvidiaFramebufferRecommended,
    /// A display was unplugged from the discrete GPU but the compositor left
    /// the output programmed, which keeps the GPU out of runtime suspend until
    /// the session restarts. Measured on 82Y5: clearing it took a fresh
    /// compositor; the connector then went `disabled` and the device reached
    /// `D3cold` immediately.
    StaleOutputHoldsDiscrete { outputs: Vec<String> },
    /// A restart happened but firmware does not report the requested mode.
    ExpectationUnmet { requested: GpuMode, actual: GpuMode },
}

/// Why removing the discrete driver is refused right now.
///
/// The domain publishes this so the UI can disable the action and say why
/// without deriving its own verdict — two implementations of the same rule
/// drifted apart once already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum DriverRemovalBlock {
    /// The discrete GPU drives, or may drive, a connected output.
    DrivesOutput { outputs: Vec<String> },
    /// No integrated GPU owns a connected internal panel to fall back to.
    NoIntegratedPanel,
    /// Processes still hold the device open.
    Held { holders: Vec<String> },
    /// The driver binding could not be determined.
    BindingUnknown,
    /// Nothing has proved the device is free: the expensive holder scan was
    /// not part of this observation.
    HoldersUnverified,
}

/// Everything the product knows about the GPUs right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuSnapshot {
    /// Modes this firmware advertises. Empty when the bridge is unavailable.
    pub supported_modes: Vec<GpuMode>,
    /// Mode firmware reports as configured, if it could be read.
    pub active_mode: Option<GpuMode>,
    /// Firmware exposes its capability-gated dGPU deactivation hint.
    pub deactivation_supported: bool,
    pub devices: Vec<GpuDevice>,
    pub outputs: Vec<DisplayOutput>,
    pub driver: DriverStatus,
    pub consumers: Vec<GpuConsumer>,
    /// True when this observation actually walked `/proc` for holders. An
    /// empty list means "none" only when this is true.
    ///
    /// Defaulted on the wire: this snapshot crosses D-Bus, so a newer GUI can
    /// meet a daemon from before the field existed during an upgrade. Absent
    /// reads as "nothing was proved", which is the fail-closed direction — and
    /// a required field here made every snapshot unparseable instead.
    #[serde(default)]
    pub consumers_scanned: bool,
    /// Whether the product-owned module policy currently leaves the framebuffer
    /// on the GPU selected as `boot_vga` for this boot.
    #[serde(default)]
    pub framebuffer_boot_vga_only: bool,
    /// Authoritative recovery verdict. Optional on the wire so a new client
    /// can still read a snapshot from an older daemon during an upgrade.
    #[serde(default)]
    pub discrete_recovery: Option<DiscreteRecoveryState>,
    pub expectation: Option<ModeExpectation>,
    /// `None` means removing the discrete driver is currently allowed.
    pub driver_removal_block: Option<DriverRemovalBlock>,
    pub advisories: Vec<Advisory>,
}

impl GpuSnapshot {
    pub fn discrete(&self) -> Option<&GpuDevice> {
        self.devices
            .iter()
            .find(|device| device.role == GpuRole::Discrete)
    }

    pub fn integrated(&self) -> Option<&GpuDevice> {
        self.devices
            .iter()
            .find(|device| device.role == GpuRole::Integrated)
    }

    pub fn supports(&self, mode: GpuMode) -> bool {
        self.supported_modes.contains(&mode)
    }
}

/// Result of asking the product to change the firmware mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ModeRequest {
    /// Firmware already reports this mode; nothing was written.
    AlreadyActive { mode: GpuMode },
    /// Written and in effect for this boot.
    Applied { mode: GpuMode },
    /// Written and accepted; the route changes after a restart.
    RebootRequired { mode: GpuMode },
}

impl ModeRequest {
    pub fn from_effect(mode: GpuMode, effect: TransitionEffect) -> Self {
        match effect {
            TransitionEffect::AppliesNow => ModeRequest::Applied { mode },
            TransitionEffect::RequiresReboot => ModeRequest::RebootRequired { mode },
        }
    }
}

/// One repair reconciliation performed, for the journal and the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HygieneAction {
    pub detail: String,
}

/// Outcome of post-boot reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReconcileReport {
    pub actions: Vec<HygieneAction>,
    pub warnings: Vec<String>,
    /// Verdict on a request made in an earlier boot, when there was one.
    pub expectation: Option<ExpectationVerdict>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum ExpectationVerdict {
    /// The restart happened and firmware reports the requested mode.
    Met { mode: GpuMode },
    /// The restart happened and firmware reports something else.
    Unmet { requested: GpuMode, actual: GpuMode },
    /// Still the same boot as the request: nothing to judge yet.
    Pending { mode: GpuMode },
}
