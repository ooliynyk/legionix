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

## GPU-primary intent and pre-session recovery

Legionix never persists `/dev/dri/cardN` as desired state. DRM numbering
changes when a GPU disappears, a driver fails to bind, or an eGPU changes
enumeration order. Persistent state is:

```
version=1
role=integrated
pci=0000:06:00.0
```

The systemd user-environment generator
`99-legionix-gpu-guard` runs on every login. It scans current DRM cards,
drivers, PCI identities, `boot_vga`, connectors and connected outputs. The
integrated card is preferred only while it is a viable display device.
Otherwise the real connected display owner is placed first.

The generator emits non-empty device lists for all explicit-device ABIs:

- KWin: `KWIN_DRM_DEVICES`
- wlroots (Sway, river, Wayfire, labwc, Cage, Phosh):
  `WLR_DRM_DEVICES`
- Aquamarine (Hyprland): `AQ_DRM_DEVICES`

Hyprland is not classified as wlroots: current Hyprland uses Aquamarine.
An unset explicit-device variable means native probing. An explicitly empty
`WLR_DRM_DEVICES` is not a safe fallback because wlroots treats presence of
the variable as a request for an explicit device list.

Before resolving the effective environment, the login guard neutralizes an
unsafe standalone assignment in active user `environment.d`, shell profile,
Plasma environment, UWSM, Hyprland, Sway or river configuration. It preserves
the rest of the file and creates an in-place
`.legionix-disabled-unsafe-gpu-override-*` backup. Disabled and backup files
are never rewritten.

The legacy
`~/.config/environment.d/50-legionix-igpu-primary.conf` is migrated once to
the role + PCI intent and quarantined. This is migration of desired state,
not blind reuse of its stale `cardN`.

### Wayland — GNOME / Mutter

Mutter has no `MUTTER_DRM_DEVICES` equivalent. It uses udev tags before its
builtin-panel, platform-device and boot-VGA heuristics:

- `mutter-device-ignore`
- `mutter-device-preferred-primary`

The root boot guard runs before GDM. It removes an ignore tag from every
currently viable display card, clears an obsolete preferred-primary tag,
and applies preferred-primary to the intended integrated GPU only while that
GPU has a connected output. Rules live in `/run/udev/rules.d`, so a stale
`cardN` cannot persist across reboot. The same path covers GNOME Shell and
GDM without restarting either.

GNOME therefore participates in self-healing, but through udev rather than
KWin/wlroots environment variables.

### X11 — Xorg

`/etc/X11/xorg.conf.d/20-legionix-igpu-primary.conf`:

```
Section "OutputClass"
    Identifier "legionix-block-nvidia-drm"
    MatchDriver "nvidia-drm"
    Option "IgnoreDevice" "true"
EndSection
```

Xorg picks GPUs at startup via OutputClass matching. `IgnoreDevice
true` tells Xorg to skip the Nvidia DRM device entirely — Xorg then
picks the iGPU as its primary. Works everywhere X11 works.

This applies to every X11 desktop and WM: GNOME, Plasma, Cinnamon, XFCE,
i3, bspwm, Openbox and others all consume the same Xorg device policy.
The file is materialized only while the integrated GPU has a connected
display. In dGPU-only routing it is quarantined before the display manager
starts, while the stable intent remains available for a later switch back.

### Early root guard

`legionixd.service` orders its guard before display managers and
`systemd-user-sessions.service`. The guard:

1. derives the required driver from firmware display mode and live topology;
2. quarantines only Xorg `IgnoreDevice` or modprobe policies whose combined
   effect blocks every required display driver;
3. reports kernel-command-line blacklists, which cannot be safely rewritten
   at runtime;
4. loads and verifies NVIDIA modules when discrete display routing requires
   them;
5. reconciles the Legionix Xorg intent and Mutter/GDM udev tags.

Repairs are recoverable in-place renames with the boot ID in the suffix.
The guard never restarts a display manager, compositor or user session.

`legionix gpu-guard check` and `legionixd --gpu-guard-check` provide a
read-only report for the current boot.

### Desired state versus firmware-effective state

Legionix must not turn a stale saved value into hardware truth. Presets
therefore keep two markers:

- `active` is the last explicit user selection (desired state);
- `effective_active` is recomputed from the current platform profile,
  firmware attributes and, when exposed, the fan curve.

GUI startup is read-back only: it never reapplies the last selected preset
merely because firmware reset or changed values during reboot. GUI and tray
reconcile the effective marker periodically and on normal refreshes. Attribute
targets are normalized to the firmware range and increment, then compared
exactly; the previous fuzzy percentage match is not accepted as proof that a
preset is active. Leaving Custom clears only `effective_active`, so an explicit
later request to enter Custom can still apply the user's selected intent.

`presets.json` reconciliation is a locked atomic read-modify-write. This matters
because GUI and tray are independent processes: background read-back must not
overwrite a concurrent preset edit.

Firmware GPU selectors can describe a route queued for the next boot while the
current DRM graph still owns the live panel. For launch safety, the boot guard
treats connected DRM outputs as effective-now and the selector as pending; on
the next boot it evaluates the newly settled topology again.

### Why PCI by-path is not persisted in the environment

`/dev/dri/by-path/pci-0000:06:00.0-card` looks stable, but the colon is also
the device-list separator used by KWin, wlroots and Aquamarine. Persisting
that value produces multiple invalid path fragments. Legionix stores the PCI
BDF as data and resolves it to the current concrete DRM node immediately
before session startup.

## Runtime refresh without re-login

`systemctl --user set-environment K=V` updates the user manager's env
map. Subsequently spawned processes inherit the new value. **Already-
running apps do NOT pick it up** — including the compositor itself.

We call `set-environment` from `set_igpu_primary(true)` so at least new
apps start with iGPU. To rotate the compositor itself:

- **KDE:** `systemctl --user restart plasma-plasmashell.service` restarts
  Plasma but does NOT restart KWin. KWin restart on KDE 5/6:
  `kwin_wayland --replace &` from a bash spawn — this respawns KWin
  in-place, which is what actually re-reads `KWIN_DRM_DEVICES`.
- **wlroots:** `sway` supports `swaymsg reload`. `Hyprland` has
  `hyprctl reload`. Both re-read config but do NOT restart the
  compositor — the DRM device is fixed at startup.
- **GNOME:** No way to refresh Mutter without full logout.

**In practice, we do NOT auto-refresh the compositor.** We write the
config, call `set-environment`, and show a "re-login for full effect"
hint. The user decides when to bounce their session.

## Compositor detection code — where it lives

`crates/legionix-hal/src/compositor.rs` and `gpu_guard.rs`:

- `CompositorKind` and `detect_compositor()` select the known ABI family.
- `set_igpu_primary(bool)` stores/deletes user role + PCI intent.
- `xorg_conf_body()` returns the X11 conf string.
- `set_xorg_igpu_primary(bool)` stores/deletes system intent and reconciles
  Xorg plus Mutter.
- `igpu_primary_supported()` — the session-aware check.
- `run_boot_guard()` — early root recovery.
- `run_user_environment_generator()` — login-time node resolution and user
  override repair.

The env var runtime refresh (`systemctl --user set-environment`) is
called inline from `set_igpu_primary`.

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
