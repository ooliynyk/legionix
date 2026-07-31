# 05 — UI, tray, installer

## Slint 1.17 caveats we hit

### `include_modules!()` + generated bindings

Slint compiles `.slint` files to Rust code at build time via `slint-build`.
Every property, callback, and struct in `.slint` maps to a Rust binding
in the AppWindow type:

- `in property <bool> foo-bar` → `app.set_foo_bar(true)` / `app.get_foo_bar()`.
- `callback do-thing()` → `app.on_do_thing(|| { ... })`.
- Kebab-case in Slint → snake_case in Rust. **Consistent.** Do not fight it.

### No built-in progress indicator

Slint 1.17 has `Spinner` in `std-widgets` on some builds — feature-gated.
Do NOT rely on it. Instead:

- **Progress bar:** simple `Rectangle` with an inner `Rectangle` whose
  `width` is animated. `animate width { duration: 260ms; easing: ease-in-out; }`
  gives smooth fill transitions.
- **Pulsing dot:** a `Rectangle` with `border-radius: 6px`, opacity
  driven by a `Timer { interval: 60ms; triggered => { pulse = mod(pulse + 0.05, 1.0); } }`.
  `abs(pulse - 0.5) * 2` is a bounce curve from 0→1→0.

### `Timer` is built-in

`Timer { interval: 100ms; running: expr; triggered => { ... } }` works
out of the box in `std-widgets.slint`. `running` can be a live
expression — nice for gating animations on dialog visibility.

### `mod()`, `abs()`, `min()`, `max()` are built-in

All standard math ops available in expressions. `clamp(v, lo, hi)` too.

### `for x[i] in [ {..}, {..} ]` — literal arrays

Handy for hand-rolled menus. Example from the Deactivate popover:

```slint
for opt[i] in [
    { label: root.t.dgpu-deactivate-plain,   act: 0 },
    { label: root.t.dgpu-deactivate-kill,    act: 1 },
    { label: root.t.dgpu-deactivate-restart, act: 2 },
] : Rectangle { ... opt.label ... }
```

### `PopupWindow`

`PopupWindow { close-policy: close-on-click-outside; ... }` positioned
via `x`, `y`. Show with `menu.show()`, closes automatically on
outside-click OR programmatically via `menu.close()`. Do NOT use
regular `Rectangle` overlays for menus — they don't dismiss.

### `set_row_data` and Model semantics

Slint models are `ModelRc<T>`. From Rust:

```rust
let model = app.get_cpu_attrs();
for i in 0..model.row_count() {
    if let Some(mut row) = model.row_data(i) {
        row.value = new_value;
        model.set_row_data(i, row);
    }
}
```

Iterating a `.iter()` gets a snapshot, not a live cursor — use
`row_data(i)` for mutation.

### i18n via `rust_i18n` — dynamic keys

`t!("some.key")` — literal, standard usage.
`t!(format!("some.{dyn}"))` — dynamic, accepted (rust_i18n's t! macro
takes expressions).

`legionix-core::init!()` sets the shared backend for the crate — must
be called at the crate root of every binary using `t!` (see
`legionix-gui/src/main.rs`, `legionix-tray/src/main.rs`, etc.).

Locale files: `crates/legionix-core/locales/en.yml` + `uk.yml`.
Namespaces are hierarchical: `system.dgpu_already_off`, `installer.title`,
etc.

## Tray icon rendering (`legionix-tray/src/render.rs`)

### The problem

StatusNotifierItem tray hosts request icons at any size in `SIZES = [16,
20, 22, 24, 32, 40, 44, 48, 64, 96, 128, 192, 256]`. The canonical GNOME
AppIndicator extension sorts pixmaps by area and selects the smallest one at
least as large as `icon-size * ceil(scale)`; the explicit 40/44px variants
cover its user-selectable 20/22px HiDPI paths without downscaling 48px.
KDE normally selects a close native size. Every variant comes from the same
visual system, but each advertised physical size has its own pixel-fitted
recipe. Hosts that ignore the matrix (notably Waybar, which keeps the largest
pixmap and rescales it) remain a host-side fallback.

### Composition

- Opaque thermal-medallion centre with a restrained off-centre radial
  highlight and darker lower rim. It preserves contrast on arbitrary panel
  backgrounds without relying on an external shadow that a host may clip.
- A discrete recipe per `SIZES` entry controls padding, ring thickness, glow,
  digit width/stroke and safe gap. Compact GNOME sizes, GNOME HiDPI sizes,
  KDE standard tiers and arbitrary wlroots targets therefore get native final
  pixels rather than a rescaled master image.
- Profile-coloured fan arc with rounded caps, a subtle inner glow, and a
  three-stop gradient.
  Fill fraction is `rpm / firmware_max_rpm`; there is no fallback ceiling.
- Bold rounded seven-segment CPU temperature with a small internal shadow.
- Every variant renders directly at its final physical size. At 16px the
  centre uses a deliberately designed 3×5 bitmap glyph; temperatures above
  two digits use `HI` in the icon so exact digits never collide with the ring.
  The exact temperature remains available in the tooltip.

### Digit safe-zone (must not overlap the ring)

The complete 1/2/3-digit bounding rectangle must fit inside a circle that
leaves a hard gap from the *glow's* inner edge, not merely from the nominal
arc stroke. For width-to-height ratio `r`:

```rust
let ring_inner = radius - stroke_w * 0.69; // 1.38× glow / 2
let safe_radius = ring_inner - safe_gap;
let digit_h = 2.0 * safe_radius / sqrt(r * r + 1.0) * 0.94;
```

The diagonal constraint is intentionally stricter than width-only sizing.
`every_temperature_keeps_a_hard_gap_from_the_ring` verifies 1, 2, and 3
digit geometry for every advertised size; compact-glyph invariance checks that
the fan arc cannot paint into the 16px centre. The test includes digit shadow
and arc glow; do not loosen it into a visual/tuned width factor.

### Tray artwork collection

`tray_icon_style` persists a stable string identifier; selector indices are
never stored. Core owns the canonical Settings order:

`dial`, `digits`, `cyberdeck`,
`industrial-stencil`.

`dial` is the default. Unknown, hand-edited, and explicitly retired artwork
identifiers resolve to `dial` in both GUI and tray. A failed persistence write
must not leave either process showing an unpersisted selection that appears to
reset on its next refresh.

The five collection styles live in `legionix-tray/src/collection.rs` and do
not share one generic gauge template. They encode fan fraction respectively as
terminal vents, cathode pips, HUD ticks, drafting ruler marks and plate
chevrons. Temperature always uses the shared state-colour path so
profile/custom accents and the 80–92°C alarm blend remain consistent.
Theme-specific chassis/rim shades are flat; gradients remain forbidden.

The renderer test matrix covers every style at every advertised native size,
both panel schemes, 1/2/3-digit temperatures, stopped/partial/full fan states,
profile accents and black/white custom preset extremes. Its composited panel
contrast assertions are the non-image proof path for tasks that prohibit
preview creation.

## Cheap layout regression testing

Do not diagnose ordinary layout overflow with repeated screenshots. Export
logical bounds/invariants from the affected Slint component and exercise them
with the headless testing backend. The dashboard action test uses:

- a 780..1100 logical-pixel boundary sweep in 13px steps;
- English and Ukrainian strings;
- fractional compositor scales `1.0, 1.25, 1.5, 1.75, 2.0, 3.0`;
- independent application text scales `0.85..1.5`;
- arbitrary and standard viewport pairs.

Keep the matrix pairwise instead of taking the full Cartesian product. Assert
container/content containment and sibling non-intersection from logical
bounds; use one screenshot only when the semantic contract passes but the
paint still looks wrong.

## Update restart handoff

Automatic update checks default to 1440 minutes. GUI-config revision 1
one-time migrates the pre-release saved interval to that daily default; a
choice made after migration remains persistent.

The in-app updater invokes the root installer with `--skip-gui-restart`, then
the user-session GUI owns the restart. Never `exec()` the multithreaded Slint
process in place. Launch the newly installed GUI as a transient user-systemd
service with the old PID, quit the old event loop, wait for that PID, stop the
exact `dev.legionix.Tray` owner from the same session bus, and only then acquire
the new GUI/tray singletons. The tray itself also needs a separate transient
user service: `setsid` changes the process/session group but does not escape a
Plasma/GNOME application cgroup, so the desktop may reap it with the old GUI.
The root installer must drop privileges only to invoke `systemd-run --user`;
launching the GUI directly through `runuser` creates a background logind
session, which makes the next polkit update request lose the active-session
authorization and fall back to a nonexistent `/dev/tty`.

### Segdigits font

Custom rounded "7-segment style" digit rendering. Segment thickness stays
proportional instead of being capped at 2px, and strokes use round caps so
large tray variants do not become spindly. Character widths are represented
by the `width_per_h` ratios above. Do NOT use TTF here: the dependency and
font-loading cost are unnecessary for a frequently regenerated icon.

### The atomic OBSERVED_MAX_RPM костиль we removed

At one point the tray used `AtomicU32::new(3000)` + `fetch_max` on each
render to track the highest RPM seen this session, then normalise
against that. This "worked" in that the arc eventually filled fully,
but only AFTER the fan hit its max at least once per session — first
boot had a wrong ceiling.

Replaced with the global ceiling decoded from all declared
`LENOVO_FAN_TABLE_DATA` instances. Zero session heuristics.

If you ever see `AtomicU32` in `render.rs` again, revert — it's a
regression.

The 3-second tray loop uses `sensors::tray_sample()`, not the full dashboard
snapshot. It reads CPU temperature, fan RPM, CPU frequency and package power;
the fan-table ceiling is cached for 60 seconds (10-second retry after
failure), while firmware attributes used for active-preset matching refresh
every 30 seconds. Profile/menu state remains live on every loop.

### Tray profile automation

The tray supports transition-only AC rules and first-match process rules. It
does not continuously enforce a profile: an explicit menu choice suppresses
every currently matching process rule until the process exits, and remains in
force until a later AC edge. Manual intent advances an epoch before its request
is queued; automatic requests prepared by older ticks are cancelled even when
thread scheduling puts them behind the click in the FIFO.

Process discovery is restricted to the current UID. The full `/proc/PID/exe`
basename is preferred, argv[0] is the fallback, and `comm` remains an alias for
compatibility. The PID directory UID and stat starttime are checked before and
after reading names so a recycled PID cannot trigger another process's rule.

Custom transitions never guess a fallback preset. The tray supplies an exact
preset plus the last explicitly applied and verified custom fan curve. The
daemon validates the entire request before changing the profile and applies
profile, tunables, and curve under one hardware-mutation lock. Missing,
duplicate, malformed, skipped, clamped, or failed tunable outcomes make the
operation incomplete; the daemon attempts rollback and the tray retries or
reverts instead of declaring the rule active. Failed AC transitions remain
pending until success, a newer AC edge, or explicit manual intent.

Confirmed manual GUI/tray choices are also the only source for the persisted
startup target. The tray compares that target with fresh read-back once per
Linux boot. A stock-profile match needs no write; Custom is satisfied only by
the exact effective preset. Drift is restored through the same complete daemon
transaction. Failure leaves the prior snapshot in place and records the
attempt for this boot instead of issuing another write every refresh tick.

## Fan curve editor (Performance page)

Rust collapses the validated V3 firmware records into one ten-element
presentation model before Slint sees them. Each row contains exactly: ordinal
`1..10`, editable firmware level, CPU threshold and GPU threshold. CPU uses
`40,45,50` from the active `(fan 1,sensor 1)` prefix and
`67,72,76,80,83,88,92` from `(fan 1,sensor 4)` after the `127` sentinel; GPU
uses `53,53,53,53,56,59,63,68,74,74` from `(fan 2,sensor 5)`. Raw tables, RPM
arrays, source rows and `127` never cross the Slint boundary.

The chart positions points by ordinal, so all nine horizontal intervals are
equal; temperatures are tooltip metadata and never affect geometry. Each
tooltip contains exactly two rows in CPU-then-GPU order. The pressed point owns
pointer capture and remains the tooltip anchor for the whole drag, avoiding
hover retargeting, lagging animation and flicker. Non-decreasing curve
normalization keeps stage edits synchronized. Unknown/malformed layouts keep
the ten ordinal/level rows but expose no invented CPU/GPU temperature.

Dragging edits only the local preview. Firmware writes happen after an
explicit Apply action. A custom curve is valid only in the exact `custom`
platform profile: outside it, the editor explains the requirement and the
button says that it will switch to Custom and apply. The GUI performs the
verified profile transition first, restores the complete active preset because
the transition may reset tunables, then applies the curve. Partial preset
restoration is surfaced instead of silently leaving stale UI state. The daemon
re-checks the exact profile under the hardware-mutation lock before method 5.
A failed profile switch must not attempt the curve write. If the switch
succeeds but the curve write fails, the dirty preview is preserved for retry
and the UI re-reads the authoritative current profile.

The starter-curve action changes the preview to
`[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]`. It is NOT firmware's default (we don't
know firmware's default) and still requires Apply.

### Why Legionix requires Custom

Lenovo Legion Toolkit is the closest public analogue for the newer Lenovo
WMI/GodMode path. It explicitly limits fan customization to Custom, and its
Apply flow switches to `GodMode` before writing `FanTableInfo`
([FAQ](https://github.com/BartoszCichecki/LenovoLegionToolkit/blob/63c173024495bae37283e247f11953a09f79ba11/README.md#L471-L473),
[Apply implementation](https://github.com/BartoszCichecki/LenovoLegionToolkit/blob/63c173024495bae37283e247f11953a09f79ba11/LenovoLegionToolkit.WPF/Windows/Dashboard/GodModeSettingsWindow.xaml.cs#L102-L138)).

LenovoLegionLinux can overlay custom curves on Quiet, Balanced and Performance
through its different direct EC/hwmon path. Those curves are not native parts
of the stock profiles: firmware reloads its defaults on a mode change, so its
daemon keeps per-mode presets and writes them again
([write path](https://github.com/johnfanv2/LenovoLegionLinux/blob/7c19579d13ce686cf1e237699b9a78e80d03c977/python/legion_linux/legion_linux/legion.py#L940-L963),
[daemon presets](https://github.com/johnfanv2/LenovoLegionLinux/blob/7c19579d13ce686cf1e237699b9a78e80d03c977/README.md#L678-L693)).
Do not generalize that behavior to method 5. A future non-Custom path needs a
separate model capability, verified write/read-back in every advertised mode,
and explicit reapply semantics after every profile transition.

## Performance preset editor

Creating a preset can use either the current slider values or validated
firmware-declared defaults from a stock platform profile. The same stock
source picker can load values into the current editor; Save then updates the
selected preset. Save merges the full selected baseline first, including
temporarily hidden dGPU attributes, then lets visible manual slider edits win.
The editor tracks which preset actually owns the loaded rows separately from
the ComboBox selection: Save, Reset, stock-source loading and Apply stay
unavailable during the 300 ms selection debounce, and Rust validates the same
target before persisting. This prevents values from preset A being written
into a newly selected preset B.

Selection, editor ownership and active hardware intent are three separate
states. Selecting a preset previews both its stored tunables and its stored
fan curve; it never changes `Store.active`, writes hardware, or emits a
routine status toast. Entering the page selects the firmware-effective preset
when one exists. The accented Apply icon in the top toolbar sends the complete
visible editor state through
`ApplyProfileState(custom, attrs, verified_curve)`. The daemon re-reads the
whole requested attribute bundle, exact profile and optional verified curve
before returning `applied=true`; only that strict response may move
`Store.active`. Save remains a config-only operation, so it appears only for
actual editor changes or a pending stock baseline and is independent from
Apply. Reloading the preset store preserves a still-valid selection/editor
instead of snapping both back to the active name.

The Performance toolbar keeps frequent actions (Apply, New, stock source,
Reset and Save) visible and moves rename/clone/import/export/delete into one
overflow menu. Preset dialogs use the available toolbar width; their
ComboBoxes fill the content area and long localized firmware-source labels
wrap or expand rather than relying on a fixed 300 px popup.

When the platform profile is exactly `custom`, Overview shows a second Preset
row immediately below Power Mode. Choosing a different entry applies its
persisted, currently supported attributes through the same strict transaction
as the Performance Apply icon. Temporarily unavailable attributes remain in
the stored preset and can be restored by a later reapply when their firmware
endpoints return.

Selecting Custom from another platform profile is the same full preset
operation rather than a bare profile switch: Legionix resolves the last
explicitly selected preset (or the seeded Default), then applies Custom,
tunables and its optional verified fan curve atomically. An empty neutral
Default still establishes and verifies the Custom profile; zero tunables do
not turn the action into a no-op.

Partial captures expose only known validated attributes and are labelled
accordingly. Baseline fan RPM/threshold tables are evidence, not editable
method-5 levels, and are never converted into a preset curve.

Preset cloning deep-copies tunables and optional user fan settings under a new
name, selects the copy for review, and performs no hardware write. Renaming
preserves the full payload and moves the persisted active marker only when the
renamed preset was already active.

## Installer flow (`dist/install.sh` + `legionix-gui`)

### Remote self-refresh and local packages

Every invocation of the installer re-fetches the latest install.sh from
the gist before running. Reason: users update infrequently, bugs fixed
in the gist should propagate immediately. Guard: `LEGIONIX_INSTALLER_FRESH=1`
env var breaks recursion after the first exec.

```bash
if [ "${LEGIONIX_INSTALLER_FRESH:-}" != "1" ]; then
    self=$(mktemp --suffix=.sh)
    curl -fsSL "$BASE/install.sh" -o "$self"
    chmod +x "$self"
    if [ "$(id -u)" -ne 0 ]; then
        exec pkexec env LEGIONIX_INSTALLER_FRESH=1 "$self" "$@"
    fi
    exec env LEGIONIX_INSTALLER_FRESH=1 "$self" "$@"
fi
```

Non-root callers auto-elevate via pkexec. `pkexec` strips env vars by
default — we explicitly pass `LEGIONIX_INSTALLER_FRESH=1` via `env`.

`--local-package ABS_PATH CUSTOM_VERSION` is the explicit exception: it uses
the caller-prepared package without fetching the gist, but keeps the same
binary/dist/daemon/DKMS lifecycle. The custom version must contain a
`-local.` prerelease marker. A non-root CLI invocation re-executes the exact
root-owned `/usr/local/bin/legionix-installer` through the dedicated
`dev.legionix.install-local` polkit action; active local users need neither an
external `sudo` nor an external `pkexec` wrapper.
`scripts/install-local-build.sh <label>` builds
the workspace with an identity such as
`0.3.59-local.fan-e2e.gee0c2e0[.dirty]`, packages it, and invokes the installed
updater through its dedicated polkit action. The local lifecycle also replaces
the installed CLI installer, allowing installer-contract changes to bootstrap
on their first local package; an official invocation still self-refreshes from
the rolling source before use. Official `0.3.59` sorts above the same-base
local prerelease, so development builds cannot mask releases.

The local builder hashes every tracked and relevant untracked input under
`Cargo.toml`, `Cargo.lock`, `crates/`, and `dist/` before and after Cargo
finishes. If another session edits the shared worktree during the build, the
script aborts before packaging. This is a provenance boundary, not an
optimization: without it, an older `target/release/legionixd` can be copied
beside newer service and DKMS sources and all of them can receive one misleading
local version label.

Test fixtures must not use only `process::id()` plus a wall-clock nanosecond as
their directory identity. Rust tests in one binary share a PID, and the
platform clock can return the same timestamp to parallel tests. This produced
false “ambiguous firmware-attributes instances” when two fixtures merged.
Use a process-local atomic sequence (or a real temporary-directory primitive)
and retain the normal parallel test run; `--test-threads=1` is only a
diagnostic proof, not the fix.

### `ExecStartPre` and mixed-build failure signature

`legionixd --gpu-reconcile-boot` is a bounded one-shot command. It runs the boot
guard, logs the result, and must return before startup inventory, D-Bus name
acquisition, telemetry, or the daemon's pending loop. The system unit wraps it
in a 12-second `timeout` with a one-second forced-kill grace and ignores a
failed/timed-out recovery; the whole service start is capped at 15 seconds.
Recovery must never trap the display manager behind a daemon restart loop. A
pre-start process that logs the full diagnostic inventory or announces that it
is serving `dev.legionix` is not a slow guard but the wrong binary/control flow.

One local update exposed this exact sequence:

1. Cargo produced `target/release/legionixd`.
2. Another session added the one-shot argument branch after that artifact's
   timestamp but before package staging.
3. The package combined the old daemon with the new
   `ExecStartPre=/usr/local/bin/legionixd --gpu-reconcile-boot` unit.
4. The old binary ignored the argument, entered the normal daemon loop, and
   systemd killed it at `TimeoutStartSec=15s`.
5. Because the installer restarts the daemon before its DKMS phase, the update
   stopped with new userspace files on disk and the previous bridge still both
   installed and loaded.

Diagnose this as a mixed-source partial update. Compare source and artifact
timestamps/hashes, inspect strings or behavior in the prepared and installed
daemon, and compare disk/live bridge identities independently. Do not increase
`TimeoutStartSec`: that only hides the wrong control flow. The external timeout
is defense in depth for a stuck `modprobe`/`udevadm`, not a substitute for the
one-shot dispatch. Re-run a stable source build; the input-digest gate now
prevents recurrence.

### The tarball asset

`legionix-latest-x86_64.tar.zst.b64` in the gist. Base64-encoded because
gist API refuses binary uploads. Decoded + zstd-extracted at install
time. `tar --zstd` is standard on util-linux ≥2.32 (all mainstream
distros since 2020).

### DKMS install (kernel bridge)

See `02-bridge-kernel-module.md` for details. Installer emits progress step 6
whether it does or skips DKMS. It reuses an exactly matching installed
payload, otherwise stages a composite-hashed version beside the working
registration and performs a verified on-disk replacement with rollback. It
then compares the resident bridge's source-hashed `MODULE_VERSION` (or legacy
`srcversion`) with the resolved on-disk module. A mismatch triggers a normal,
never forced unload/load plus identity read-back. Only a busy unload, failed
load, or mismatched read-back emits `##REBOOT_REQUIRED:kernel_bridge`.

### Step markers for GUI live progress

`install.sh` emits machine-readable markers before each phase:

```
##STEP:1/8:step_download
##STEP:2/8:step_extract
##STEP:3/8:step_binaries
##STEP:4/8:step_dist       # only on install/update
##STEP:5/8:step_daemon
##STEP:6/8:step_dkms       # or step_dkms_skip without dkms/kernel headers
##STEP:7/8:step_caches
##STEP:8/8:step_done
```

Format: `##STEP:<N>/<T>:<i18n_key>`. GUI parses stdout+stderr
line-by-line, matches the pattern, and translates the key via
`t!(format!("installer.{key}"))`. Everything else lands in the rolling
log. Optional degraded outcomes additionally emit `##WARN:<kind>`; GUI keeps
restart available but renders an amber “installed with warnings” verdict
instead of full success. A changed-payload DKMS build/install/read-back
failure remains a non-zero, partial-update failure. A resident bridge that
could not be safely reloaded emits `##REBOOT_REQUIRED:<reason>`, which is
parsed separately from warnings and hidden from the human log. A successful
verified reload does not require reboot.

### GUI installer dialog

`crates/legionix-gui/ui/components/installer-progress-dialog.slint`:

- Modal overlay (`background: #00000090`).
- Card: title with pulsing status dot, step counter `N/T · label`,
  animated progress bar, log tail in dark-inset ScrollView.
- The journal owns wheel/touchpad input explicitly because Fluent
  `ScrollView` does not reliably retain it when both native scrollbars are
  disabled. Input is clamped to the journal viewport and never bubbles to the
  page behind the modal; the visible high-contrast thumb owns pointer drag.
- Auto-follow is a reactive viewport binding to the laid-out log text height,
  while manual review uses a separate explicit offset. The wheel overlay and
  custom thumb own all mutations, so Slint's Flickable never breaks that
  binding. Scrolling away from the bottom disables follow until the user
  returns there.
- The headless GUI regression test dispatches real Slint wheel events against
  the exported journal geometry and verifies bottom-follow, manual history
  review, and follow restoration without screenshots or a live installer.
- Buttons: application "Restart now" (primary) + "Later" on ordinary success;
  explicit system "Reboot now" + "Reboot later" when the kernel bridge marker
  was received; "Close" on failure (nothing while running).

### Piped child, live parsing

`app.rs` spawns pkexec with `Stdio::piped()` on stdout+stderr, two
reader threads each doing `BufReader::new(io).lines()`, ingesting each
line via `weak.upgrade_in_event_loop`. The event loop serialises all
UI mutations — no locks needed.

`child.wait()` runs after both reader threads join. Exit success/fail
drives the `installer_finished` + `installer_ok` state.

### Restart flow

For an ordinary update, `installer-restart-now` launches the freshly installed
GUI as a detached supervisor, then quits the old event loop. For a successful
update carrying `##REBOOT_REQUIRED:kernel_bridge`, the same user-facing action
is relabelled as a system reboot and calls `systemctl reboot`; an
application-only bounce cannot activate the replaced module.

## Header profile badge (clickable profile dropdown)

The header shows the active preset name + a colored dot for the platform
profile. Click opens a dropdown of all presets — click one, it applies
and closes.

Implementation: `TouchArea` wraps the badge; on click, a `PopupWindow`
positioned below with a scrollable list of `Preset` rows. Each row
uses the SAME apply-preset callback that the Performance page uses —
one source of truth.

## Overview GPU capability layout

The Overview GPU section is visible when firmware working-mode choices or a
detected dGPU are present. Do not gate the whole section on
`gpu_working_modes`: a bridge may safely expose GPU telemetry and dGPU
consumers while withholding a mode transition endpoint. The mode selector is
conditional on its own advertised list. Destructive directions (module unload
and enabling the startup blacklist) require trustworthy firmware/display
evidence; recovery directions (module load and removing the blacklist) remain
available.

Firmware policy and current runtime state use separate labels. `iGPU-only`
must not imply the NVIDIA device is already unbound or in D3; when it remains
driver-bound and active the card shows that mismatch and the recovery hint.
Optional `nvidia-smi` values never decide the status label.
Runtime PM is tri-state: `active`/`resuming`, `suspended`, or
changing/unavailable. Transitional or unknown values must not be called
“Suspended”.

The overview telemetry layout gives CPU its own row and places GPU cards in a
separate row. GPU action rows put their title/control on one line and wrap the
description below it; long localized descriptions must not compete
horizontally with fixed-width ComboBoxes or switches.

The Graphics page groups NVIDIA driver lifecycle controls in one section:
**Current session** owns reversible module load/unload, while **Future boots**
owns the persistent modprobe blacklist. Manual compositor/iGPU session pinning
is not exposed: the login guard derives the viable display owner and still
heals legacy or foreign overrides. Firmware dGPU power-off remains a separate
capability-gated action.

## Uncommitted UI patterns (what to reuse vs avoid)

**Reuse:**

- Rectangle-based custom progress bars — Slint's `Slider` and `SpinBox`
  don't compose cleanly into read-only progress.
- `for x in [ literal ] : Widget` — for popover menus.
- Piecewise sizing formulas — the tray showed us they work well.
- `Timer { interval: X; running: gate; triggered => ... }` — cheaper
  than driver-owned polling.

**Avoid:**

- Global mutable state in Slint (e.g. `global Foo { in-out property ...}`
  works but complicates data flow). Prefer Rust-side state pushed to
  `in property`.
- Complex layout math with `x/y` bindings across siblings — Slint's
  layout algo doesn't guarantee re-evaluation order. Use
  `HorizontalLayout` / `VerticalLayout` where possible.
- Deep nesting of PopupWindow — one level works, two nested popups get
  weird focus behaviour.
