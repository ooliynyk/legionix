# 03 — Nvidia dGPU lifecycle on Linux

The single most complex feature in legionix. Getting a discrete Nvidia
GPU to fully power down while leaving a functional iGPU-only session is
a multi-layer coordination problem across firmware, kernel driver,
compositor, and userspace consumers.

## The layers you must think about

```
+-----------------------------------------------------------+
| firmware policy + independently discovered display route   |
|   WMI policy: 0=Hybrid  1=iGPU-only  2=Auto                |
|   82Y5/MACN38WW BIOS route: Switchable / Discrete          |
+-----------------------------------------------------------+
| /etc/modprobe.d/legionix-nvidia-blacklist.conf             |
|   "Disable on boot" — persistent, works even under Mutter  |
+-----------------------------------------------------------+
| lsmod: nvidia_drm, nvidia_modeset, nvidia_uvm, nvidia      |
|   Runtime unload (rmmod) reverses dependency order         |
+-----------------------------------------------------------+
| /dev/nvidia0, /dev/nvidiactl, /dev/nvidia-uvm              |
|   As long as ANY fd holds these open, rmmod fails EBUSY    |
+-----------------------------------------------------------+
| Consumer processes (browsers, compositors, media players)  |
|   Discovered by walking /proc/*/fd/*                       |
+-----------------------------------------------------------+
| Session compositor (kwin_wayland/mutter/wlroots/Xorg)      |
|   Some hold /dev/nvidia* even when displaying on iGPU      |
+-----------------------------------------------------------+
```

There is no iGPU-primary pinning layer any more: the product does not route
displays (see doc 04). Firmware's `boot_vga` is what every compositor uses.

You need coordinated action across ALL of these to actually turn the
card off. Skip any layer and dGPU stays powered (silently — no error,
just a full-power card).

## Firmware GPU mode

The bridge composes independent firmware providers. Raw WMI policy is read
diagnostically from `gpu_mode`; the exact BIOS next-boot route, where
supported, is read from `bios_graphics_mode`. User-facing mutation goes
through HAL's composed GPU-mode transaction rather than assuming one sysfs
node represents every provider. Values:

- **0 = Hybrid** (default from factory). Both GPUs exposed. Nvidia
  driver can bind. This is normal daily-driver mode.
- **1 = iGPU-only.** Firmware unbinds the Nvidia PCI device on next
  boot. Card sits at `D3cold` — physically powered off.
- **2 = Auto.** Firmware decides. Unclear semantics on our machine; we
  don't recommend it in the UI.
- **3 = dGPU-only / Lenovo Hybrid Off.** This is never GameZone iGPU-policy
  value `3`. Some toolkit/provider abstractions represent it as the canonical
  WMI pair `(IGPUMode=0,GSync=1)`, but that pair is not universal physical
  route proof. On the audited 82Y5/MACN38WW, Windows/Vantage instead changed
  BIOS `Setup` → `Graphics Device` at payload offset `0x258` from raw `4`
  (Switchable) to raw `1` (Discrete), while WMI policy stayed `0` and
  GameZone support methods 40 and 63 returned zero. The bridge therefore
  composes mode 3 from the separately gated BIOS route on this machine.

**Applied vs pending.** Every provider changed by the composed transaction
must read back before Legionix reports success. `gpu_mode_status` is a legacy
diagnostic bit and can remain false after a valid transition; it is never the
apply verdict. Provider read-back is configured firmware state, not proof that
live DRM routing changed. The GUI always reports that a reboot is required
after confirmation.
In the observed Discrete boot, NVIDIA became `boot_vga=1` and owned eDP plus
HDMI; AMD remained bound but had no connected output. The unresolved
`AMD_PBS_SETUP` payload offset 5 changed too, but must never be written.

## Runtime Nvidia driver unload

Order MATTERS. Reverse of load dependency:

```
rmmod nvidia_uvm         # userspace CUDA
rmmod nvidia_drm         # DRM subsystem binding
rmmod nvidia_modeset     # mode-setting layer
rmmod nvidia             # base module
```

Do not swap. `rmmod nvidia` first fails with `-EBUSY` because the other
three still depend on it.

The unload succeeds only if:

- No process holds `/dev/nvidia*` open (see consumer walker).
- No process holds the NVIDIA `/dev/dri/card*` or `renderD*` node.
- No enabled connected DRM output belongs to NVIDIA. An active external
  display is a hard blocker even when the internal panel is safely on iGPU.
- Compositor is not actively rendering with EGL/Vulkan on Nvidia
  (Mutter with `__NV_PRIME_RENDER_OFFLOAD=1` is a common blocker even
  when the visible display is on iGPU).

The domain decides whether unload is possible and publishes the verdict as
`driver_removal_block`, so the daemon's refusal and the button's disabled state
come from one function (`core::gpu::service::driver_removal_block`). It refuses
when the panel has no integrated owner, when the binding could not be read, when
the discrete GPU may drive a connected output — an unreadable `enabled`
attribute counts as lit — or when any holder remains, the compositor included.
The normal Graphics snapshot never signals a holder. An explicit **View dGPU
holders** dialog asks the daemon for a caller-scoped detailed inventory and
separates eligible user applications from protected system/session holders. On
an explicit confirmation, the daemon may make one graceful close request only
for a freshly verified eligible user-app root; it never terminates anything as
a side effect of telemetry, unload preflight, or firmware actions.
If a later `rmmod` fails after an earlier dependency was removed, HAL reloads
exactly the removed modules with their original parameters (`nvidia_drm` comes
back with `modeset=1`) and verifies by set comparison, reporting any incomplete
rollback.

After successful unload:

- `/dev/nvidia*` files disappear.
- PCI device sits at `D3hot` initially. `powertop`/`pm-runtime` will
  eventually walk it to `D3cold` (a minute or so, sometimes never
  without help).
- `/proc/driver/nvidia/version` still exists as long as `nvidia.ko` is
  resident in some corner (rare, but seen — reboot needed to fully
  clear).

## Persistent boot blacklist

`/etc/modprobe.d/legionix-nvidia-blacklist.conf`:

```
blacklist nvidia
blacklist nvidia_drm
blacklist nvidia_modeset
blacklist nvidia_uvm
```

Written / removed by `legionixd` (root, polkit-gated). This is
**orthogonal** to runtime unload:

- **Runtime unload** — this session only, until next reboot.
- **Blacklist** — persistent, works even on Wayland GNOME where Mutter
  refuses to let us runtime-unload.

The UI presents these as separate actions: a runtime load/unload button and a
persistent startup switch.

**Wayland GNOME limitation.** Mutter holds `/dev/nvidia*` open even when
displaying on iGPU. Runtime rmmod always fails on GNOME Wayland. The
only escape is blacklist + reboot (Mutter never touches Nvidia because
the module isn't loaded). Runtime toggle is grayed out on GNOME
Wayland; blacklist stays available.

## `deactivate_dgpu` firmware method

A specific WMI feature (bridge sysfs `deactivate_dgpu`) that asks
firmware to gate the card off *without* changing the persistent
`gpu_mode`. Effect: card goes to `D3cold` this session, next boot
restores whatever `gpu_mode` says.

The endpoint exposes no authoritative synchronous completion result. A
successful write means the request was delivered, not that the card reached
D3cold. There is one action — ask firmware — gated only by our own rule that the
internal panel must have an integrated owner; firmware refuses on its own while
anything holds the card. On the audited 82Y5 the capability is not even
advertised (`deactivation_supported: false`), so the control is hidden there.

## dGPU consumer discovery

Walk `/proc/*/fd/*` looking for symlinks to `/dev/nvidia*`. For each
matching PID:

1. Read `/proc/PID/stat` to get `ppid`, `pgid`, `state`.
2. Read `/proc/PID/comm` for a friendly name.
3. Filter out **essential holders** — compositor, display manager,
   Wayland server. Killing these would log the user out.
4. Walk up the parent chain (`ppid` recursion) to find the **user app
   root** — the top-level process launched from a `.desktop` file or
   shell, distinguished by parent being a session frame (`systemd`,
   `dbus-daemon`, or user shell).

Why walk to app root instead of killing the exact GPU-holder PID:
Chromium's GPU worker is a subprocess of the browser main process.
Killing the worker just makes the main process spawn a new one that
grabs `/dev/nvidia*` again. Killing the browser main process actually
frees the fd.

Why not use PGID (process group)? Because sessions often share a PGID
across unrelated apps (all children of a shell). Killing by PGID took
out siblings.

## Consumer close — one SIGTERM through pidfd

The detailed holder dialog is deliberately an explicit, separately authorized
operation. Before delivering a signal, legionixd takes the mutation lock,
rescans the holder tree, and requires every client-supplied selector to still
match its boot ID, PID, `/proc` start-time ticks, and UID. It also
rejects the caller itself or an ancestor, protected/session/system roots,
foreign or root-owned processes, incomplete scans, and ambiguous parent
chains.
Eligibility is positive rather than name-based: the root must also be under
the caller's exact `user.slice/user-UID.slice/user@UID.service/app.slice`
hierarchy. Session, init, manager and background scopes remain read-only even
when their process name is unfamiliar.

The protected tab normally exposes only a coarse holder name and its
protection reason. The sole diagnostic exception is a positively proved
same-UID session/system holder: it may show the group PID and holder PID/name
pairs. It still never exposes an identity, process start time, executable,
cgroup, open node or command line that the root daemon could read despite
procfs privacy restrictions, and it cannot be closed from Legionix.

For the remaining exact user-app root, the daemon opens a pidfd and sends one
`SIGTERM` (15) through that pidfd. There is no process-group signal, wait-loop,
`SIGKILL` escalation, driver unload, or automatic retry. A successful response
means only that the graceful-close request was delivered; the fresh inventory
may still show the app until it releases all dGPU nodes. Commands may be copied
from the dialog for inspection, but Legionix never relaunches an app on iGPU:
restarting would lose unsaved state and cannot faithfully reconstruct the
original desktop/session environment.

## SuspendedNvidiaGpu — PCI fallback discovery

When Nvidia driver is unloaded or firmware is in iGPU-only mode, the
DRM device disappears from `/dev/dri/`. The GUI's GPU widget would then
have nothing to render — user thinks the card vanished.

Fix: after the normal DRM walk in `discover()`, sweep
`/sys/bus/pci/devices/` for any Nvidia (`vendor=0x10de`) VGA/3D device
that isn't listed. Stub in a `SuspendedNvidiaGpu` with:

- Model label from `/proc/driver/nvidia/version` if still resident,
  otherwise `"Nvidia GPU (suspended)"`.
- PCI address.
- Power state from `/sys/bus/pci/devices/<addr>/power_state` (usually
  `D3cold` or `D3hot`).
- Temperature: unavailable.
- RPM: unavailable.

Widget renders with "Suspended" status label — user sees the card
exists and is off, not "the card vanished".

## Runtime state is not firmware policy

Keep these facts separate in snapshots and UI:

- `gpu_working_mode=1` is the firmware's iGPU-only policy;
- a bound NVIDIA driver means the PCI function is usable by the kernel;
- `power/runtime_status` and PCI `power_state` describe current runtime PM;
- consumers/connectors explain why it remains active;
- vendor metrics are optional observations, never availability evidence.

On the reference machine the firmware can read back policy `1` while NVIDIA
is still driver-bound, owns an external display and remains `D0/active` in the
current session. The UI must say so directly rather than alternating between
"Unavailable" and "Active" based on whether one metrics query succeeded.

`nvidia-smi` is intrusive on Optimus: it can wake a suspended dGPU or extend
its D0 residency. Periodic snapshots therefore query it only when a real
workload or active NVIDIA display already exists, and never while firmware
policy is iGPU-only. An existing `nvidia-smi` monitor is itself an intrusive
observer, not evidence authorizing Legionix to launch a second vendor query.
Binding, runtime status and D-state come from non-waking sysfs reads.

## Foot-gun gate

Some Nvidia-only laptops don't have an iGPU at all (rare, but happens
in dev machines / eGPU setups). Turning off the discrete GPU there
would leave the system with no display device — pure paperweight.

`snap.has_igpu` = `snap.gpus.iter().any(|g| g.kind == "Integrated")`.
That `GpuKind` value is presentation only and is not allowed to authorize
hardware writes. AMD kind now decodes the documented `gpu_metrics` header
(kgd_pp_interface.h: format_revision 1 = discrete ASIC, 2/3 = APU) first;
the VRAM-size heuristic remains only as a fallback for cards without
`gpu_metrics`, because UMA carve size is a BIOS knob (a >2 GiB carve made a
Phoenix APU read as Discrete). Before deactivation, NVIDIA module
unload, iGPU-only mode, or enabling the boot blacklist, HAL instead requires
all of this runtime topology evidence: a bound `amdgpu`/`i915`/`xe`/`radeon`
DRM card, `boot_vga=1`, and an enabled connected eDP/LVDS/DSI panel owned by
that card. Raw policy transitions 0/1/2 additionally require authoritative
CapData GET+SET support. Deactivation requires a readable combined route that
is not dGPU-only; the bridge refuses deactivation in dGPU-only/unknown state.
Immediately before iGPU-only, HAL repeats the DRM scan, rejects an active
connected NVIDIA display, and requires that same internal-panel fallback.
KWin/Xwayland or another current-session holder does not block the firmware
policy request: it only keeps the dGPU active until logout, and still blocks
runtime module unload. Immediately before dGPU-only, HAL requires an NVIDIA
VGA/3D PCI function bound to `nvidia`, the base/modeset/DRM modules, and no
kernel or modprobe boot blacklist. These preflights never unload modules, kill
holders, or change services.
Recovery actions (load modules, remove blacklist) remain allowed. When
`snap.has_igpu` is false:

- GPU-mode ComboBox is disabled.
- "Deactivate ▾" button is disabled.
- destructive NVIDIA driver actions are disabled.
- "Disable on boot" Switch is disabled.
- A `Theme.text-error` hint explains "no integrated GPU detected —
  controls locked".

## Also-already-off gate (added 2026-07-22)

Even when `has_igpu=true`, the "Deactivate" button is meaningless when:

- `gpu_mode == 1` (firmware already in iGPU-only), or
- `nvidia_loaded == false` (driver already unloaded).

Button disables with `Theme.text-muted` hint "Discrete GPU is already
off — nothing to deactivate." The `has_igpu=false` warning takes
precedence when present.

## Live iGPU-only switch tears down the dGPU and never rebinds (observed 2026-07-28)

Method-65 lifecycle on 82Y5/MACN38WW, consistent with the bridge contract
(method 65 = current-boot policy with method-64 read-back; only the
method-42 dGPU-only crossing is next-boot): a `SetGpuMode IGpuOnly`
accepted while the session runs acts on this boot. ~2 s after the WMI
read-back confirmed, the kernel logged `[nvidia-drm] Removing device` /
`Unloading driver` and `NVRM: Attempting to remove device 0000:01:00.0
with non-zero usage count!`; `/dev/dri/card1` vanished. No pciehp/ACPI
hotplug lines and no userspace remove were found; Legionix has no
unbind/rebind code, so the teardown is firmware/driver-initiated.

Switching back to Hybrid/Auto in the same boot is accepted and read back
immediately, and the PCI function returns to D0 — but **zero** kernel
re-probe follows: no rescan, no nvidia rebind, GPU driverless until
reboot. Product surfaces: dashboard "driver not bound" card state
(`SuspendedNvidiaGpu`), Graphics D0-but-unbound warning. A live rebind
via `/sys/bus/pci/drivers/nvidia/bind` was deliberately not attempted
after the dirty `non-zero usage count` unload.

Product response: the firmware write is no longer gated or queued. The daemon
writes the requested mode, reports `reboot_required` for any transition that
enters or leaves iGPU-only or dGPU-only, records the request in
`/var/lib/legionix/gpu-expectation` (`version=1`, `mode`, `boot_id`) purely as
post-boot evidence, and the pre-display-manager reconciliation judges that
record once and clears it. Nothing re-applies anything, and nothing unloads a
driver to make a mode write possible.

Attribution caution from the same incident: the external HDMI display was
already dark **before** that switch. In the working hybrid boot the
NVIDIA fb existed from driver load (`fb1: nvidia-drmdrmfb`); in the broken
hybrid boot nvidia-drm logged `Cannot find any crtc or sizes` at 10:37:00
and no card1-HDMI hotplug event ever arrived — the monitor was not
electrically visible at driver init. The GPU boot guard performed
identical actions in both boots and is exonerated for that symptom; the
no-HPD-at-boot root cause (monitor standby at POST plus RTD3-missed
hotplug is the leading theory) is unresolved.

The iGPU-only preflight (`nvidia_active_display_connected`) passes right
after login when no NVIDIA output is connected+enabled yet — with the
external display dark, the guard has nothing to refuse on.

## Order of operations for a full "kill dGPU forever" flow

Two independent switches, and no session pinning step any more:

1. Set GPU mode to **iGPU-only**. Firmware accepts it and the product reports
   `reboot_required`.
2. Reboot. The card is absent from the bus's display inventory; the mode's own
   advisory explains the discrete GPU is off by policy, not broken.
3. Optionally toggle **Disable on boot** as well, so the driver never loads even
   if the mode is changed back. Refused while dGPU-only is the active or the
   queued mode, because that route needs the driver.

To go back:

1. Toggle **Disable on boot** off, if it was on.
2. Set GPU mode to **Hybrid** (or Auto). Reported as `reboot_required`.
3. Reboot. Reconciliation judges the request and the driver binds again.

Hybrid ↔ Auto needs no reboot: it changes policy only, and the product says so.
