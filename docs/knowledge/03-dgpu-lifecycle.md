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
| iGPU-primary session pinning                               |
|   ~/.config/environment.d/50-legionix-*.conf               |
|   /etc/X11/xorg.conf.d/20-legionix-*.conf                  |
+-----------------------------------------------------------+
```

The iGPU-primary env file is desired state, not proof that an already-running
compositor loaded it. The GUI compares the file modification time with the
current login-session leader start time: a newer file is pending relogin; a
file that predates the session is reported as applied.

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

Our HAL runs a **pre-flight compositor blocker check** before attempting
unload — if `lsof /dev/nvidia*` shows the compositor PID, we bail with
a clear error message rather than attempting a doomed rmmod.

The module action never closes applications implicitly. The user-facing
control is an explicit **Unload NVIDIA kernel modules** button, enabled only
after applications, the compositor, active NVIDIA display outputs and
`nvidia-powerd` have released the device. DRM, `/proc` holder and
`/proc/modules` scan failures block unload. If a later `rmmod` fails after an
earlier dependency was removed, HAL reloads the removed modules, verifies the
exact pre-operation module set, and reports any incomplete rollback.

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
D3cold. The GUI implements three strategies around consumer cleanup:

1. **Just deactivate** — try the WMI method, surface refusal to user.
2. **Close apps + deactivate** — kill dGPU consumers (see below), then
   deactivate.
3. **Restart on iGPU + deactivate** — respawn consumers with iGPU env
   vars (`DRI_PRIME=1` etc.), then deactivate.

The three strategies live under one popover; the button label reads
"Deactivate ▾" with the strategies as menu items.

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

## Consumer termination — SIGTERM, not SIGKILL

Send `SIGTERM` (15), wait up to 5 seconds for graceful exit, escalate
to `SIGKILL` (9) only if still alive. Applications get a chance to
save state. `SIGKILL` immediately would risk lost work.

## Restart consumers on iGPU

Same walk to find app roots. For each root, extract its `/proc/PID/cmdline`
and `/proc/PID/environ`, kill it, then respawn with iGPU env prefix:

```
DRI_PRIME=1
__NV_PRIME_RENDER_OFFLOAD=0
__VK_LAYER_NV_optimus=non_NVIDIA_only
```

Respawn happens as the user (from `PKEXEC_UID` inside legionixd), not
root. Uses `su - "$uname" -c "setsid ${env_str} ${cmd} < /dev/null &"`
so the child detaches from the daemon's stderr and stays running after
legionixd returns.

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

## Order of operations for a full "kill dGPU forever" flow

Real-world sequence a user might do:

1. Enable iGPU-primary session (writes environment.d + xorg.conf.d).
2. Log out, log back in — session now on iGPU by default.
3. Toggle "Disable on boot" ON (writes modprobe.d blacklist).
4. Reboot.
5. Nvidia driver never loads → PCI stays at D3cold → laptop runs cool
   and quiet.

To go back:

1. Toggle "Disable on boot" OFF (removes modprobe.d file).
2. Click **Load NVIDIA kernel modules** if you want it this session.
3. Set GPU mode to Hybrid if firmware was in iGPU-only.
4. Optionally disable iGPU-primary session pinning.
5. Reboot to be clean.
