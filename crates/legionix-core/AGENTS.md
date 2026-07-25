# legionix-core — contract

Sysfs/firmware access layer + shared state. No UI, no D-Bus service code
(the `client` feature only provides the zbus proxy to `legionixd`).

## Owns

- Platform profiles (`/sys/firmware/acpi/platform_profile`).
- Firmware attributes (discovered `lenovo-wmi-other-*` instance): list,
  ranges, clamped writes.
- Hwmon sensors (CPU/GPU/NVMe temps, fans incl. the DKMS bridge), battery.
- Preset store, `GuiConfig` (`~/.config/legionix/gui.json`), i18n (`locales/`).

## Local contracts

- **Writes**: clamp to the firmware-reported `[min..max]` before writing;
  read back after; return the read-back value, not the requested one.
- **`GuiConfig`**: atomic write (tmp + rename); every new field gets a
  `#[serde(default = ...)]` so old configs keep loading; unknown string
  values must degrade to the default at the read site, never panic.
  Custom automation targets may carry an exact named preset; non-Custom
  targets discard preset names, and legacy profile-only entries remain valid.
  A named preset's validated fan table travels only through the complete
  Custom profile transaction.
- **Locales**: every new key lands in BOTH `locales/en.yml` and
  `locales/uk.yml` in the same change.
- **No process assumptions**: core is linked into CLI, daemon, GUI and tray —
  no blocking prompts, no GUI deps, no session-bus requirements outside the
  `client` feature.
- **Telemetry versus safety scans**: high-frequency snapshots may cache the
  expensive `/proc/*/fd` dGPU-consumer inventory for at most five seconds.
  Hardware/process mutations must bypass that display cache and perform a
  fresh, fail-closed HAL scan immediately before acting.

## Verification

`cargo check -p legionix-core && cargo test -p legionix-core`
