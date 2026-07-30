//! Processes holding the discrete GPU open.
//!
//! Read-only: the product reports who holds the device and never signals
//! anyone. Freeing it is the user's decision, taken in their own apps.

/// A userspace process holding the discrete GPU open, typically through
/// `/dev/nvidia0`, `/dev/nvidia-modeset` or `/dev/nvidia-uvm`.
///
/// `pgid` groups related workers with their parent — an IDE's
/// `cef_server --type=gpu-process` is grouped under the browser process, which
/// is grouped under the IDE's launch group. Signalling the group leader shuts
/// the tree down instead of letting the parent respawn the child.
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

/// Process names that we deliberately never touch when clearing dGPU
/// consumers — killing them would either take the whole user session down
/// (compositors, display managers, session bus) or disable the driver's
/// own runtime PM (`nvidia-powerd`). BIOS treats their hold as "the
/// system needs the GPU", which is exactly what we want.
fn comm_matches(name: &str, expected: &str) -> bool {
    // The kernel truncates comm to 15 visible bytes, and real binaries differ
    // in case from any table we write by hand (`Hyprland`, `Xorg`). Both
    // mistakes used to make a session component look like an ordinary app.
    const TASK_COMM_VISIBLE_BYTES: usize = 15;
    let name = name.trim();
    name.eq_ignore_ascii_case(expected)
        || (expected.len() > TASK_COMM_VISIBLE_BYTES
            && expected.is_ascii()
            && name.eq_ignore_ascii_case(&expected[..TASK_COMM_VISIBLE_BYTES]))
}

/// Session and system components that must never be signalled to free the
/// discrete GPU: killing them takes the whole session, the seat, or the
/// driver's own power management with it. Only a logout or a reboot releases
/// their hold, which the caller reports instead of acting on.
pub fn is_system_dgpu_holder(name: &str) -> bool {
    [
        // Seat, session and login management. logind and seatd hand DRM
        // devices to the compositor, so they can legitimately hold a node.
        "systemd-logind",
        "seatd",
        "elogind",
        "greetd",
        // NVIDIA's own bookkeeping daemons.
        "nvidia-powerd",
        "nvidia-persistenced",
        // Wayland and X11 compositors and session hosts.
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
        // Session services that render or route buffers for everyone else.
        "xdg-desktop-portal",
        "xdg-desktop-portal-wlr",
        "xdg-desktop-portal-gnome",
        "xdg-desktop-portal-kde",
        "xdg-desktop-portal-hyprland",
        "pipewire",
        "wireplumber",
        // Display managers.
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
