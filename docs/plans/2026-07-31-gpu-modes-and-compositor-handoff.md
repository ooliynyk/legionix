# Handoff — GPU modes, compositor lifecycle, dGPU power (2026-07-31)

> **Superseded safety decision (2026-08-01):** Legionix must never restart,
> signal, or otherwise replace a compositor, display manager, or user session.
> The related UI, D-Bus wiring, and SIGTERM implementation were removed.  The
> measurements below remain historical evidence only; they are not a supported
> recovery path or a future implementation plan.

Written at the end of a long session on 82Y5/MACN38WW, CachyOS, kernel
7.1.2-3-cachyos, NVIDIA open 610.43.02, KDE Plasma 6.7.2 Wayland, SDDM.
Everything here is committed and pushed; `main` is at the `0.4.23` release.

## State of the tree

- 267 tests pass, `cargo fmt --all --check` clean, clippy has no errors
  (remaining warnings are pre-existing style lints, mostly `gui_config.rs`).
- Released `0.4.23`; `origin/main` == local `main`.
- The GPU control rewrite, the Graphics top-level page, the display-session
  recovery and the compositor-restart action are all in.

## What was built

**Layered GPU domain.** Mechanical surfaces in `legionix-hal/src/gpu/*`, pure
rules over ports in `legionix-core/src/gpu/{ports,service,advisor,mode,model}.rs`,
adapters in `gpu/adapters.rs`, a thin mapping in `legionixd`, and a GUI that only
presents (`legionix-gui/src/gpu_view.rs`). Firmware decides whether a mode
transition is accepted; gates exist only for actions the product performs itself.

**Display-session recovery** (`legionix-gui/src/display_session.rs`). Detects a
compositor whose session-active belief desynced from logind, clears it with a
logind VT round-trip, and — separately — offers to replace a compositor that left
an output programmed. The compositor is found through systemd's unit `MainPID`
and its sole child, never by process name, and only `SIGTERM` is used.

**`StaleOutputHoldsDiscrete` advisory.** Fires on `status=disconnected` plus
`enabled=true` for a discrete-owned connector. Verified firing on the live system
at exactly the right moment. The restart button now lives in the shared
`gpu-mode-selector.slint`, so both the Dashboard and the Graphics page get it,
mutually exclusive with the pending-reboot button.

## What was measured, and what it overturned

Full record in `docs/knowledge/04-session-and-compositors.md` and
`docs/knowledge/10-gpu-display-routing-82y5.md`. The short version, because
several of these contradict what looks obvious:

- **The wrapper owns the session, not the compositor.** `kwin_wayland_wrapper`
  holds the listening socket, so signalling the child keeps the session and
  socket alive while `systemctl --user restart` on the unit does not. Unit
  `Environment=` therefore only reaches a *fresh session*, never a replaced
  child.
- **`org.kde.KWin.replace()` is not a refresh.** It swaps the process with the
  same collateral as a signal.
- **Nine remedies were tried against an output left programmed after an unplug.**
  Only replacing the compositor works. Disabling the output *before* pulling the
  cable costs nothing at all — KWin forgets the output before it tears down the
  modeset — but the product must not do that for the user, because it is display
  routing.
- **The framebuffer result was corrected by a later A/B test.** Its presence
  while the card can reach `D3cold` does not prove it is the holder, but after a
  reboot with `options nvidia_drm fbdev=0`, `fb1` was absent and the dGPU
  reliably returned to `runtime_status=suspended` after HDMI unplug. `fbcon`,
  `nvidia-powerd`, and the compositor's own VRAM/EGL/Vulkan context remain
  separate measurements.
- **`nvidia-smi` wakes the card it is used to measure.** Read
  `power/runtime_status`, `power_state` and `power/runtime_suspended_time`.
- **`/proc/<kwin>/fd` is root-only** because `kwin_wayland` carries
  `cap_sys_nice`, so any user-side holder scan is blind to the compositor. This
  is why the tray logs `NVIDIA consumer scan unavailable: Permission denied`.
- **The hung reboot** was a NULL deref in `nvKmsKapiFreeSemaphoreSurface`
  [nvidia_modeset] while the compositor closed its DRM fd; the task was
  unreapable, `user@1000.service` timed out after two minutes, and every btrfs
  subvolume unmount then failed because they share one LUKS device. Not
  deterministic — the same path ran clean on later restarts.

## Machine state a successor should know

- `~/.config/systemd/user/plasma-kwin_wayland.service.d/override.conf` sets
  `KWIN_DISABLE_VULKAN=1`. Verified: the compositor disappears from
  `nvidia-smi`, the card reaches `D3cold`, and the HDMI output wired to the
  discrete GPU still shows a live picture. Cost is ~81
  `plasmashell: No QSGTexture` warnings per plug, against zero before. Undo by
  deleting the file, `systemctl --user daemon-reload`, and logging in again.
- Do **not** substitute `__EGL_VENDOR_LIBRARY_FILENAMES=…/50_mesa.json`: it
  kills the compositor here with `EGL_NOT_INITIALIZED` and makes a Wayland login
  impossible (recovery is an X11 session).
- DKMS was pruned from 25 registrations / 44 source trees down to 2 each. The
  installer now prunes after a verified install, keeping one fallback. Before
  this, a kernel upgrade rebuilt all of them and whichever finished last became
  resident — which is how a build from a deleted design ended up as the running
  bridge.
- Two system leftovers still owed, both one-liners:
  `sudo systemctl reset-failed disable-wakeup.service` and
  `sudo pacman -S --needed inotify-tools` for `grub-btrfsd`.
- `/proc/acpi/wakeup` still has `GPP0 → pci:0000:00:01.1` (the NVIDIA bridge)
  enabled. Deliberately not touched: wakeup on that port participates in the
  discrete GPU's runtime PM.

## Open work, in the order it makes sense

1. **Hardware E2E with reboots** (task #8). Deliberately not run: every reboot
   is a lottery with the `nvidia_modeset` oops, and a hang would be
   indistinguishable from firmware refusing a transition. Do this *after* the
   driver decision.
2. **NVIDIA driver decision** (task #18). Repos carry `nvidia-utils 610.43.03`
   and `linux-cachyos-nvidia-open 7.1.3-2/7.1.4-1` against installed
   `610.43.02` / `7.1.2-3`, so it implies a kernel bump — after which the
   legionix DKMS bridge must be rebuilt or the product loses firmware access.
   Owner's call.
3. **GPU telemetry on the Graphics page and the Dashboard widget** (task #10).
   The task description carries the full evidence: NVIDIA registers no hwmon at
   all, `boot_vga` currently surfaces only through one advisory, PCIe link is
   not read anywhere and doubles as a free idle indicator, DRM fdinfo gives
   per-process load on AMD only (8 ms with a readlink-first scan versus a
   two-minute timeout for a naive `/proc` walk), and NVIDIA exposes no fdinfo,
   so per-app accounting needs an explicit Available/Unsupported flag.
4. Smaller UI items: the flash notification at GUI startup (#11), the autostart
   toggle on GNOME/Debian (#12), GPU-mode icon consistency (#13), merging the
   active-preset badge into Power Mode (#14), GPU widget width stability (#15),
   and stopping the persistent iGPU-only + HDMI banner; show that notice only
   when it is actionable or newly relevant, plus aligning the header GPU-mode
   switch button with its text, and swapping the iGPU/dGPU dashboard cards.
5. Remaining audit leftovers (#16): dead code (`output_is_usable`,
   `active_internal_panel`, `present_nodes`, unused `gpu/mod.rs` re-exports,
   `sensors::GpuSnapshot.vendor_driver_bound`,
   `wmi_bridge::gpu_mode_status_available`), `dist/dev.legionix.policy` and
   `.conf` never updated for the GPU methods, `install.sh` lacking an explicit
   `rm -f` for the orphaned `99-legionix-gpu-guard` generator, and the
   `tray-visual-verifier` agent still chartering image inspection against the
   screenshot ban.

## Continuation update (2026-07-31)

The safe portion of the open work is now implemented and validated:

- GPU advisories no longer show the iGPU-only/HDMI topology notice merely
  because that mode is available; the notice remains when the mode is active
  or pending. Dashboard GPU cards are sorted dGPU first, and their width is
  bounded so a changing dGPU inventory does not resize the remaining card.
- The header profile badge is vertically aligned and now shows the stable
  platform profile; the active preset is shown in the Dashboard Power Mode
  section. The startup state watcher establishes its first profile as a
  baseline, so it no longer emits a false profile-change notification.
- Autostart uses the installed absolute GUI path and fails closed when no
  home/config directory is available. Graphics now exposes the same GPU cards
  as Dashboard, with passive `boot_vga`, PCIe link, DRM-accounting capability,
  and runtime-PM active/suspended residency fields. No NVIDIA vendor query is
  used for these fields.
- Dead GPU helpers/re-exports were removed, the D-Bus policy comments now list
  the GPU method surface, the installer removes the exact obsolete GPU guard
  generator, and the tray verifier agent no longer requests screenshots.

Validation: `cargo test -p legionix-gui` (75), `cargo test -p legionix-core
--lib` (96), `cargo test -p legionix-hal` (32), workspace formatting/checks for
the touched crates, and the bridge lifecycle tests all pass. The NVIDIA driver
upgrade and reboot E2E remain intentionally gated; no updater defect was
confirmed because the running bridge source hash matched the workspace source
  even though the installed release binaries were one release behind.
- A fresh manual A/B reboot proved the NVIDIA fbdev option is the effective
  fix for the HDMI disconnect wake: with `fbdev=0`, only AMD `fb0` exists and
  NVIDIA suspends after the cable is removed. The Graphics page now exposes a
  boot_vga-only framebuffer policy with a domain recommendation, managed
  modprobe/initramfs read-back, and reboot feedback.

## Process notes for whoever continues

- `git push` is allowed in this repository only. Run `git fetch` before any
  rebase: a pushed release commit was briefly rewritten in this session because
  that check was skipped.
- A version bump triggers the heavy GitHub build/audit/publish jobs, and no two
  pushed commits may share a version. `./scripts/release-patch.sh` now accepts a
  `main` that is ahead of `origin/main` and refuses only real divergence.
- Never use `nvidia-smi` to answer a power question.
- Never restart the display manager, compositor or session from code. The
  compositor-restart action is user-confirmed, and the confirmation names every
  client class that dies.
