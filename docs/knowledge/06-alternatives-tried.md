# 06 — Alternatives we tried and why they failed

A running log of dead-ends. Consulting this before proposing "let's
just X" saves us from redoing work.

---

## Fan RPM ceiling — session-tracked `OBSERVED_MAX_RPM`

**What we tried.** In `legionix-tray/src/render.rs` and
`legionix-gui/src/service.rs`, an `AtomicU32::new(3000)` static that
`fetch_max`'d against each observed RPM sample. Normalised tray arc and
Dashboard progress-bars against this "highest seen this session".

**Why it seemed reasonable.** No firmware query needed, "just works"
eventually. Would auto-scale to any hardware.

**Why it was wrong.**

- First boot has WRONG ceiling until the fan actually hits max at least
  once. Cold-boot user sees a full arc at 3000 RPM, thinks that's max.
- Different laptop models with different max RPMs get inconsistent
  behaviour depending on user's workload.
- "Костиль" — hides the real issue (we can query firmware for real max).

**Real fix.** Enumerate the read-only `LENOVO_FAN_TABLE_DATA` instances
and take the maximum of their validated RPM arrays. No method-3 scaling
guess and no numeric fallback are used.

---

## Fan max RPM — hardcoded 7000

**What we had.** `const MAX_FAN_RPM: f32 = 7000.0;` in `service.rs`.

**Why it was wrong.** User's Legion Slim 5 tops out at 6400 RPM. Tray
arc never fully filled at max fan. Model-specific magic number.

**Real fix.** Firmware data-block query (see above). When unavailable,
the UI shows no percentage instead of inventing a ceiling.

**Related no-hardcode rule.** Memory has
`feedback_no_backwards_compat.md` and general "no model-specific
constants" — never write `Legion Slim 5 ≈ 6400`-style comments in
source. That reference lives in the knowledge docs (this file), not in
code.

---

## Fan curve dynamic temperature labels — `LENOVO_FAN_TABLE_DATA` WMI data-block

**What we wanted.** LLT-style labels under each of the 10 fan-curve
dots showing "40°C", "50°C", ..., "90°C" — the temperature thresholds
paired with each fan level.

**What the data source is.** WMI class `LENOVO_FAN_TABLE_DATA` — a
WMI **data block**, NOT a method call. On Linux, this needs
`wmi_query_block(guid, instance, out_buffer)` in the kernel bridge.

**Resolution.** The declared GUID is
`87FB2A6D-D802-48E7-9208-4576C5F5C8D8`. The bridge now enumerates all
declared instances and exposes both raw and validated decoded views. This is
a read-only data-block query, not an unknown method invocation. The old
candidate GUIDs above were never adopted and must not be retried.

The Custom-mode UI follows LLT's safe shape: the editable transport remains
one L1..L10 curve, while a selected point lists every complete raw firmware
record as `controller threshold @ RPM`. It does not choose one disagreeing
record or guess CPU/GPU labels from generation-dependent IDs.

---

## Compositor refresh — KDE-only Plasma restart

**What we tried.** For iGPU-primary session pinning to take effect
without re-login: `systemctl --user restart plasma-plasmashell.service`.

**Why it didn't work.**

- Restarts Plasma shell, but NOT KWin. KWin holds the DRM device
  binding — restarting the shell alone doesn't re-read
  `KWIN_DRM_DEVICES`.
- KDE-only. Ignores wlroots, GNOME entirely.

**Better tried.** `kwin_wayland --replace &` from bash — hot-restarts
KWin without dropping the session. Works on KDE, but:

- User-visible: screen flickers, all windows redraw.
- Not applicable to GNOME (no equivalent for Mutter) or wlroots (must
  restart the whole compositor which drops the session).

**Current stance.** We don't try to refresh the compositor at all. We
write the config, call `systemctl --user set-environment K=V` for new
apps, show a "re-login for full effect" hint. User controls when to
bounce their session.

---

## dGPU consumer termination — PGID kill

**What we tried.** For "Close apps + deactivate" strategy: send SIGTERM
to the PGID (process group ID) of each process holding `/dev/nvidia*`.

**Why it seemed reasonable.** One kill call takes down the whole group
— the browser + all its subprocesses at once.

**Why it was wrong.** Sessions in many DEs use a single PGID for all
apps launched from the shell (or from a session frame). SIGTERM to
that PGID killed unrelated siblings — Slack, terminals, editors,
everything the user had open.

**Real fix.** Walk up the parent chain from each `/dev/nvidia*` holder
to find the **user app root**. Stop condition: parent process is a
session frame (`systemd --user`, `dbus-daemon`, user shell). Only after an
explicit user confirmation, fresh caller-scoped scan, and boot/PID/start-time/
UID identity recheck, send one `SIGTERM` to that exact PID through pidfd.
There is no PGID signal, wait loop, `SIGKILL` escalation, or relaunch.

Chromium's GPU worker is a subprocess of the browser main process — so
walking up finds the main process, and killing THAT properly frees the
fd (killing the worker alone would just make the main process spawn a
new one).

---

## Nvidia runtime unload — direct `rmmod` without pre-flight

**What we tried.** From `unload_nvidia_modules`: just call `rmmod
nvidia_uvm; rmmod nvidia_drm; rmmod nvidia_modeset; rmmod nvidia` in
sequence, ignore errors, report success if all four succeed.

**Why it failed.** On Wayland GNOME (and less commonly on KDE), Mutter
holds `/dev/nvidia*` open even when displaying on iGPU. `rmmod
nvidia_drm` returns `-EBUSY`. Sequence aborts, but the UI reported
"failed" without telling the user WHY.

**Real fix.** Pre-flight: `lsof /dev/nvidia*` (or walk `/proc/*/fd/*`
ourselves) BEFORE attempting rmmod. If the compositor's PID is in the
holder list, bail with a clear message: "Compositor holds Nvidia —
runtime unload not possible on this DE. Try 'Disable on boot' +
reboot."

On GNOME Wayland this always fires. Users learn: runtime toggle is
GNOME-Wayland-blocked, blacklist is the escape hatch.

---

## dGPU widget disappearing when card unbound

**Problem.** After firmware `gpu_mode=1` or runtime rmmod, the Nvidia
DRM device disappears from `/dev/dri/`. Our `discover()` DRM walk found
nothing → GPU widget vanished from the dashboard. User panics: "where
did my card go?"

**Wrong fix considered.** Cache the last-known GPU snapshot and display
it as stale.

**Real fix.** After the DRM walk, sweep `/sys/bus/pci/devices/*` for
Nvidia (`vendor=0x10de`) VGA/3D devices without a bound driver. Stub in
a `SuspendedNvidiaGpu` — model label from `/proc/driver/nvidia/version`
if still resident, PCI power_state from sysfs. Widget renders with
"Suspended" status.

Now user sees the card is present but off.

---

## `/dev/dri/by-path/…` in `KWIN_DRM_DEVICES`

**What we tried.** Write the stable by-path symlink to `environment.d`:

```
KWIN_DRM_DEVICES=/dev/dri/by-path/pci-0000:06:00.0-card
```

**Why it broke.** KWin parses `KWIN_DRM_DEVICES` as a **colon-separated
list of devices**. The PCI address `0000:06:00.0` contains colons, so
KWin split it into three garbage tokens and fell back to picking Nvidia.

**Real fix.** Canonicalise the by-path symlink to `/dev/dri/cardN` before
writing. `std::fs::canonicalize()` in Rust handles it.

Downside: `cardN` may in theory renumber across boots. In practice on
Legion it's stable. If eGPU hotplug becomes a use case, re-canonicalise
at login.

---

## GUI launch on failed Wayland session

**What broke.** SDDM (KDE display manager) leaves `WAYLAND_DISPLAY`
set even when the Wayland session fails and falls back to X11. Slint's
winit backend picks Wayland on env presence → tries to connect
`wayland-0` socket that doesn't exist → crashes at
`BackendSelector::select() failed: Could not find wayland compositor`.

**Wrong fix considered.** Force the X11 backend via a startup env
override. Overrides too much — users on legit Wayland want winit
Wayland.

**Real fix.** Probe the socket at `$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY`
via `UnixStream::connect`. If dead, unset `WAYLAND_DISPLAY` — winit
falls through to X11 cleanly. If alive, keep it and let Wayland be
Wayland.

---

## Foot-gun: allowing dGPU-off on Nvidia-only systems

**Problem.** A theoretical laptop with ONLY an Nvidia dGPU (no iGPU)
— turning off Nvidia leaves the system with no display. Immediate hard
paperweight until reboot.

**Wrong fix considered.** Show a warning dialog before Nvidia disable
on "detected Nvidia-only system".

**Better fix (current).** Gate the whole set of dGPU-off controls at
the property level: `has_igpu` computed from snapshot. When false, all
five toggles/buttons are grey with a `text-error` hint. User cannot
click the wrong thing to begin with.

---

## Header profile badge — 4th "Enable iGPU-primary" menu item

**What we tried.** In an earlier iteration, the "Deactivate ▾" split
button had four options: plain / kill / restart / "Enable iGPU-primary
session".

**Why we removed it.** iGPU-primary is orthogonal to session-instant
deactivate. Putting it in the deactivate menu implied "you must do
this to deactivate" — misleading. The product exposes neither manual
iGPU-primary routing nor restart-on-iGPU: both misrepresent what the
firmware/session can safely guarantee.

---

## Version bump strategy

**What we tried.** Only bumping the workspace version when landing a
"major-ish" change; multiple micro-commits sharing the same version.

**Why it broke.** Rolling-release CI reuses the latest gist tarball
for the "installed version" number. Two commits sharing v0.3.9 both
show as v0.3.9 in the tray header — user can't tell which build they
have.

**Rule now.** Bump on every commit past a pushed version. See
`feedback_bump_per_commit.md` in memory.

---

## Squash strategy

**What we tried.** Every task got its own commit; some subprojects
ended with 10-15 tiny commits.

**Why we changed.** Too noisy in `git log`; reviews on GitHub show a
wall of `WIP` commits. Now at the end of each SDD sub-project we
squash the task commits into 1-2 with a high-level message. Feedback
saved as `feedback_squash_at_subproject_end.md`.

---

## Comments in Cargo.toml / GitHub workflow files

**What we tried.** Explanatory `# WHY: xyz because ...` comments in
Cargo.toml, ci.yml, dkms.conf, etc.

**Why the user hates it.** These are config, not narrative. Reasoning
belongs in commit messages (which explain the change), not in
long-lived config files (which rot). See
`feedback_no_narrative_comments.md`.

**Rule.** No narrative WHY comments in config/build files. Just the
config.

---

## When to actually ask the user

Memory: `feedback_skip_niche_validation_questions.md`,
`feedback_read_todo_before_asking.md`,
`feedback_less_granular_approval.md`.

Rule of thumb: if the user has already given direction, execute and
present the artifact. Don't ping "секція N ок?" every step. Only ask
about ambiguous forking decisions where the user's preference isn't
clear from context.

---

## Backward compatibility for internal types

**What we tried.** Keeping old field names + aliases on removed
snapshot fields "in case some caller depends on the old name".

**Why it's wrong.** User owns every consumer in-repo — a rename is a
`grep -r + sed`, not a wire-protocol change. Dead fields accumulate,
readers get confused, cognitive load grows.

**Rule.** No backwards-compat shims for internal types. Rename freely.
See `feedback_no_backwards_compat.md`.

**Exception:** wire-format schemas that outlive a build (gist metadata,
preset JSON, D-Bus interface). Those evolve additively — only ADD
optional fields, never remove/rename. Include a `schema_version`. See
`feedback_wire_schema_backwards_compat.md`.
