//! Vendor-neutral GPU telemetry facade.
//!
//! Wraps `amdgpu-sysfs` (and — planned — `nvml-wrapper` for NVIDIA) behind a
//! single trait so consumers see every GPU in the machine as one uniform
//! interface: iGPU, dGPU, or both. Multi-GPU by construction — `discover()`
//! returns a `Vec` with one entry per detected card.

use std::path::{Path, PathBuf};

use amdgpu_sysfs::gpu_handle::GpuHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuKind {
    Integrated,
    Discrete,
    Unknown,
}

/// Presentation classification only. Do not use this to authorize hardware
/// mutations: AMD's VRAM-based `GpuKind` distinction is intentionally a UI
/// heuristic and is not positive fallback-display evidence.
pub fn integrated_gpu_present() -> bool {
    discover()
        .into_iter()
        .any(|gpu| gpu.kind() == GpuKind::Integrated)
}

fn fallback_topology_is_safe(driver: &str, boot_vga: bool, internal_panel: bool) -> bool {
    matches!(driver, "amdgpu" | "i915" | "xe" | "radeon") && boot_vga && internal_panel
}

/// Positive, model-neutral evidence that a bound non-NVIDIA DRM device owns
/// the active internal panel and was selected by firmware as boot VGA.
///
/// This intentionally does not use VRAM size or PCI IDs. A discrete AMD GPU
/// can satisfy any one of these facts, so hardware-off callers must combine
/// this topology with a validated non-dGPU-only WMI display route.
fn integrated_display_fallback_checked() -> std::io::Result<bool> {
    let drm_root = Path::new("/sys/class/drm");
    let entries: Vec<_> = std::fs::read_dir(drm_root)?.collect::<Result<_, _>>()?;
    for entry in &entries {
        let card = entry.file_name().to_string_lossy().into_owned();
        let Some(suffix) = card.strip_prefix("card") else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let device = entry.path().join("device");
        let Some(driver) = driver_of(&device) else {
            continue;
        };
        let boot_vga = std::fs::read_to_string(device.join("boot_vga"))
            .ok()
            .is_some_and(|value| value.trim() == "1");
        let mut internal_panel = false;
        for connector in &entries {
            let name = connector.file_name().to_string_lossy().into_owned();
            let internal = ["eDP", "LVDS", "DSI"]
                .iter()
                .any(|kind| name.starts_with(&format!("{card}-{kind}-")));
            if !internal {
                continue;
            }
            let connected = std::fs::read_to_string(connector.path().join("status"))?;
            let enabled = std::fs::read_to_string(connector.path().join("enabled"))?;
            if connected.trim() == "connected" && enabled.trim() == "enabled" {
                internal_panel = true;
                break;
            }
        }
        if fallback_topology_is_safe(&driver, boot_vga, internal_panel) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn integrated_display_fallback_present() -> bool {
    integrated_display_fallback_checked()
        .inspect_err(|error| log::warn!("integrated display fallback scan unavailable: {error}"))
        .unwrap_or(false)
}

/// Whether an enabled connected DRM output belongs to an NVIDIA card.
///
/// The control path must distinguish "none found" from "could not prove it":
/// unloading the driver after an incomplete DRM scan can remove a live display.
pub fn nvidia_active_display_connected() -> std::io::Result<bool> {
    let drm_root = Path::new("/sys/class/drm");
    let entries: Vec<_> = std::fs::read_dir(drm_root)?.collect::<Result<_, _>>()?;
    let mut nvidia_cards = std::collections::HashSet::new();
    for entry in &entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name
            .strip_prefix("card")
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let vendor_path = entry.path().join("device/vendor");
        match std::fs::read_to_string(&vendor_path) {
            Ok(value) if value.trim().eq_ignore_ascii_case("0x10de") => {
                nvidia_cards.insert(name);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    for connector in &entries {
        let name = connector.file_name().to_string_lossy().into_owned();
        let Some((card, _)) = name.split_once('-') else {
            continue;
        };
        if !nvidia_cards.contains(card) {
            continue;
        }
        let connected = std::fs::read_to_string(connector.path().join("status"))?;
        let enabled = std::fs::read_to_string(connector.path().join("enabled"))?;
        if connected.trim() == "connected" && enabled.trim() == "enabled" {
            return Ok(true);
        }
    }
    Ok(false)
}

fn require_integrated_display_fallback(action: &str) -> std::io::Result<()> {
    if integrated_display_fallback_checked()? {
        return Ok(());
    }
    let detail = format!(
        "refusing {action}: no bound non-NVIDIA boot-VGA device owns an active internal panel"
    );
    log::warn!("{detail}");
    Err(std::io::Error::other(detail))
}

fn nvidia_display_function(class: u32, vendor: u32) -> bool {
    vendor == 0x10de && matches!(class & 0xffff00, 0x030000 | 0x030200)
}

fn switchable_display_function(class: u32, vendor: u32, driver: &str) -> bool {
    matches!(class & 0xffff00, 0x030000 | 0x030200)
        && matches!(
            (vendor, driver),
            (0x1002, "amdgpu" | "radeon") | (0x8086, "i915" | "xe")
        )
}

fn parse_sysfs_hex(path: &Path) -> std::io::Result<u32> {
    let raw = std::fs::read_to_string(path)?;
    u32::from_str_radix(raw.trim().trim_start_matches("0x"), 16).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid hexadecimal value at {}: {error}", path.display()),
        )
    })
}

fn bound_nvidia_display_function() -> std::io::Result<Option<String>> {
    let entries: Vec<_> = std::fs::read_dir("/sys/bus/pci/devices")?.collect::<Result<_, _>>()?;
    for entry in entries {
        let vendor = parse_sysfs_hex(&entry.path().join("vendor"))?;
        let class = parse_sysfs_hex(&entry.path().join("class"))?;
        if !nvidia_display_function(class, vendor) {
            continue;
        }
        if driver_of(&entry.path()).as_deref() == Some("nvidia") {
            return Ok(Some(entry.file_name().to_string_lossy().into_owned()));
        }
    }
    Ok(None)
}

fn bound_switchable_display_function() -> std::io::Result<Option<(String, String)>> {
    let entries: Vec<_> = std::fs::read_dir("/sys/bus/pci/devices")?.collect::<Result<_, _>>()?;
    for entry in entries {
        let vendor = parse_sysfs_hex(&entry.path().join("vendor"))?;
        let class = parse_sysfs_hex(&entry.path().join("class"))?;
        let Some(driver) = driver_of(&entry.path()) else {
            continue;
        };
        if switchable_display_function(class, vendor, &driver) {
            return Ok(Some((
                entry.file_name().to_string_lossy().into_owned(),
                driver,
            )));
        }
    }
    Ok(None)
}

fn modules_boot_blocked_checked(modules: &[&str]) -> std::io::Result<bool> {
    let cmdline = std::fs::read_to_string("/proc/cmdline")?;
    if cmdline.split_ascii_whitespace().any(|argument| {
        [
            "module_blacklist=",
            "modprobe.blacklist=",
            "rd.driver.blacklist=",
        ]
        .iter()
        .find_map(|prefix| argument.strip_prefix(prefix))
        .is_some_and(|list| list.split(',').any(|module| modules.contains(&module)))
    }) {
        return Ok(true);
    }

    let output = std::process::Command::new("modprobe")
        .arg("--showconfig")
        .output()?;
    if !output.status.success() {
        return Err(std::io::Error::other(format!(
            "modprobe --showconfig failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        let mut fields = line
            .split('#')
            .next()
            .unwrap_or_default()
            .split_whitespace();
        fields.next() == Some("blacklist")
            && fields
                .next()
                .is_some_and(|module| modules.contains(&module))
    }))
}

fn nvidia_boot_blocked_checked() -> std::io::Result<bool> {
    modules_boot_blocked_checked(&["nvidia", "nvidia_drm", "nvidia_modeset", "nvidia_uvm"])
}

fn switchable_driver_boot_blocked_checked(driver: &str) -> std::io::Result<bool> {
    modules_boot_blocked_checked(&[driver])
}

fn required_nvidia_modules_loaded(modules: &[String]) -> bool {
    ["nvidia", "nvidia_modeset", "nvidia_drm"]
        .iter()
        .all(|required| modules.iter().any(|module| module == required))
}

/// Fresh topology and boot-readiness evidence for the BIOS display-route
/// selector. This route is applied by firmware at POST, so an already-active
/// internal panel is not required for Switchable; the fallback GPU must still
/// enumerate and be bound to its normal driver now.
pub fn preflight_bios_graphics_mode_transition(
    mode: crate::wmi_bridge::BiosGraphicsMode,
) -> std::io::Result<()> {
    match mode {
        crate::wmi_bridge::BiosGraphicsMode::Discrete => {
            let pci = bound_nvidia_display_function()?.ok_or_else(|| {
                std::io::Error::other(
                    "refusing Discrete BIOS graphics mode because no NVIDIA display function is bound to nvidia",
                )
            })?;
            let modules = nvidia_loaded_modules_checked()?;
            if !required_nvidia_modules_loaded(&modules) {
                return Err(std::io::Error::other(format!(
                    "refusing Discrete BIOS graphics mode because required NVIDIA modules are unavailable; loaded=[{}]",
                    modules.join(", ")
                )));
            }
            if nvidia_boot_blocked_checked()? {
                return Err(std::io::Error::other(
                    "refusing Discrete BIOS graphics mode while NVIDIA is blacklisted for the next boot",
                ));
            }
            log::info!(
                "Discrete BIOS graphics preflight passed: pci={pci}; modules=[{}]",
                modules.join(", ")
            );
            Ok(())
        }
        crate::wmi_bridge::BiosGraphicsMode::Switchable => {
            let (pci, driver) = bound_switchable_display_function()?.ok_or_else(|| {
                std::io::Error::other(
                    "refusing Switchable BIOS graphics mode because no AMD/Intel display function is bound to its normal driver",
                )
            })?;
            if switchable_driver_boot_blocked_checked(&driver)? {
                return Err(std::io::Error::other(format!(
                    "refusing Switchable BIOS graphics mode while {driver} is blacklisted for the next boot"
                )));
            }
            log::info!("Switchable BIOS graphics preflight passed: pci={pci}; driver={driver}");
            Ok(())
        }
    }
}

/// Fresh fail-closed safety evidence for firmware GPU working-mode mutation.
pub fn preflight_gpu_mode_transition(mode: crate::wmi_bridge::GpuMode) -> std::io::Result<()> {
    match mode {
        crate::wmi_bridge::GpuMode::IGpuOnly => {
            require_integrated_display_fallback("iGPU-only firmware mode")?;
            if nvidia_active_display_connected()? {
                return Err(std::io::Error::other(
                    "refusing iGPU-only mode while NVIDIA owns an enabled connected display",
                ));
            }
            let mut critical_holders = dgpu_consumers_checked()?
                .into_iter()
                .filter(|consumer| is_system_dgpu_holder(&consumer.name))
                .map(|consumer| consumer.name)
                .collect::<Vec<_>>();
            critical_holders.sort();
            critical_holders.dedup();
            if !critical_holders.is_empty() {
                return Err(std::io::Error::other(format!(
                    "refusing iGPU-only mode while critical NVIDIA holders are active: {}",
                    critical_holders.join(", ")
                )));
            }
            Ok(())
        }
        crate::wmi_bridge::GpuMode::DGpuOnly => {
            let pci = bound_nvidia_display_function()?.ok_or_else(|| {
                std::io::Error::other(
                    "refusing dGPU-only mode because no NVIDIA VGA/3D PCI function is bound to the nvidia driver",
                )
            })?;
            let modules = nvidia_loaded_modules_checked()?;
            if !required_nvidia_modules_loaded(&modules) {
                return Err(std::io::Error::other(format!(
                    "refusing dGPU-only mode because required NVIDIA modules are unavailable; loaded=[{}]",
                    modules.join(", ")
                )));
            }
            if nvidia_boot_blocked_checked()? {
                return Err(std::io::Error::other(
                    "refusing dGPU-only mode while NVIDIA is blacklisted for the next boot",
                ));
            }
            log::info!(
                "dGPU-only preflight passed: pci={pci}; modules=[{}]; boot_blacklist=false",
                modules.join(", ")
            );
            Ok(())
        }
        crate::wmi_bridge::GpuMode::Hybrid | crate::wmi_bridge::GpuMode::Auto => Ok(()),
    }
}

fn require_safe_display_fallback(action: &str) -> std::io::Result<()> {
    require_integrated_display_fallback(action)?;
    match crate::wmi_bridge::get_gpu_mode() {
        Ok(crate::wmi_bridge::GpuMode::DGpuOnly) => {
            let detail = format!("refusing {action}: firmware reports dGPU-only display routing");
            log::warn!("{detail}");
            Err(std::io::Error::other(detail))
        }
        Ok(mode) => {
            log::info!("{action} preflight: firmware GPU mode={mode:?}");
            Ok(())
        }
        Err(error) => {
            let detail =
                format!("refusing {action}: firmware display routing is unavailable ({error})");
            log::warn!("{detail}");
            Err(std::io::Error::other(detail))
        }
    }
}

pub trait GpuTelemetry {
    fn vendor(&self) -> &'static str;
    /// Human-readable model such as "AMD Radeon 780M". `None` if the driver
    /// doesn't expose a product name.
    fn model(&self) -> Option<String>;
    fn kind(&self) -> GpuKind;
    /// Stable per-boot identifier (PCI bus path). Used to key metrics across
    /// snapshots so the UI can label rows consistently.
    fn id(&self) -> String;
    /// PCIe D-state string as reported by the kernel — "D0" (fully powered,
    /// running), "D3cold" (suspended by PRIME / runpm), etc. `None` when
    /// the driver doesn't expose it.
    fn power_state(&self) -> Option<String>;
    /// Runtime-PM state from `power/runtime_status`. Unlike vendor telemetry,
    /// reading this file does not wake a suspended PCI device.
    fn runtime_status(&self) -> Option<String>;
    /// Whether the GPU's normal vendor driver is bound to this PCI function.
    /// A device captured by `vfio-pci` deliberately reports false.
    fn vendor_driver_bound(&self) -> bool;

    fn freq_mhz(&self) -> Option<i64>;
    fn power_w(&self) -> Option<f32>;
    fn util_pct(&self) -> Option<f32>;
    fn temp_c(&self) -> Option<i64>;
    fn vram_used_mb(&self) -> Option<u64>;
    fn vram_total_mb(&self) -> Option<u64>;
}

fn read_power_state(device_path: &Path) -> Option<String> {
    std::fs::read_to_string(device_path.join("power_state"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn read_runtime_status(device_path: &Path) -> Option<String> {
    std::fs::read_to_string(device_path.join("power/runtime_status"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// A userspace process holding the NVIDIA discrete GPU open (typically
/// through `/dev/nvidia0`, `/dev/nvidia-modeset`, or `/dev/nvidia-uvm`).
/// The presence of any such process is what makes BIOS reject a
/// deactivate-dGPU request or a switch to iGPU-only mode.
///
/// `pgid` groups related workers with their parent — e.g. IntelliJ's
/// `cef_server --type=gpu-process` is grouped under the JCEF browser
/// process, which is grouped under the IDE's launch group. Killing the
/// group leader (`kill -<pgid>`) shuts the whole tree down instead of
/// letting the parent respawn the child we just SIGTERM'd.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DGpuConsumer {
    pub pid: u32,
    pub name: String,
    pub pgid: u32,
    pub leader_name: String,
}

/// Parse `/proc/<pid>/stat` — returns (ppid, pgid, sid). The `comm`
/// field is surrounded by parentheses and can contain spaces, so we
/// split after the last `)` and take positional fields from there.
fn stat_of_pid(pid: u32) -> Option<(u32, u32, u32)> {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = raw.rfind(')')?;
    let after = &raw[rparen + 1..];
    let mut parts = after.split_whitespace();
    let _state = parts.next()?;
    let ppid: u32 = parts.next()?.parse().ok()?;
    let pgid: u32 = parts.next()?.parse().ok()?;
    let sid: u32 = parts.next()?.parse().ok()?;
    Some((ppid, pgid, sid))
}

fn comm_of_pid(pid: u32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Walk up the parent chain until we find the "user-visible root" of
/// this app — the first PID whose parent is a session infrastructure
/// process (init, systemd-user, a shell, a display manager). That
/// process IS the launch of the user's app; its own children (workers,
/// GPU processes, JCEF cef_server chains, …) will die with it when we
/// send SIGTERM. Safer than killing the whole process group because we
/// stop at the app's outer boundary instead of engulfing whatever else
/// happens to share the pgid.
fn user_app_root(pid: u32) -> u32 {
    let mut cur = pid;
    for _ in 0..32 {
        // Depth cap in case of a weird cycle / stale procfs.
        let Some((ppid, _, _)) = stat_of_pid(cur) else {
            return cur;
        };
        if ppid <= 1 {
            return cur;
        }
        let parent_comm = comm_of_pid(ppid);
        // Full names; comm_matches handles the kernel's 15-byte comm
        // truncation (e.g. "gdm-session-worker" -> "gdm-session-wor").
        const SESSION_FRAMES: &[&str] = &[
            "systemd",
            "init",
            "login",
            "sshd",
            "sh",
            "bash",
            "zsh",
            "fish",
            "dash",
            "sddm",
            "gdm",
            "gdm-session-worker",
            "gdm-wayland-session",
            "gdm-x-session",
            "lightdm",
            "kwin_wayland",
            "kwin_x11",
            "plasmashell",
            "mutter",
            "gnome-shell",
            "sway",
            "hyprland",
        ];
        let session_frame = SESSION_FRAMES
            .iter()
            .any(|frame| comm_matches(&parent_comm, frame));
        if session_frame {
            return cur;
        }
        cur = ppid;
    }
    cur
}

/// Process names that we deliberately never touch when clearing dGPU
/// consumers — killing them would either take the whole user session down
/// (compositors, display managers, session bus) or disable the driver's
/// own runtime PM (`nvidia-powerd`). BIOS treats their hold as "the
/// system needs the GPU", which is exactly what we want.
fn comm_matches(name: &str, expected: &str) -> bool {
    const TASK_COMM_VISIBLE_BYTES: usize = 15;
    name == expected
        || (expected.len() > TASK_COMM_VISIBLE_BYTES
            && expected.is_ascii()
            && name == &expected[..TASK_COMM_VISIBLE_BYTES])
}

pub fn is_system_dgpu_holder(name: &str) -> bool {
    [
        // NVIDIA driver's own bookkeeping daemons.
        "nvidia-powerd",
        "nvidia-persistenced",
        // Wayland / X11 compositors and session hosts.
        "kwin_wayland",
        "kwin_x11",
        "kwin",
        "plasmashell",
        "mutter",
        "mutter-x11-frames",
        "gnome-shell",
        "sway",
        "swaybg",
        "hyprland",
        "Xorg",
        "Xwayland",
        "cinnamon",
        "cinnamon-launcher",
        "xfwm4",
        "xfce4-session",
        // Display managers.
        "sddm",
        "sddm-greeter",
        "sddm-helper",
        "gdm",
        "gdm-session-worker",
        "gdm-x-session",
        "gdm-wayland-session",
        "lightdm",
    ]
    .iter()
    .any(|expected| comm_matches(name, expected))
}

fn process_named_is_running(name: &str) -> std::io::Result<bool> {
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        if !entry
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|byte| byte.is_ascii_digit())
        {
            continue;
        }
        match std::fs::read_to_string(entry.path().join("comm")) {
            Ok(comm) if comm.trim() == name => return Ok(true),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

fn system_service_active(unit: &str) -> std::io::Result<bool> {
    match std::process::Command::new("systemctl")
        .args(["is-active", "--quiet", unit])
        .output()
    {
        Ok(output) if output.status.success() => Ok(true),
        Ok(output) if matches!(output.status.code(), Some(3) | Some(4)) => Ok(false),
        Ok(output) => Err(std::io::Error::other(format!(
            "systemctl is-active {unit}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// True when the running compositor process itself was started with the
/// iGPU-pinning environment that Legionix writes. This deliberately reads the
/// compositor's environment instead of `HOME/.config/environment.d`: the
/// daemon runs as root, whose HOME says nothing about the active desktop user.
fn compositor_has_igpu_pin(consumer: &DGpuConsumer) -> bool {
    if !matches!(
        consumer.name.as_str(),
        "kwin_wayland" | "kwin_x11" | "kwin" | "sway" | "hyprland"
    ) {
        return false;
    }
    let Some(expected) = crate::compositor::igpu_drm_path() else {
        return false;
    };
    let expected = expected.to_string_lossy();
    let Ok(raw) = std::fs::read(format!("/proc/{}/environ", consumer.pid)) else {
        return false;
    };
    raw.split(|&b| b == 0).any(|entry| {
        let Ok(entry) = std::str::from_utf8(entry) else {
            return false;
        };
        entry
            .strip_prefix("KWIN_DRM_DEVICES=")
            .or_else(|| entry.strip_prefix("WLR_DRM_DEVICES="))
            .is_some_and(|value| value.split(':').any(|path| path == expected))
    })
}

fn nvidia_drm_device_nodes() -> std::io::Result<std::collections::HashSet<String>> {
    let mut nodes = std::collections::HashSet::new();
    for entry in std::fs::read_dir("/sys/class/drm")? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_node = name
            .strip_prefix("card")
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
            || name.strip_prefix("renderD").is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
            });
        if !is_node {
            continue;
        }
        let device_path = entry.path().join("device");
        let nvidia = match std::fs::read_to_string(device_path.join("vendor")) {
            Ok(value) => value.trim().eq_ignore_ascii_case("0x10de"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !device_path.exists() => {
                false
            }
            Err(error) => return Err(error),
        };
        if nvidia {
            nodes.insert(format!("/dev/dri/{name}"));
        }
    }
    Ok(nodes)
}

/// Enumerate every process with an open fd on NVIDIA's character or DRM
/// nodes. Other users' fds are only visible when
/// this runs as root (i.e. from `legionixd`); called from an unprivileged
/// process it will just miss those PIDs, which the UI can flag.
pub fn dgpu_consumers_checked() -> std::io::Result<Vec<DGpuConsumer>> {
    let mut out = Vec::new();
    let drm_nodes = nvidia_drm_device_nodes()?;
    let entries = std::fs::read_dir("/proc")?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let pid: u32 = match name_str.parse() {
            Ok(v) => v,
            Err(_) => continue,
        };
        let fd_dir = entry.path().join("fd");
        let fds = match std::fs::read_dir(&fd_dir) {
            Ok(f) => f,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        let mut holds = false;
        for fd in fds {
            let fd = match fd {
                Ok(fd) => fd,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let target = match std::fs::read_link(fd.path()) {
                Ok(target) => target,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let target = target.to_string_lossy();
            if target.starts_with("/dev/nvidia") || drm_nodes.contains(target.as_ref()) {
                holds = true;
                break;
            }
        }
        if holds {
            let comm = comm_of_pid(pid);
            let (pgid, leader_name) = stat_of_pid(pid)
                .map(|(_, pgid, _)| (pgid, comm_of_pid(pgid)))
                .unwrap_or((pid, comm.clone()));
            out.push(DGpuConsumer {
                pid,
                name: comm,
                pgid,
                leader_name,
            });
        }
    }
    Ok(out)
}

pub fn dgpu_consumers() -> Vec<DGpuConsumer> {
    dgpu_consumers_checked()
        .inspect_err(|error| log::warn!("incomplete NVIDIA consumer scan: {error}"))
        .unwrap_or_default()
}

/// Return the exact NVIDIA kernel modules currently present in `/proc/modules`.
///
/// This is driver state only. It says nothing about firmware policy, PCI
/// runtime power, display routing, or whether vendor telemetry is available.
fn nvidia_loaded_modules_checked() -> std::io::Result<Vec<String>> {
    let raw = std::fs::read_to_string("/proc/modules")?;
    Ok(["nvidia", "nvidia_modeset", "nvidia_drm", "nvidia_uvm"]
        .into_iter()
        .filter(|module| {
            raw.lines()
                .any(|line| line.starts_with(&format!("{module} ")))
        })
        .map(str::to_string)
        .collect())
}

pub fn nvidia_loaded_modules() -> Vec<String> {
    nvidia_loaded_modules_checked()
        .inspect_err(|error| log::warn!("NVIDIA module read-back unavailable: {error}"))
        .unwrap_or_default()
}

pub fn nvidia_modules_loaded() -> bool {
    !nvidia_loaded_modules().is_empty()
}

fn reload_nvidia_modules(modules: &[String], expected: &[String]) -> String {
    let mut failures = Vec::new();
    for module in modules.iter().rev() {
        let mut command = std::process::Command::new("modprobe");
        command.arg(module);
        if module == "nvidia_drm" {
            command.arg("modeset=1");
        }
        match command.output() {
            Ok(out) if out.status.success() => {}
            Ok(out) => failures.push(format!(
                "modprobe {module}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(error) => failures.push(format!("modprobe {module}: {error}")),
        }
    }
    match nvidia_loaded_modules_checked() {
        Ok(actual) if actual == expected && failures.is_empty() => {
            "restored exact pre-operation module set".to_string()
        }
        Ok(actual) => format!(
            "rollback incomplete: expected=[{}], actual=[{}], errors=[{}]",
            expected.join(", "),
            actual.join(", "),
            failures.join("; ")
        ),
        Err(error) => format!(
            "rollback read-back unavailable: {error}; errors=[{}]",
            failures.join("; ")
        ),
    }
}

fn rollback_newly_loaded_modules(expected: &[String]) -> String {
    let actual = match nvidia_loaded_modules_checked() {
        Ok(actual) => actual,
        Err(error) => return format!("rollback skipped: module read-back unavailable: {error}"),
    };
    if actual == expected {
        return "module set already matches pre-operation state".to_string();
    }
    match nvidia_active_display_connected() {
        Ok(true) => {
            return "rollback refused: newly loaded NVIDIA driver owns an active display"
                .to_string();
        }
        Ok(false) => {}
        Err(error) => {
            return format!("rollback refused: display ownership unavailable: {error}");
        }
    }
    match dgpu_consumers_checked() {
        Ok(consumers) if consumers.is_empty() => {}
        Ok(consumers) => {
            return format!(
                "rollback refused: NVIDIA acquired holders: {}",
                consumers
                    .iter()
                    .map(|consumer| consumer.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        Err(error) => return format!("rollback refused: consumer scan unavailable: {error}"),
    }

    let mut errors = Vec::new();
    for module in ["nvidia_uvm", "nvidia_drm", "nvidia_modeset", "nvidia"] {
        if expected.iter().any(|item| item == module) || !actual.iter().any(|item| item == module) {
            continue;
        }
        match std::process::Command::new("rmmod").arg(module).output() {
            Ok(output) if output.status.success() => {}
            Ok(output) => errors.push(format!(
                "rmmod {module}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Err(error) => errors.push(format!("rmmod {module}: {error}")),
        }
    }
    match nvidia_loaded_modules_checked() {
        Ok(after) if after == expected && errors.is_empty() => {
            "restored exact pre-operation module set".to_string()
        }
        Ok(after) => format!(
            "rollback incomplete: expected=[{}], actual=[{}], errors=[{}]",
            expected.join(", "),
            after.join(", "),
            errors.join("; ")
        ),
        Err(error) => format!(
            "rollback read-back unavailable: {error}; errors=[{}]",
            errors.join("; ")
        ),
    }
}

/// Unload every NVIDIA kernel module in dependency-reverse order so
/// `/dev/nvidia*` disappears entirely and PCIe PM can put the card in
/// D3cold (the deepest PCIe power-saving state).
///
/// Returns Err(...) with a *useful* message when a compositor (kwin,
/// Xorg, ...) still holds the device — that means the session was
/// started with the dGPU as primary, and no amount of user-app kill
/// can free it. The user has to enable iGPU-primary and re-login
/// first. User applications are reported as blockers too: this low-level
/// operation never terminates processes or alters nvidia-powerd service state.
pub fn unload_nvidia_modules() -> std::io::Result<()> {
    log::info!(
        "nvidia unload requested; loaded_before={}",
        nvidia_modules_loaded()
    );
    // This is a hard daemon-side invariant, not merely a disabled GUI
    // switch. If firmware routes the internal panel through the dGPU, rmmod
    // can destroy the active graphical session. Callers can invoke the
    // D-Bus method directly, so enforce it below the UI as well.
    require_safe_display_fallback("NVIDIA module unload")?;
    if nvidia_active_display_connected()? {
        let detail = "NVIDIA drives an enabled connected display; disconnect it before unloading the kernel modules";
        log::warn!("nvidia unload blocked: {detail}");
        return Err(std::io::Error::other(detail));
    }
    if process_named_is_running("nvidia-powerd")? || system_service_active("nvidia-powerd.service")?
    {
        let detail = "nvidia-powerd process or service is active; stop nvidia-powerd.service before unloading modules";
        log::warn!("nvidia unload blocked: {detail}");
        return Err(std::io::Error::other(detail));
    }
    // Pre-flight: if any compositor / DM is holding /dev/nvidia* we're
    // going to fail no matter how many user apps we terminate. Report
    // the actual blocker instead of an opaque "Module in use".
    let consumers = dgpu_consumers_checked()?;
    let compositor_is_pinned = consumers.iter().any(compositor_has_igpu_pin);
    let blockers: Vec<String> = consumers
        .iter()
        .filter(|c| is_system_dgpu_holder(&c.name))
        .map(|c| c.name.clone())
        .collect();
    if !blockers.is_empty() {
        let mut uniq = blockers.clone();
        uniq.sort();
        uniq.dedup();
        let has_powerd = uniq.iter().any(|name| name == "nvidia-powerd");
        let remediation = if uniq.len() == 1 && has_powerd {
            "stop nvidia-powerd.service before retrying; Legionix will not silently alter system service state"
        } else if compositor_is_pinned {
            "the running compositor is already pinned to the iGPU but still has NVIDIA file descriptors — fully log out and back in (or restart the compositor) before retrying"
        } else {
            "enable an iGPU-primary session and log out/in before retrying"
        };
        let detail = format!(
            "compositor / DM still holds the dGPU ({}): {remediation}",
            uniq.join(", ")
        );
        log::warn!("nvidia unload blocked: {detail}");
        return Err(std::io::Error::other(detail));
    }

    let mut app_blockers: Vec<String> = consumers
        .iter()
        .filter(|consumer| !is_system_dgpu_holder(&consumer.name))
        .map(|consumer| consumer.name.clone())
        .collect();
    app_blockers.sort();
    app_blockers.dedup();
    if !app_blockers.is_empty() {
        let detail = format!(
            "applications still use NVIDIA ({}); close them before unloading the kernel modules",
            app_blockers.join(", ")
        );
        log::warn!("nvidia unload blocked: {detail}");
        return Err(std::io::Error::other(detail));
    }

    let before = nvidia_loaded_modules_checked()?;
    let mut removed = Vec::new();
    for m in ["nvidia_uvm", "nvidia_drm", "nvidia_modeset", "nvidia"] {
        if !before.iter().any(|loaded| loaded == m) {
            continue;
        }
        log::info!("nvidia unload: running rmmod {m}");
        let out = match std::process::Command::new("rmmod").arg(m).output() {
            Ok(out) => out,
            Err(error) => {
                let rollback = reload_nvidia_modules(&removed, &before);
                return Err(std::io::Error::other(format!(
                    "failed to run rmmod {m}: {error}; rollback={}",
                    rollback
                )));
            }
        };
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if stderr.contains("Module") && stderr.contains("is not currently loaded") {
                continue;
            }
            let rollback = reload_nvidia_modules(&removed, &before);
            return Err(std::io::Error::other(format!(
                "rmmod {m}: {}; rollback={}",
                stderr.trim(),
                rollback
            )));
        }
        removed.push(m.to_string());
    }
    let remaining = match nvidia_loaded_modules_checked() {
        Ok(remaining) => remaining,
        Err(error) => {
            let rollback = reload_nvidia_modules(&removed, &before);
            return Err(std::io::Error::other(format!(
                "NVIDIA module unload read-back unavailable: {error}; rollback={rollback}"
            )));
        }
    };
    if !remaining.is_empty() {
        let rollback = reload_nvidia_modules(&removed, &before);
        return Err(std::io::Error::other(format!(
            "NVIDIA module unload read-back failed; still loaded: {}; rollback={}",
            remaining.join(", "),
            rollback
        )));
    }
    log::info!("nvidia unload finished; authoritative read-back is empty");
    Ok(())
}

/// Reload NVIDIA kernel modules — `modprobe nvidia_drm modeset=1` pulls
/// `nvidia` + `nvidia_modeset` in via depmod, then we bring in
/// `nvidia_uvm` for CUDA-capable apps.
const NVIDIA_BLACKLIST_PATH: &str = "/etc/modprobe.d/legionix-nvidia-blacklist.conf";

/// Body of the modprobe blacklist file that prevents nvidia + friends
/// from loading at boot. Blacklists every ancillary module so systemd
/// / udev can't pull nvidia_drm in as a dependency of something else.
fn nvidia_blacklist_body() -> &'static str {
    "# legionix — persistent Nvidia disable. Prevents the driver from\n\
     # loading at boot regardless of desktop environment. Delete this\n\
     # file (or flip 'Disable on boot' off in the app) + reboot to\n\
     # bring Nvidia back.\n\
     blacklist nvidia\n\
     blacklist nvidia_drm\n\
     blacklist nvidia_modeset\n\
     blacklist nvidia_uvm\n"
}

/// True when the boot-time blacklist file exists.
pub fn nvidia_boot_blacklisted() -> bool {
    std::path::Path::new(NVIDIA_BLACKLIST_PATH).exists()
}

/// Write / remove the modprobe blacklist. Requires root — daemon
/// invokes via polkit. Takes effect on the next reboot.
pub fn set_nvidia_boot_blacklisted(enabled: bool) -> std::io::Result<()> {
    let path = std::path::Path::new(NVIDIA_BLACKLIST_PATH);
    log::info!(
        "nvidia boot blacklist request={enabled}; path={}",
        path.display()
    );
    if !enabled {
        let result = match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        log::info!(
            "nvidia boot blacklist result={result:?}; enabled_after={}",
            nvidia_boot_blacklisted()
        );
        return result;
    }
    require_safe_display_fallback("NVIDIA boot blacklist")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let result = std::fs::write(path, nvidia_blacklist_body());
    log::info!(
        "nvidia boot blacklist result={result:?}; enabled_after={}",
        nvidia_boot_blacklisted()
    );
    result
}

pub fn load_nvidia_modules() -> std::io::Result<()> {
    let before = nvidia_loaded_modules_checked()?;
    log::info!("nvidia load requested; loaded_before={}", before.join(","));
    for args in [&["nvidia_drm", "modeset=1"][..], &["nvidia_uvm"][..]] {
        log::info!("nvidia load: running modprobe {}", args.join(" "));
        let out = match std::process::Command::new("modprobe").args(args).output() {
            Ok(output) => output,
            Err(error) => {
                let rollback = rollback_newly_loaded_modules(&before);
                return Err(std::io::Error::other(format!(
                    "failed to run modprobe {}: {error}; rollback={rollback}",
                    args.join(" ")
                )));
            }
        };
        if !out.status.success() {
            let rollback = rollback_newly_loaded_modules(&before);
            return Err(std::io::Error::other(format!(
                "modprobe {}: {}; rollback={rollback}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    }
    let loaded = match nvidia_loaded_modules_checked() {
        Ok(loaded) => loaded,
        Err(error) => {
            let rollback = rollback_newly_loaded_modules(&before);
            return Err(std::io::Error::other(format!(
                "NVIDIA module load read-back unavailable: {error}; rollback={rollback}"
            )));
        }
    };
    let missing: Vec<&str> = ["nvidia", "nvidia_modeset", "nvidia_drm", "nvidia_uvm"]
        .into_iter()
        .filter(|module| !loaded.iter().any(|current| current == module))
        .collect();
    if !missing.is_empty() {
        let rollback = rollback_newly_loaded_modules(&before);
        return Err(std::io::Error::other(format!(
            "NVIDIA module load read-back failed; missing: {}; rollback={rollback}",
            missing.join(", "),
        )));
    }
    log::info!("nvidia load finished; loaded_after={}", loaded.join(","));
    Ok(())
}

/// Send SIGTERM to the user-visible "root" ancestor of every non-system dGPU
/// consumer. Dedupes so an IDE with three GPU workers gets signalled once.
///
/// We deliberately do not kill the whole process group because that could
/// engulf unrelated processes sharing it. This operation is exposed only
/// behind an explicit destructive-action confirmation in the GUI.
pub fn kill_dgpu_consumers() -> Vec<u32> {
    let consumers = dgpu_consumers();
    log::info!(
        "dGPU consumer kill requested; discovered={:?}",
        consumers
            .iter()
            .map(|c| format!("{}:{}", c.pid, c.name))
            .collect::<Vec<_>>()
    );
    let mut hit = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for c in consumers
        .into_iter()
        .filter(|c| !is_system_dgpu_holder(&c.name))
    {
        let root_pid = user_app_root(c.pid);
        let root_name = comm_of_pid(root_pid);
        if is_system_dgpu_holder(&root_name) {
            continue;
        }
        if !seen.insert(root_pid) {
            continue;
        }
        let rc = std::process::Command::new("kill")
            .arg(root_pid.to_string())
            .status();
        if matches!(rc, Ok(s) if s.success()) {
            hit.push(root_pid);
        }
    }
    log::info!("dGPU consumer kill complete; signalled={hit:?}");
    hit
}

/// Read `/proc/<pid>/status`, return the process's real UID.
fn uid_of_pid(pid: u32) -> Option<u32> {
    let raw = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

/// Read `/proc/<pid>/cmdline` (NUL-separated argv) into a Vec.
fn cmdline_of_pid(pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    if raw.is_empty() {
        return None;
    }
    Some(
        raw.split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect(),
    )
}

/// Restart every dGPU consumer on the iGPU: SIGTERM the process, wait
/// briefly, then re-launch its original cmdline as the owning user with
/// NVIDIA PRIME env vars stripped so the app boots against Mesa's iGPU
/// path instead of asking the dGPU driver for a context.
///
/// Returns the PIDs of the processes that were successfully signalled;
/// callers report those to the user (even if respawn silently failed —
/// the kill part still shifts pressure off the dGPU).
pub fn restart_dgpu_consumers_on_igpu() -> Vec<u32> {
    let consumers = dgpu_consumers();
    let mut hit = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for c in consumers
        .into_iter()
        .filter(|c| !is_system_dgpu_holder(&c.name))
    {
        let root_pid = user_app_root(c.pid);
        let root_name = comm_of_pid(root_pid);
        if is_system_dgpu_holder(&root_name) {
            continue;
        }
        if !seen.insert(root_pid) {
            continue;
        }
        // Respawn the user-app-root's cmdline (not the GPU worker's) —
        // relaunching the GPU worker alone would leave it an orphan.
        let uid = uid_of_pid(root_pid);
        let argv = cmdline_of_pid(root_pid);

        let killed = std::process::Command::new("kill")
            .arg(root_pid.to_string())
            .status();
        if !matches!(killed, Ok(s) if s.success()) {
            continue;
        }
        hit.push(root_pid);
        std::thread::sleep(std::time::Duration::from_millis(500));

        let Some(argv) = argv else { continue };
        let Some(uid) = uid else { continue };
        // Look up the login name for `runuser` — falls back to plain
        // `id -nu <uid>`; if that fails too we skip the respawn (the
        // kill still happened, which achieves the dGPU-release goal).
        let username = std::process::Command::new("id")
            .args(["-nu", &uid.to_string()])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());
        let Some(username) = username else { continue };

        // `runuser -u <name> -- setsid <argv…>` drops root and detaches
        // the child from our session. Strip PRIME env so the relaunched
        // process uses iGPU by default; strip DISPLAY only if the app
        // is a graphical one that would try to talk to a session bus
        // we don't have — usually the reader-app inherits enough env
        // from the systemd user session it's still bound to.
        let mut cmd = std::process::Command::new("runuser");
        cmd.args(["-u", &username, "--", "setsid"]);
        cmd.args(&argv);
        cmd.env_remove("__NV_PRIME_RENDER_OFFLOAD");
        cmd.env_remove("__VK_LAYER_NV_optimus");
        cmd.env_remove("__GLX_VENDOR_LIBRARY_NAME");
        cmd.env_remove("VK_ICD_FILENAMES");
        if let Err(e) = cmd.spawn() {
            log::warn!("dgpu restart: respawn of pid {root_pid} ({root_name}) failed: {e}");
        }
    }
    hit
}

/// AMD GPU backed by the `amdgpu-sysfs` crate. Covers Ryzen iGPUs and the
/// Radeon dGPUs shipped in some Legion configurations.
pub struct AmdGpu {
    handle: GpuHandle,
    device_path: PathBuf,
}

impl AmdGpu {
    fn new(device_path: PathBuf) -> Option<Self> {
        match GpuHandle::new_from_path(device_path.clone()) {
            Ok(handle) => Some(Self {
                handle,
                device_path,
            }),
            Err(e) => {
                log::debug!("amdgpu-sysfs: init {device_path:?} failed: {e}");
                None
            }
        }
    }

    /// First hwmon subdir under `device/hwmon/`.
    fn hwmon(&self) -> Option<PathBuf> {
        std::fs::read_dir(self.device_path.join("hwmon"))
            .ok()?
            .flatten()
            .next()
            .map(|e| e.path())
    }

    fn hwmon_i64(&self, file: &str) -> Option<i64> {
        let path = self.hwmon()?.join(file);
        let s = std::fs::read_to_string(&path).ok()?;
        s.trim().parse().ok()
    }

    fn gpu_metrics_format_revision(&self) -> Option<u8> {
        // Header per kgd_pp_interface.h: u16 structure_size,
        // u8 format_revision, u8 content_revision.
        let bytes = std::fs::read(self.device_path.join("gpu_metrics")).ok()?;
        bytes.get(2).copied()
    }
}

impl GpuTelemetry for AmdGpu {
    fn vendor(&self) -> &'static str {
        "AMD"
    }

    fn model(&self) -> Option<String> {
        // `product_name` is only present on some cards; fall back to reading
        // pp_dpm_pcie for a "Vega/Navi X" style fingerprint later if needed.
        let s = std::fs::read_to_string(self.device_path.join("product_name")).ok()?;
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    fn kind(&self) -> GpuKind {
        // Documented amdgpu ABI (kgd_pp_interface.h): the gpu_metrics header
        // format_revision is 1 on discrete ASICs and 2/3 on APUs. UMA carve
        // size is a BIOS knob, so VRAM size alone cannot prove either kind.
        match self.gpu_metrics_format_revision() {
            Some(1) => return GpuKind::Discrete,
            Some(2 | 3) => return GpuKind::Integrated,
            _ => {}
        }
        // ponytail: VRAM fallback for cards without gpu_metrics; misreads
        // UMA carves > 2 GiB — extend the revision table if such a chassis
        // shows up instead of tuning this threshold.
        match self.vram_total_mb() {
            Some(mb) if mb <= 2048 => GpuKind::Integrated,
            Some(_) => GpuKind::Discrete,
            None => GpuKind::Unknown,
        }
    }

    fn id(&self) -> String {
        // Resolve symlink to get the PCI address (e.g. .../0000:04:00.0).
        std::fs::canonicalize(&self.device_path)
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| self.device_path.to_string_lossy().into_owned())
    }

    fn freq_mhz(&self) -> Option<i64> {
        // amdgpu-sysfs's hw_mon exposes freq1_input via hwmon (Hz).
        self.hwmon_i64("freq1_input").map(|hz| hz / 1_000_000)
    }

    fn power_w(&self) -> Option<f32> {
        // power1_average is in microwatts.
        self.hwmon_i64("power1_average")
            .map(|uw| uw as f32 / 1_000_000.0)
    }

    fn util_pct(&self) -> Option<f32> {
        match self.handle.get_busy_percent() {
            Ok(v) => Some(v as f32),
            Err(e) => {
                log::debug!("amdgpu-sysfs: busy_percent {:?}: {e}", self.device_path);
                None
            }
        }
    }

    fn temp_c(&self) -> Option<i64> {
        // temp1_input is in millidegrees C.
        self.hwmon_i64("temp1_input").map(|v| v / 1000)
    }

    fn vram_used_mb(&self) -> Option<u64> {
        self.handle.get_used_vram().ok().map(|b| b / 1024 / 1024)
    }

    fn vram_total_mb(&self) -> Option<u64> {
        self.handle.get_total_vram().ok().map(|b| b / 1024 / 1024)
    }

    fn power_state(&self) -> Option<String> {
        read_power_state(&self.device_path)
    }
    fn runtime_status(&self) -> Option<String> {
        read_runtime_status(&self.device_path)
    }
    fn vendor_driver_bound(&self) -> bool {
        true
    }
}

/// NVIDIA GPU with non-waking identity/runtime fields from sysfs and optional
/// vendor metrics from `nvidia-smi`. The vendor query is opt-in because it can
/// wake an Optimus dGPU or extend its active residency.
pub struct NvidiaGpu {
    pci_id: String,
    device_path: PathBuf,
    model: Option<String>,
    power_state: Option<String>,
    runtime_status: Option<String>,
    temp_c: Option<i64>,
    util_pct: Option<f32>,
    power_w: Option<f32>,
    freq_mhz: Option<i64>,
    vram_used_mb: Option<u64>,
    vram_total_mb: Option<u64>,
}

impl NvidiaGpu {
    fn new(device_path: PathBuf, query_metrics: bool) -> Option<Self> {
        let pci_id = std::fs::canonicalize(&device_path)
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))?;
        let power_state = read_power_state(&device_path);
        let runtime_status = read_runtime_status(&device_path);
        let mut gpu = Self {
            pci_id: pci_id.clone(),
            device_path,
            model: None,
            power_state: power_state.clone(),
            runtime_status,
            temp_c: None,
            util_pct: None,
            power_w: None,
            freq_mhz: None,
            vram_used_mb: None,
            vram_total_mb: None,
        };
        // If the dGPU is asleep (power_state != D0), skip nvidia-smi — it
        // would wake the card to answer, defeating Auto/iGPU-only power
        // savings. Report the card's presence but leave metrics as None.
        if !query_metrics || power_state.as_deref() != Some("D0") {
            log::debug!(
                "nvidia gpu {pci_id} power_state={power_state:?}, query_metrics={query_metrics}; skipping nvidia-smi"
            );
            return Some(gpu);
        }
        let out = match std::process::Command::new("nvidia-smi")
            .args([
                "-i",
                &pci_id,
                "--query-gpu=name,temperature.gpu,utilization.gpu,power.draw,clocks.gr,memory.used,memory.total",
                "--format=csv,noheader,nounits",
            ])
            .output()
        {
            Ok(o) if o.status.success() => o.stdout,
            Ok(o) => {
                log::debug!(
                    "nvidia-smi non-zero on {pci_id}: {}",
                    String::from_utf8_lossy(&o.stderr)
                );
                return Some(gpu);
            }
            Err(e) => {
                log::debug!("nvidia-smi spawn failed: {e}");
                return Some(gpu);
            }
        };
        let line = String::from_utf8_lossy(&out).trim().to_string();
        let cols: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if cols.len() < 7 {
            log::debug!("nvidia-smi short output: {line:?}");
            return Some(gpu);
        }
        let parse_f32 = |s: &str| s.parse::<f32>().ok();
        gpu.model = Some(cols[0].to_string());
        gpu.temp_c = cols[1].parse().ok();
        gpu.util_pct = parse_f32(cols[2]);
        gpu.power_w = parse_f32(cols[3]);
        gpu.freq_mhz = cols[4].parse().ok();
        gpu.vram_used_mb = cols[5].parse().ok();
        gpu.vram_total_mb = cols[6].parse().ok();
        Some(gpu)
    }
}

impl GpuTelemetry for NvidiaGpu {
    fn vendor(&self) -> &'static str {
        "NVIDIA"
    }
    fn model(&self) -> Option<String> {
        self.model.clone()
    }
    fn kind(&self) -> GpuKind {
        // Any NVIDIA GPU on a laptop chassis is a discrete Optimus card —
        // there's no NVIDIA iGPU in this class of hardware.
        GpuKind::Discrete
    }
    fn id(&self) -> String {
        self.pci_id.clone()
    }
    fn freq_mhz(&self) -> Option<i64> {
        self.freq_mhz
    }
    fn power_w(&self) -> Option<f32> {
        self.power_w
    }
    fn util_pct(&self) -> Option<f32> {
        self.util_pct
    }
    fn temp_c(&self) -> Option<i64> {
        self.temp_c
    }
    fn vram_used_mb(&self) -> Option<u64> {
        self.vram_used_mb
    }
    fn vram_total_mb(&self) -> Option<u64> {
        self.vram_total_mb
    }
    fn power_state(&self) -> Option<String> {
        self.power_state.clone()
    }
    fn runtime_status(&self) -> Option<String> {
        self.runtime_status.clone()
    }
    fn vendor_driver_bound(&self) -> bool {
        self.device_path.join("driver").exists()
    }
}

/// Generic DRM GPU — for any driver we don't have a vendor-specific impl
/// for (Intel `i915`/`xe`, VMware `vmwgfx`, virtio-gpu on VMs, etc). Reads
/// whatever the driver exposes through standard hwmon: temp, power, and
/// (best-effort) VRAM. Freq and util are usually driver-specific, so we
/// leave them None rather than guess.
pub struct GenericGpu {
    device_path: PathBuf,
    driver: String,
    vendor_id: Option<u16>,
}

impl GenericGpu {
    fn new(device_path: PathBuf, driver: String) -> Option<Self> {
        let vendor_id = std::fs::read_to_string(device_path.join("vendor"))
            .ok()
            .and_then(|s| {
                let s = s.trim().trim_start_matches("0x");
                u16::from_str_radix(s, 16).ok()
            });
        Some(Self {
            device_path,
            driver,
            vendor_id,
        })
    }

    fn hwmon(&self) -> Option<PathBuf> {
        std::fs::read_dir(self.device_path.join("hwmon"))
            .ok()?
            .flatten()
            .next()
            .map(|e| e.path())
    }

    fn hwmon_i64(&self, file: &str) -> Option<i64> {
        let path = self.hwmon()?.join(file);
        let s = std::fs::read_to_string(&path).ok()?;
        s.trim().parse().ok()
    }
}

impl GpuTelemetry for GenericGpu {
    fn vendor(&self) -> &'static str {
        // Map the PCI vendor id → human vendor label. The full IANA list
        // is huge; we recognise the three vendors that ship laptop GPUs.
        match self.vendor_id {
            Some(0x8086) => "Intel",
            Some(0x10de) => "NVIDIA",
            Some(0x1002) => "AMD",
            _ => "GPU",
        }
    }
    fn model(&self) -> Option<String> {
        // Some drivers publish product_name in device/; fall back to the
        // driver name so the card at least has an identifier in the UI.
        std::fs::read_to_string(self.device_path.join("product_name"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| Some(self.driver.clone()))
    }
    fn kind(&self) -> GpuKind {
        // Intel iGPU on 8086 is always integrated; anything else without
        // a VRAM hint we can't tell apart, so mark Unknown.
        match self.vendor_id {
            Some(0x8086) => GpuKind::Integrated,
            _ => GpuKind::Unknown,
        }
    }
    fn id(&self) -> String {
        std::fs::canonicalize(&self.device_path)
            .ok()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| self.device_path.to_string_lossy().into_owned())
    }
    fn power_state(&self) -> Option<String> {
        read_power_state(&self.device_path)
    }
    fn runtime_status(&self) -> Option<String> {
        read_runtime_status(&self.device_path)
    }
    fn vendor_driver_bound(&self) -> bool {
        self.device_path.join("driver").exists()
    }
    fn freq_mhz(&self) -> Option<i64> {
        None
    }
    fn power_w(&self) -> Option<f32> {
        self.hwmon_i64("power1_average")
            .map(|uw| uw as f32 / 1_000_000.0)
    }
    fn util_pct(&self) -> Option<f32> {
        None
    }
    fn temp_c(&self) -> Option<i64> {
        self.hwmon_i64("temp1_input").map(|v| v / 1000)
    }
    fn vram_used_mb(&self) -> Option<u64> {
        None
    }
    fn vram_total_mb(&self) -> Option<u64> {
        None
    }
}

/// Enumerate every GPU present. Vendor-specific implementations sit behind
/// the `GpuTelemetry` trait so callers don't branch on hardware — the
/// consumer just iterates the returned `Vec`.
///
/// After the DRM walk we also sweep `/sys/bus/pci/devices/` for Nvidia
/// cards not bound to a driver — happens when firmware puts dGPU into
/// iGPU-only mode or when the user unloaded modules. The card is still
/// physically on the PCI bus; a stub `SuspendedNvidiaGpu` surfaces it
/// as a "Suspended" entry so the widget doesn't blink out of existence.
pub fn discover() -> Vec<Box<dyn GpuTelemetry>> {
    discover_with_nvidia_metrics(false)
}

/// Enumerate GPUs and optionally collect NVIDIA vendor metrics.
///
/// `nvidia-smi` is not a passive sensor: on Optimus laptops it can wake the
/// dGPU and extend its active residency. Callers must opt in only when a real
/// workload already holds the device and firmware is not requesting
/// iGPU-only operation.
pub fn discover_with_nvidia_metrics(query_nvidia_metrics: bool) -> Vec<Box<dyn GpuTelemetry>> {
    let mut out: Vec<Box<dyn GpuTelemetry>> = Vec::new();
    let mut seen_pci = std::collections::HashSet::new();
    let entries = match std::fs::read_dir("/sys/class/drm") {
        Ok(e) => e,
        Err(e) => {
            log::warn!("gpu-bridge: read /sys/class/drm failed: {e}");
            return out;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let dev = entry.path().join("device");
        if let Ok(canon) = std::fs::canonicalize(&dev)
            && let Some(pci) = canon.file_name().and_then(|s| s.to_str())
        {
            seen_pci.insert(pci.to_string());
        }
        let driver = driver_of(&dev);
        match driver.as_deref() {
            Some("amdgpu") => {
                if let Some(gpu) = AmdGpu::new(dev) {
                    out.push(Box::new(gpu));
                }
            }
            Some("nvidia") => {
                if let Some(gpu) = NvidiaGpu::new(dev, query_nvidia_metrics) {
                    out.push(Box::new(gpu));
                }
            }
            // Any other driver (i915, xe, vmwgfx, virtio-gpu, …) falls
            // through to the generic hwmon reader. We publish temp/power
            // when the driver exposes them; freq/util/vram stay `None`
            // because they're vendor-specific.
            Some(other) => {
                if let Some(gpu) = GenericGpu::new(dev, other.to_string()) {
                    out.push(Box::new(gpu));
                }
            }
            None => log::debug!("gpu-bridge: skipping {name}: no driver bound"),
        }
    }

    // PCI-only fallback for Nvidia — device is still on the PCIe bus
    // but no DRM card was bound (firmware iGPU-only mode, modules
    // unloaded, or a manual PCI unbind). We add a stub so the widget
    // keeps showing the card with its power_state instead of blinking
    // out entirely.
    if let Ok(pci_entries) = std::fs::read_dir("/sys/bus/pci/devices") {
        for entry in pci_entries.flatten() {
            let pci_id = entry.file_name().to_string_lossy().into_owned();
            if seen_pci.contains(&pci_id) {
                continue;
            }
            let device_path = entry.path();
            let vendor = std::fs::read_to_string(device_path.join("vendor"))
                .ok()
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if vendor != "0x10de" {
                continue;
            }
            // 0x030000 = VGA controller, 0x030200 = 3D controller.
            // Filters out the Nvidia HDA audio function that shares
            // the PCIe endpoint.
            let class = std::fs::read_to_string(device_path.join("class"))
                .ok()
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            if !class.starts_with("0x0300") && !class.starts_with("0x0302") {
                continue;
            }
            out.push(Box::new(SuspendedNvidiaGpu {
                pci_id,
                device_path,
            }));
        }
    }
    out
}

/// Stub `GpuTelemetry` for an NVIDIA PCI device that is not bound to a driver.
/// The device may still be D0; runtime/D-state reports the actual power state.
pub struct SuspendedNvidiaGpu {
    pci_id: String,
    device_path: PathBuf,
}

impl GpuTelemetry for SuspendedNvidiaGpu {
    fn vendor(&self) -> &'static str {
        "NVIDIA"
    }
    fn model(&self) -> Option<String> {
        let info = format!("/proc/driver/nvidia/gpus/{}/information", self.pci_id);
        if let Ok(raw) = std::fs::read_to_string(info) {
            for line in raw.lines() {
                if let Some(rest) = line.strip_prefix("Model:") {
                    return Some(rest.trim().to_string());
                }
            }
        }
        None
    }
    fn kind(&self) -> GpuKind {
        GpuKind::Discrete
    }
    fn id(&self) -> String {
        self.pci_id.clone()
    }
    fn power_state(&self) -> Option<String> {
        read_power_state(&self.device_path)
    }
    fn runtime_status(&self) -> Option<String> {
        read_runtime_status(&self.device_path)
    }
    fn vendor_driver_bound(&self) -> bool {
        false
    }
    fn freq_mhz(&self) -> Option<i64> {
        None
    }
    fn power_w(&self) -> Option<f32> {
        None
    }
    fn util_pct(&self) -> Option<f32> {
        None
    }
    fn temp_c(&self) -> Option<i64> {
        None
    }
    fn vram_used_mb(&self) -> Option<u64> {
        None
    }
    fn vram_total_mb(&self) -> Option<u64> {
        None
    }
}

fn driver_of(dev: &Path) -> Option<String> {
    std::fs::read_link(dev.join("driver"))
        .ok()?
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
}

#[cfg(test)]
mod safety_tests {
    use super::{
        fallback_topology_is_safe, is_system_dgpu_holder, nvidia_display_function,
        required_nvidia_modules_loaded, switchable_display_function,
    };

    #[test]
    fn fallback_topology_requires_driver_boot_vga_and_internal_panel() {
        assert!(fallback_topology_is_safe("amdgpu", true, true));
        assert!(fallback_topology_is_safe("i915", true, true));
        assert!(!fallback_topology_is_safe("nvidia", true, true));
        assert!(!fallback_topology_is_safe("amdgpu", false, true));
        assert!(!fallback_topology_is_safe("amdgpu", true, false));
    }

    #[test]
    fn system_holder_matching_accepts_kernel_truncated_comm_names() {
        assert!(is_system_dgpu_holder("nvidia-persiste"));
        assert!(is_system_dgpu_holder("mutter-x11-fram"));
        assert!(is_system_dgpu_holder("gdm-session-wor"));
        assert!(is_system_dgpu_holder("gdm-wayland-ses"));
        assert!(is_system_dgpu_holder("cinnamon-launch"));
        assert!(!is_system_dgpu_holder("blender"));
    }

    #[test]
    fn nvidia_preflight_requires_display_class_and_driver_modules() {
        assert!(nvidia_display_function(0x030000, 0x10de));
        assert!(nvidia_display_function(0x030200, 0x10de));
        assert!(!nvidia_display_function(0x040300, 0x10de));
        assert!(!nvidia_display_function(0x030000, 0x1002));

        let complete = vec![
            "nvidia".to_string(),
            "nvidia_modeset".to_string(),
            "nvidia_drm".to_string(),
        ];
        assert!(required_nvidia_modules_loaded(&complete));
        assert!(!required_nvidia_modules_loaded(&complete[..2]));

        assert!(switchable_display_function(0x030000, 0x1002, "amdgpu"));
        assert!(switchable_display_function(0x030200, 0x8086, "xe"));
        assert!(!switchable_display_function(0x040300, 0x1002, "amdgpu"));
        assert!(!switchable_display_function(0x030000, 0x1002, "vfio-pci"));
    }
}
