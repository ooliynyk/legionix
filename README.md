# legionix

Control Lenovo Legion laptops on Linux: platform profiles, firmware tunables
(temperature/power limits, GPU cTGP) and telemetry — through the in-tree
`lenovo-wmi-*` kernel drivers only. No out-of-tree modules, no direct EC access.

## Components

- **`legionix-core`** — sysfs access layer: platform profiles
  (`/sys/class/platform-profile`), firmware attributes
  (`/sys/class/firmware-attributes/lenovo-wmi-other-0`), hwmon sensors, presets.
- **`legionix`** — CLI: `status`, `profile`, `attr`, `preset list|show|save|apply`,
  `import` (Lenovo Legion Toolkit backup).
- **`legionixd`** — system daemon on D-Bus (`dev.legionix`), authorization via
  polkit: an active local session manages settings without passwords. The CLI
  automatically routes writes through the daemon and falls back to direct
  sysfs (root) when it is not running.
- **`legionix-gui`** — Slint desktop app: dashboard with live telemetry,
  platform profile switching, tunable sliders with presets, battery
  conservation toggle — plus a tray icon showing the CPU temperature inside
  a fan-speed gauge ring, with a profile menu.

## Notes

- Firmware tunables take effect in the `custom` platform profile; the firmware
  accepts `custom` only on AC power. `preset apply` handles both automatically.
- Fan curve tables are imported and stored for reference but never written:
  on some firmware generations the WMI fan-table path is unsafe.

## Build & install

```sh
cargo build --release
sudo install -m755 target/release/legionixd /usr/local/bin/
sudo install -m755 target/release/legionix /usr/local/bin/
sudo install -m644 dist/dev.legionix.conf /usr/share/dbus-1/system.d/
sudo install -m644 dist/dev.legionix.policy /usr/share/polkit-1/actions/
sudo install -m644 dist/legionixd.service /etc/systemd/system/
sudo systemctl daemon-reload && sudo systemctl enable --now legionixd
```
