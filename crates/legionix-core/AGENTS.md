# legionix-core — contract

Sysfs/firmware access layer + shared state. No UI, D-Bus, or transport code.

## Owns

- Platform profiles (`/sys/firmware/acpi/platform_profile`).
- Firmware attributes (discovered `lenovo-wmi-other-*` instance): list,
  ranges, clamped writes.
- Hwmon sensors (CPU/GPU/NVMe temps, fans incl. the DKMS bridge), battery.
- Preset store, `GuiConfig` (`~/.config/legionix/gui.json`), i18n (`locales/`).

## Local contracts

- **Writes**: clamp to the firmware-reported `[min..max]` before writing;
  read back after; return the read-back value, not the requested one.
- **Standard firmware profiles**: tune only exact records returned by the
  bridge's complete, allowlisted VALID+GET+SET inventory. Validate the whole
  batch before writing and roll back earlier records after any later failure;
  never switch the active profile as a side effect.
- **`GuiConfig`**: atomic write (tmp + rename); every new field gets a
  `#[serde(default = ...)]` so old configs keep loading; unknown string
  values must degrade to the default at the read site, never panic.
  Custom automation targets may carry an exact named preset; non-Custom
  targets discard preset names, and legacy profile-only entries remain valid.
  A named preset's validated fan table travels only through the complete
  Custom profile transaction. Startup profile intent is populated only by a
  confirmed manual GUI/tray action; passive read-back never becomes intent.
  Its boot marker makes restoration one-shot rather than continuous.
  Tray artwork values live in `TRAY_ICON_STYLE_VALUES`, shared with Settings.
  Persist the stable string, never the selector index; explicitly retired or
  unknown artwork resolves to the documented default rather than another
  arbitrary style.
- **Preset store**: loading an empty store must seed and persist an active
  `Default`. Prefer the current tunable snapshot; if inventory is unavailable,
  use an empty neutral payload rather than guessed firmware defaults.
  A preset may carry an optional canonical `#RRGGBB` tray accent; invalid or
  absent values degrade to the tray's Custom-profile default and never affect
  the hardware payload.
- **Locales**: every new key lands in BOTH `locales/en.yml` and
  `locales/uk.yml` in the same change, proven by the key-set equality test in
  `i18n.rs` — prose alone already let `auto_apply_preset_desc` survive in
  `uk.yml` with no `en` counterpart and no caller. Keep `build.rs` locale dependencies
  complete so editing either translation invalidates Cargo's generated i18n
  output without requiring a clean build.
- **No process assumptions**: core is linked into CLI, daemon, GUI and tray —
  no blocking prompts, GUI deps, or session-bus requirements.
- **Telemetry versus inventory**: high-frequency snapshots never walk
  `/proc/*/fd`. Explicit full-status refreshes may inventory dGPU consumers;
  hardware/process mutations must independently perform a fresh, fail-closed
  HAL scan immediately before acting.
- **dGPU application identity**: detailed holder inventory groups only through
  a bounded, same-UID parent chain ending at a proved session boundary, and
  eligibility additionally requires an exact caller-owned `app.slice`
  membership. Its stable token is boot ID + root PID + process start time +
  UID. Missing, foreign, root-owned, ambiguous and caller holders remain
  visible only by coarse name and protection reason. A positively proved
  same-UID `SessionOrSystemProcess` may additionally expose only its root PID
  plus holder PID/name pairs for read-only diagnostics; it never exposes
  identity, start time, executable, argv, cgroup or open nodes and is never
  eligible. PGID and SID are not application identity.
- **Physical battery identity**: laptop charge status must ignore
  device-scoped peripheral batteries (`scope=Device`). Never combine BAT0
  energy/rate with a mouse or keyboard battery's status.
- **Fan identity survives telemetry**: preserve the selected hwmon source,
  channel, driver `fanN_label` and known firmware capability ID. Keep the
  legacy RPM array for wire compatibility, but never derive CPU/GPU from its
  position. Prefer an explicit driver role; the compatibility bridge may use
  only exact capability-backed IDs `0x04030001/02` for CPU/GPU.
- **GPU domain**: `gpu/` holds pure logic over the ports in `gpu/ports.rs`;
  `gpu/adapters.rs` is the only place those ports meet sysfs. The domain owns
  three rules: firmware decides whether a working-mode transition is accepted
  (no product gate before a write), gates exist only for actions the product
  performs itself (driver unload, boot blacklist), and every user-visible
  statement is an `Advisory` derived from observed evidence in
  `gpu/advisor.rs`. Transition effects come from the documented firmware
  table in `gpu/mode.rs`, never from runtime guessing. A mode request that
  needs a restart records `/var/lib/legionix/gpu-expectation`
  (`version=1`, additive fields only) purely as post-boot evidence; it never
  re-applies anything.
- **Profile-state domain**: `profile_state/` owns the complete Custom-profile
  transaction over ports: validate the requested payload, capture rollback
  state, switch profile, apply tunables before the fan curve, verify every
  authoritative read-back, and roll back tunables → curve → profile on any
  incomplete result. Transports may serialize this use case and invalidate
  presentation caches, but must not reimplement or split its policy.
- **Learned capabilities persist**: verified stable write-support verdicts
  belong in `GuiConfig.learned_capabilities`; transient transport/daemon
  failures must not become permanent unsupported flags.

## Verification

`cargo check -p legionix-core && cargo test -p legionix-core`
