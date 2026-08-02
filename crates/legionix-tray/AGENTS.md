# legionix-tray — contract

Standalone SNI tray process. No Slint — ksni + tiny-skia, a few MB resident.

## Owns

- `render.rs` — "digits" style: full-height temperature digits +
  profile-coloured fan underline; `IconStyle` enum + dispatch for every style.
- `dial.rs` — default "dial" style: digits inside a flat fan-speed ring.
- `collection.rs` — the remaining instrument styles: Cyberdeck and Industrial
  Stencil. Each owns a distinct
  silhouette and fan vocabulary.
- `segdigits.rs` — shared glyph drawing (7-segment + integer pixel font).
- `automation.rs` — process-triggered rules (`app_profile_rules`), evaluated
  every tick. `main.rs` owns AC-transition state and the shared executor. The
  state machine must stay: transition-only (never continuously enforcing),
  manual-override-wins (suppress until the process exits), revert-on-exit,
  confirm-before-commit (a rule is "in force" only after the executor
  confirms its switch — a failed or slow D-Bus call is never read as a
  manual override; reverts use the same confirm cycle and retry while the
  automation's profile is still in place). EVERY switch — menu click, AC,
  app rule — goes through the single executor thread in `main.rs`. A manual
  click advances an epoch before enqueueing, so every automatic request from
  an older tick is cancelled even if it entered the FIFO later. App rules
  outrank AC transitions: the AC target becomes the (pinned) revert profile
  while a rule is engaged and survives a failed engage. Custom transitions
  name an exact preset and verified curve; no first-preset fallback is
  allowed. This includes menu, AC/battery, and app-rule targets; a missing
  configured preset fails before any hardware mutation. Power-source edges
  wait through a bounded firmware-settle window before applying the explicit
  rule; a newer edge or manual epoch cancels older queued work. Failed
  power-source transitions remain pending but use bounded exponential retry
  instead of issuing a hardware request on every refresh tick. Only that
  preset's currently exposed tunables enter the transaction; temporarily
  absent dGPU knobs remain stored for a later apply. The Custom parent item
  applies the active exact preset directly; a fresh empty store resolves only
  to its seeded `Default`, never to an arbitrary first user preset. The daemon
  applies profile + tunables + curve under one mutation
  lock, rejects incomplete outcome sets, and rolls back best-effort. The
  last confirmed manual GUI/tray target is restored at most once per Linux
  boot through that same complete transaction. A failed startup restore marks
  the boot attempted and takes the daemon's verified rollback path; it is
  never a periodic enforcement loop. The
  `/proc` scan is UID-filtered and starttime-revalidated against PID reuse;
  names are exe basenames (argv0 fallback) with `comm` kept as an alias.
- Icon style persists as `tray_icon_style` in core's `GuiConfig`; the tray
  re-reads it every refresh tick, the context menu writes it, and the private
  `dev.legionix.Tray1.RefreshIconStyle` session-bus method applies a
  successfully persisted GUI change immediately.
- Persisted icon identifiers and GUI order come from core's
  `TRAY_ICON_STYLE_VALUES`. Persist strings, never indices. Unknown and
  explicitly retired artwork values degrade to the default `dial`.

## Local contracts

- **Panel parity**: at 16–24px the artwork must read at the same visual
  height as neighbouring status icons — that is the reason the digits style
  exists; don't reintroduce chrome that shrinks the glyphs.
- **Ring legibility**: the ring style keeps its stroke near the canvas edge;
  temperature remains the primary signal and must stay readable at 16–24px.
- **Native sizes**: every size in `render::SIZES` is drawn at its final
  resolution; no bitmap is scaled into another size.
- **Pixel discipline at panel sizes**: strokes snap to the pixel grid
  (integer widths, parity-correct centre lines); thin strokes use butt caps
  and flush joints. Gradients are banned in tray artwork — they smear at
  16–24px. The one allowed depth device is the pixel-snapped glyph shadow
  (`render::glyph_shadow_*`): a single solid dark copy offset by whole
  pixels, which stays crisp and doubles as contrast backing.
- **State colour**: digits and the fan indicator share the same state-colour
  path — a validated per-preset accent while Custom is active, otherwise the
  profile accent, blending into alarm red between 80–92°C. Invalid preset
  colours fall back; never colour one signal without the other.
- **Profile authority**: read the active profile and advertised choices only
  through `legionix-client`'s typed platform-profile endpoint. A missing or
  incompatible daemon is unknown state that pauses automation; never create a
  local firmware/profile fallback in the tray.
- **All styles stay in sync**: a new signal (e.g. a new profile accent)
  lands in every renderer in the same change; shared bits go through
  `render::accent` / `segdigits`.
- **Collection proof**: every style must pass the deterministic size × panel
  scheme × temperature-width × fan × profile × extreme-custom-colour matrix.
  Geometry/coverage/contrast tests are authoritative when a task prohibits
  creating preview images.
- **Visual changes ship with proof**: regenerate the preview sheets
  (`cargo test -p legionix-tray --release -- --ignored writes_visual_preview_sheet`,
  outputs one `/tmp/legionix-tray-preview-<style>.png` per style) and look at them
  before committing.
- Unknown `tray_icon_style` values fall back to dial — never panic on
  hand-edited config.
- The Custom profile item includes the exact active preset as
  `Custom [name]` when one is known; the preset submenu keeps its generic
  label, and its child selection marker remains the authoritative
  applied-choice indicator.
- The tooltip prefers an explicitly identified CPU fan. If none exists it
  uses the first readable channel with a neutral/driver-provided label; it
  never calls channel one CPU by position. An identified CPU fan is rendered
  as bare `N RPM` because the tooltip row already begins with CPU; fallback
  channels retain their label. The build version lives in the tooltip only,
  never in the context menu.

## Verification

`cargo check -p legionix-tray && cargo test -p legionix-tray` + the preview
sheets above.
