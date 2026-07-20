# legionix

Control Lenovo Legion laptops on Linux: platform profiles, firmware tunables
(temperature/power limits, GPU cTGP) and telemetry — through the in-tree
`lenovo-wmi-*` kernel drivers. Optionally uses `acpi_call` to read accurate
fan RPM (the `yogafan` hwmon driver floors low speeds on some models).

## Components

- **`legionix-core`** — sysfs access layer: platform profiles
  (`/sys/class/platform-profile`), firmware attributes
  (`/sys/class/firmware-attributes/lenovo-wmi-other-0`), hwmon sensors, presets.
- **`legionix`** — CLI: `status`, `profile`, `attr`, `preset list|show|save|apply`,
  `import` (Lenovo Legion Toolkit backup), `battery`.
- **`legionixd`** — system daemon on D-Bus (`dev.legionix`), authorization via
  polkit: an active local session manages settings without passwords. The CLI
  and GUI route writes through the daemon and fall back to direct sysfs (root)
  when it is not running.
- **`legionix-gui`** — Slint desktop app: dashboard with live telemetry,
  platform profile switching, CPU/GPU tunable sliders with presets, battery
  conservation toggle, system info — plus a tray icon showing the CPU
  temperature inside a fan-speed gauge ring, with a profile menu. English/
  Ukrainian UI.

## Requirements

- Kernel with the in-tree `lenovo-wmi-*` drivers (roughly 6.14+).
- `polkit` and a system D-Bus (present on any desktop install).
- For the tray on GNOME: the *AppIndicator and KStatusNotifierItem Support*
  extension (KDE supports it natively). The app warns in-window if no tray host
  is found.
- Optional: `acpi_call` kernel module for accurate low fan RPM.

## Install from a GitHub build

No need to compile — grab the binaries built by CI:

1. Open the repo's **Actions** tab and pick the latest green run on `main`.
2. Download the **legionix-linux-x86_64** artifact and unzip it. It contains the
   binaries under `target/release/` and the service files under `dist/`.
3. From the unzipped directory:

   ```sh
   sudo install -m755 target/release/legionix{,d,-gui} /usr/local/bin/
   sudo install -m644 dist/dev.legionix.conf   /usr/share/dbus-1/system.d/
   sudo install -m644 dist/dev.legionix.policy /usr/share/polkit-1/actions/
   sudo install -m644 dist/legionixd.service   /etc/systemd/system/
   sudo install -m644 dist/legionix-gui.desktop /usr/share/applications/
   sudo systemctl daemon-reload && sudo systemctl enable --now legionixd
   ```

4. (Optional, for accurate low fan RPM) install the `acpi_call` module — e.g.
   `acpi_call-dkms` on Arch, `acpi-call-dkms` on Debian/Ubuntu.

Launch the GUI from your app menu (*legionix*) or run `legionix-gui`; use the
CLI with `legionix status`.

## Build from source

```sh
# build deps: a Rust toolchain, libfontconfig, libxkbcommon
cargo build --release
sudo install -m755 target/release/legionix{,d,-gui} /usr/local/bin/
sudo install -m644 dist/dev.legionix.conf   /usr/share/dbus-1/system.d/
sudo install -m644 dist/dev.legionix.policy /usr/share/polkit-1/actions/
sudo install -m644 dist/legionixd.service   /etc/systemd/system/
sudo install -m644 dist/legionix-gui.desktop /usr/share/applications/
sudo systemctl daemon-reload && sudo systemctl enable --now legionixd
```

## Notes

- Firmware tunables take effect in the `custom` platform profile; the firmware
  accepts `custom` only on AC power. `preset apply` handles both automatically,
  and clamps values to the firmware-reported range.
- Fan curve tables are imported and stored for reference but never written: on
  some firmware generations the WMI fan-table path is unsafe.
