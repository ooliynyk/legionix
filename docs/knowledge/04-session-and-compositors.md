# 04 — Sessions, compositors, iGPU-primary pinning

## The session-type detection dance

Session type is read from `XDG_SESSION_TYPE` env var:

- `wayland` — Wayland compositor
- `x11` — Xorg
- `tty` or unset — no graphical session (we don't render UI here anyway)

Desktop environment from `XDG_CURRENT_DESKTOP`:

- `KDE` → `CompositorKind::Kde` (uses `kwin_wayland`)
- `GNOME` → `CompositorKind::Gnome` (Mutter)
- `sway`, `Hyprland`, etc → `CompositorKind::Wlroots` (wlr-based)
- Anything else → `CompositorKind::Other`

We do NOT read `WAYLAND_DISPLAY` for detection — it can be set even
when Wayland failed. See the SDDM issue below.

## The SDDM stale-`WAYLAND_DISPLAY` bug

SDDM (KDE's display manager) sets `WAYLAND_DISPLAY=wayland-0` before
attempting to start a Wayland session. When the Wayland start FAILS and
SDDM falls back to X11, it does NOT unset the env var.

The Slint backend (via winit) sees `WAYLAND_DISPLAY=wayland-0` and picks
the Wayland backend at startup. It then tries to connect to
`/run/user/1000/wayland-0` — which doesn't exist (X11 fallback session,
no compositor socket) — and dies with:

```
BackendSelector::select() failed: Could not find wayland compositor
```

**Fix (in `main.rs` startup, before Slint init):** probe the socket
directly with `UnixStream::connect(...)`. If the connection fails, unset
`WAYLAND_DISPLAY` so winit falls through to X11 cleanly.

```rust
if let Ok(dpy) = env::var("WAYLAND_DISPLAY") {
    if let Ok(runtime) = env::var("XDG_RUNTIME_DIR") {
        let path = format!("{runtime}/{dpy}");
        if UnixStream::connect(&path).is_err() {
            env::remove_var("WAYLAND_DISPLAY");
            log::warn!("stale WAYLAND_DISPLAY={dpy}, socket dead — dropping");
        }
    }
}
```

Users on KDE+SDDM will hit this the first time a Wayland session fails.
Do NOT skip this probe — the crash is user-facing and terrifying.

## The product does not route displays (rewritten 2026-07-30)

Legionix once wrote an iGPU-primary policy for Xorg, tagged the integrated card
`mutter-device-preferred-primary` for Mutter, and exported
`KWIN_DRM_DEVICES`/`WLR_DRM_DEVICES`/`AQ_DRM_DEVICES` from a systemd
user-environment generator on every login. All of that is deleted.

Why it went: firmware already publishes the answer. `boot_vga` marks the
function it chose to drive the boot display, and every compositor derives its
primary GPU from that natively — verified on 82Y5, where a Hybrid boot has
`0000:06:00.0` (AMD) `boot_vga=1` and the kernel selects `amdgpudrmfb` without
any help from us. The pin therefore duplicated the firmware's decision while
re-introducing the hardcoded-`cardN` failure it was created to repair, and it
had to be recomputed correctly on every login or the session would not start.

What remains is removal only: `legionixd --gpu-reconcile-boot` deletes the
files listed in `legionix-hal/src/gpu/hygiene.rs` — the Xorg policy and its
quarantined copies, the udev rules, the environment generator and the persisted
iGPU-primary intent. It reads no third-party configuration. An earlier version
also quarantined whole user files whose device pin named a `cardN` absent from
the current boot; that was removed too, because `cardN` numbering is per-boot
and this product's own iGPU-only mode legitimately removes a card, so the check
could rename `~/.zprofile` or a compositor config on a perfectly valid system.

If a compositor picks a GPU the user does not want, the product reports it (the
`DesktopOnDiscrete` advisory) and changes nothing.

## Why a live compositor could never be rerouted anyway

`systemctl --user set-environment K=V` updates the user manager's environment
map, so processes started afterwards inherit it — but **already-running
processes never do**, the compositor included. KDE can restart Plasma without
restarting KWin; `swaymsg reload` and `hyprctl reload` re-read config but keep
their DRM device; Mutter cannot be refreshed without a full logout.

That is the second reason the pin was pointless: even when it was correct, it
only ever applied to the *next* session. Kept here because it is the standing
answer to "can we just re-route the running session" — no, and the product no
longer tries.

## A compositor holds its DRM devices for the whole session

The device list is fixed when the compositor starts, and there is no runtime
"release this GPU" API. A KWin or wlroots session given the NVIDIA node keeps
an open file descriptor on it for the session's lifetime, even with no output on
that GPU. Consequences:

- a clean `rmmod` of the vendor driver is impossible in that session, which is
  why the product reports the holders instead of trying to free them;
- only a logout, or a boot in a mode where the card is absent, releases it.

The product never signals a holder. An earlier version terminated them and even
relaunched them as another user; that path could hit the compositor itself
through a case-sensitive name match, and is deleted.

## Closing that descriptor can wedge the whole shutdown (nvidia 610.43.02)

Observed 2026-07-30 on 82Y5/MACN38WW, kernel 7.1.2-3-cachyos, NVIDIA open
610.43.02, KDE Wayland, Hybrid mode. Logging out oopsed the compositor inside
the vendor driver and cost the machine a four-minute reboot:

```
22:29:31  BUG: kernel NULL pointer dereference, address: 0x9b
          RIP: nvKmsKapiFreeSemaphoreSurface+0x31/0x70 [nvidia_modeset]
          __nv_drm_semsurf_fence_ctx_destroy   [nvidia_drm]
          drm_gem_object_release_handle → drm_file_free → drm_release
          __fput → close()      Comm: kwin_wayland  PID 3767  UID 1000
22:29:41  plasma-kwin_wayland.service: State 'stop-sigterm' timed out. Killing.
22:31:41  user@1000.service: Processes still around after final SIGKILL.
          Entering failed mode.  Failed with result 'timeout'.
22:31:42  Unmounting /boot /home /root /srv /tmp /var/cache /var/tmp …
```

Read that chain in one direction only. The compositor died *in kernel mode*
while releasing its NVIDIA DRM GEM handles, so the task could never be reaped —
`SIGKILL` does nothing to a thread that already faulted inside a driver. Two
minutes later systemd gave up on the user manager, and every mount then failed
at once: on the stock CachyOS layout `/`, `/home`, `/root`, `/srv`, `/var/cache`,
`/var/log` and `/var/tmp` are btrfs subvolumes of the *same* LUKS device, so a
single wedged process holding one path produces a screenful of
"Failed unmounting". A pile of unmount errors is one stuck task, not a storage
problem.

**This is not a Legionix regression, and the timing invites that conclusion.**
The same boot had accepted a `RequestGpuMode` → `RebootRequired { Hybrid }` two
hours earlier, so the crash looks like the mode change coming home. It is not:
`legionixd` wrote only `gpu_working_mode` and firmware attributes, touched no
kernel module, and stopped cleanly (`Deactivated successfully`) *after* the
oops. Before blaming the product for a bad shutdown, grep the previous boot for
a `nvidia_*` frame — the driver's fault is legible in the trace.

Diagnostic recipe for the next time a reboot hangs:

```sh
journalctl -b -1 -k -p warning | grep -iE "BUG:|Oops|nvidia|amdgpu"
journalctl -b -1 | grep -iE "still around after final SIGKILL|stop-sigterm"
```

What follows from it:

- Only Hybrid, Auto and dGPU-only expose the compositor to this path at all; in
  iGPU-only the card is absent, so no session ever opens it. That is a property
  of the modes, not a reason for the product to prefer one.
- The mitigation is a driver update, which is the machine owner's call. Nothing
  in this repository can work around a fault inside `nvidia_modeset`, and the
  product must not "help" by shortening stop timeouts or killing session
  processes — see `06-alternatives-tried.md`.

## Replacing a compositor in place: what actually happens (2026-07-31)

Measured across a night of testing on 82Y5, KDE Plasma 6.7.2 Wayland, SDDM.
Written down because almost every intuition about it was wrong, including the
ones in this file's own earlier sections.

**The wrapper, not the compositor, owns the session.** The unit runs a
supervisor:

```text
sddm-helper → startplasma-wayland → kwin_wayland_wrapper --xwayland   (MainPID)
                                      └─ kwin_wayland --wayland-fd 7 --socket wayland-0 …
ss -x: /run/user/1000/wayland-0 LISTEN … users:(("kwin_wayland_wr",pid=3779,fd=7))
```

`ExecStart` is the wrapper and `Restart=no`, yet killing the *child* is
survivable: the wrapper holds the listening socket and hands it back to a fresh
compositor within a second, with `NRestarts=0` on the unit and the logind
session unchanged. Verified three times, and once by the machine owner running
`killall kwin_wayland` before we understood any of this.

**Consequences that follow from the wrapper owning the socket:**

- Signal the child, never `systemctl --user restart` the unit. Restarting the
  unit recreates the socket, so clients lose it for real.
- `Environment=` from a unit drop-in lands in the *wrapper*, which survives a
  child restart — so a new variable needs a session start, not a compositor
  restart. This is also why `/etc/environment` and `/etc/profile.d` never reach
  a compositor: a `systemd --user` unit reads neither.
- Identify the compositor through systemd — the unit's `MainPID`, then its sole
  child from `/proc/<pid>/task/<pid>/children` — and refuse when the child count
  is not exactly one. Never by process name: that is how an earlier version of
  this product managed to SIGTERM the session.
- `SIGTERM`, never `SIGKILL`. A terminated compositor released its NVIDIA DRM
  descriptors cleanly here; the logout path once faulted inside `nvidia_modeset`
  and left an unreapable task, per the section above. That fault is *not*
  deterministic — the same `drm_release` ran clean on SIGTERM and on
  `org.kde.KWin.replace()`.
- `org.kde.KWin.replace()` exists on the bus, is undocumented, and is **not** an
  in-place refresh: it swaps the process exactly like a signal does. Returns
  `()` with `rc=0`, new pid, same collateral.

**Who survives a compositor replacement.** Only clients implementing Wayland
reconnect, which in practice means Qt/KDE:

| Survived | Died |
|---|---|
| `konsole`, `Telegram`, `kded6`, `kactivitymanagerd`, `kwalletd6`, `powerdevil`, polkit agent, `kdeconnectd` | `plasmashell` (systemd restarts it), `Xwayland` **and every X11 client with it**, `xdg-desktop-portal-{kde,gtk}`, `xembedsniproxy`, `kaccess`, `gmenudbusmenuproxy`, and `legionix-gui` |

Our own GUI is in the casualty column: Slint/winit has no reconnect, so it exits
with `Error trying to flush the wayland display: Broken pipe (os error 32)` and
comes back a few seconds later. `legionix-tray` survives untouched — it holds no
Wayland surface. So the app offering the action cannot survive it, and the tray
is what brings the window back. Do not describe this as cheap: it closes every
X11 application the user had open.

## The stale programmed output, and the only free way out

Deterministic on every unplug of the HDMI display wired to the discrete GPU: the
connector reports `status=disconnected` while `enabled=enabled` stays, and the
discrete GPU never reaches runtime D3 again. Within two seconds of the unplug
KWin has already dropped the output from its own model —
`kscreen-doctor output.HDMI-A-1.disable` answers `Output with name or uuid
HDMI-A-1 not found` — so after the fact there is nothing left to ask.

Eight remedies were measured against that state. Full table with commands and
outputs lives in `10-gpu-display-routing-82y5.md`; the summary:

| Attempt | Clears it |
|---|---|
| disable the output *before* pulling the cable | **yes, and nothing dies** |
| `SIGTERM` to the compositor child | yes, ~5s; costs the table above |
| `org.kde.KWin.replace()` | yes — identical cost, it is a restart |
| logind `Seat.SwitchTo` round-trip | no |
| detach `fbcon` (`vtcon1/bind`) | no |
| `org.kde.KWin.reconfigure` | no |
| `kscreen-doctor --dpms off/on` | no |
| `udevadm trigger --action=remove` on render or KMS node | no |
| disable the output *after* pulling the cable | impossible — output unknown |

The prevention path is worth stating plainly because it is the only free one:

```sh
kscreen-doctor output.HDMI-A-1.disable   # while the cable is still in
# then unplug: connector goes disabled, the GPU reaches D3cold in ~4s,
# and not one process is restarted
```

It works because KWin tears an output down properly while it still knows it, and
forgets it before tearing down the modeset. The product does not do this for the
user: it would mean routing displays, which the root contract forbids, and it
requires acting before a physical event nobody can predict. What the product
does instead is report `StaleOutputHoldsDiscrete` and offer the compositor
restart, with the casualty list in the confirmation.

## Session detection code — where it lives

`crates/legionix-gui/src/main.rs` owns the stale-`WAYLAND_DISPLAY` probe above.
`crates/legionix-hal/src/gpu/` owns the read-only hardware surfaces
(`drm.rs` cards and connectors, `pci.rs` functions and `boot_vga`,
`consumers.rs` holders) and `hygiene.rs`, which only deletes files earlier
versions installed.

`compositor.rs` and `gpu_guard.rs` no longer exist: `CompositorKind`,
`detect_compositor`, `set_igpu_primary`, `xorg_conf_body`,
`set_xorg_igpu_primary`, `igpu_primary_supported`, `run_boot_guard` and
`run_user_environment_generator` were all deleted with the routing feature. The
only DE-specific code left in the product is tray-host capability detection.

## What XDG session vars actually resolve to

```
KDE Wayland:    XDG_SESSION_TYPE=wayland  XDG_CURRENT_DESKTOP=KDE
KDE X11:        XDG_SESSION_TYPE=x11      XDG_CURRENT_DESKTOP=KDE
GNOME Wayland:  XDG_SESSION_TYPE=wayland  XDG_CURRENT_DESKTOP=GNOME
GNOME X11:      XDG_SESSION_TYPE=x11      XDG_CURRENT_DESKTOP=GNOME:GNOME-Classic
sway:           XDG_SESSION_TYPE=wayland  XDG_CURRENT_DESKTOP=sway
Hyprland:       XDG_SESSION_TYPE=wayland  XDG_CURRENT_DESKTOP=Hyprland
```

Note `XDG_CURRENT_DESKTOP` can be a colon-separated list. Parse
carefully:

```rust
let de = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
let primary = de.split(':').next().unwrap_or("");
match primary.to_ascii_uppercase().as_str() {
    "KDE" => CompositorKind::Kde,
    ...
}
```

## ksni tray host detection

Not compositor-related but adjacent: `ksni 0.3` requires a
StatusNotifierItem host to be running. Detect by `dbus-send` probe or
by checking `com.canonical.AppMenu.Registrar` name ownership.

- **KDE, Cinnamon, XFCE (with appindicator plugin):** work out of the box.
- **GNOME:** requires the `appindicator-support` extension. The GUI
  detects "no host" and shows a warning + "Install extension" button
  pointing at `https://extensions.gnome.org/extension/615/appindicator-support/`.
  This IS a hardcoded URL — we own the check-and-inform, but the user
  must install the extension themselves.
