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

## iGPU-primary session pinning — the three worlds

To make GPU-heavy apps launch on the iGPU by default (not Nvidia), we
need to set env vars BEFORE apps launch AND tell the compositor to use
the iGPU as its render device.

### Wayland — KWin (KDE)

`KWIN_DRM_DEVICES=/dev/dri/cardN` where `cardN` is the iGPU's DRM node.
Set via `~/.config/environment.d/50-legionix-igpu-primary.conf`:

```
KWIN_DRM_DEVICES=/dev/dri/card1
WLR_DRM_DEVICES=/dev/dri/card1
```

`environment.d` is systemd-user-managed — vars propagate to every
graphical app started via the session. Takes effect on **new logins**
by default. To refresh runtime, call:

```
systemctl --user set-environment KWIN_DRM_DEVICES=/dev/dri/card1
systemctl --user set-environment WLR_DRM_DEVICES=/dev/dri/card1
```

(Existing apps don't pick up the change; new apps do.)

### Wayland — wlroots (sway, Hyprland, river, etc.)

`WLR_DRM_DEVICES` same as above. Some wlroots compositors also honour
`WLR_RENDERER_ALLOW_SOFTWARE=1` fallbacks — not relevant for us.

### Wayland — Mutter (GNOME)

**No supported env var.** Mutter probes DRM devices itself and picks
one internally. There is no `MUTTER_DRM_DEVICES`. GNOME Wayland users
CANNOT pin session to iGPU via environment vars.

The only working path on GNOME Wayland is:

- Blacklist Nvidia modules on boot (`/etc/modprobe.d/legionix-nvidia-blacklist.conf`),
  which prevents Mutter from probing Nvidia at all.

This is why "Disable on boot" is a separate toggle — it's the ONLY
option that works everywhere including GNOME Wayland.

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

**Applies to X11 GNOME too** — Mutter running under Xorg respects
xorg.conf.d. So even though GNOME **Wayland** can't be pinned, GNOME
**X11** can.

This nuance was originally missed — the "supported?" check gated on
`CompositorKind::supports_env_pinning()` returning false for GNOME,
which incorrectly disabled the toggle on X11 GNOME too. Fixed by
splitting the check into a session-aware
`compositor::igpu_primary_supported()`:

```rust
pub fn igpu_primary_supported() -> bool {
    if env::var("XDG_SESSION_TYPE").as_deref() == Ok("x11") {
        return true;  // xorg.conf.d works everywhere X11 works
    }
    kind().supports_env_pinning()  // Wayland: only KDE + wlroots
}
```

### `/dev/dri/by-path/pci-…-card` → canonicalise!

We used to write `KWIN_DRM_DEVICES=/dev/dri/by-path/pci-0000:06:00.0-card`.
This is the "stable" DRM path — survives cardN renumbering across boots.

**But KWin can't parse the `:` separator** — everything after the first
colon gets treated as a second (bogus) device. KWin silently fell back
to picking the Nvidia device.

**Fix:** always `canonicalize()` the by-path symlink to `/dev/dri/cardN`
before writing. Yes, cardN may change across boots (in theory), but on
Legion the numbering is stable across boots — cardN reruns are only
observed when adding/removing eGPUs.

If you MUST support eGPU add/remove, either:

- Re-canonicalise at each login (login script), OR
- Match by name in kernel-space with an ID matcher (out of scope for us).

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

`crates/legionix-hal/src/compositor.rs`:

- `CompositorKind` enum + `kind()` returns the detected one.
- `set_igpu_primary(bool)` writes/deletes environment.d file.
- `xorg_conf_body()` returns the X11 conf string.
- `set_xorg_igpu_primary(bool)` writes/deletes xorg.conf.d file.
- `igpu_primary_supported()` — the session-aware check.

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
