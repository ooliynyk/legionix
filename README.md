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
- **`legionix-gui`** — Slint desktop app with a persistent header (device
  model, current power mode, active preset), an icon-plus-label sidebar and:
  - Dashboard — per-domain metric cards (CPU/GPU/RAM/Cooling/Battery) with
    progress bars, and quick-action toggles for power mode, battery
    conservation, rapid charge, Fn Lock and camera privacy.
  - Performance — per-attribute sliders showing setpoint + applied value
    with red/grey progress fills, firmware-clamp guard on drag, out-of-range
    warning tooltips; combo box auto-loads presets on selection; icons for
    Create / Save / Delete / Export / Import / Reset appear contextually.
    A confirmation dialog offers "Apply and update preset" when a write
    would be clamped.
  - Battery — LLT-style hero card (big charge %, status, rate) plus stat
    cells for health, capacity, cycles, voltage, model and technology.
  - System / Settings — DMI info, theme (auto/dark/light), font scale
    (5 steps), language, autostart, GitHub-release auto-updates.
  Tray icon shows CPU temperature inside a fan-speed gauge ring (colours
  adapt to light/dark tray backgrounds) with a localized two-line hover
  tooltip: stats on line 1, current power-mode `[active-preset]` on line 2.
  English / Ukrainian UI.

## Requirements

- Kernel with the in-tree `lenovo-wmi-*` drivers (roughly 6.14+).
- `polkit` and a system D-Bus (present on any desktop install).
- For the tray on GNOME: the *AppIndicator and KStatusNotifierItem Support*
  extension (KDE supports it natively). The app warns in-window if no tray host
  is found.
- Optional: `acpi_call` kernel module for accurate low fan RPM.

## Install from a GitHub build

No need to compile — grab the latest binaries from the **rolling-release**,
which is rebuilt on every push to `main`.

**One-liner install** (downloads the tarball, pipes `install.sh` to sh; a
`pkexec` prompt will appear to authorise the system-wide installation):

```sh
curl -sSL https://github.com/ooliynyk/legionix/releases/download/rolling-release/legionix-latest-x86_64.tar.gz \
  | tar -xz --strip-components=1 --wildcards '*/dist/install.sh' -O \
  | sh
```

To update an existing installation in place (replaces binaries and restarts
the daemon without re-registering config files):

```sh
legionix-installer --update
```

<details>
<summary>Manual (step-by-step) install</summary>

1. Download `legionix-latest-x86_64.tar.gz` from the
   [Releases page](../../releases/tag/rolling-release) (asset of the
   *Rolling release*), and extract it.
2. From the extracted directory:

   ```sh
   sudo install -m755 bin/legionix bin/legionixd bin/legionix-gui /usr/local/bin/
   sudo install -m644 dist/dev.legionix.conf   /usr/share/dbus-1/system.d/
   sudo install -m644 dist/dev.legionix.policy /usr/share/polkit-1/actions/
   sudo install -m644 dist/legionixd.service   /etc/systemd/system/
   sudo install -m644 dist/legionix-gui.desktop /usr/share/applications/
   sudo systemctl daemon-reload && sudo systemctl enable --now legionixd
   ```

</details>

(Optional, for accurate low fan RPM) install the `acpi_call` module — e.g.
`acpi_call-dkms` on Arch, `acpi-call-dkms` on Debian/Ubuntu.

Launch the GUI from your app menu (*legionix*) or run `legionix-gui`; use the
CLI with `legionix status`.

> The CI **Actions** tab also has a `legionix-linux-x86_64` artifact per run if
> you want the binaries from a specific commit.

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

## Limitations

- **GPU-mode switching** (iGPU-only / hybrid / discrete) is **not supported**
  in legionix.  The Legion Slim 5 14APH8 does not expose a kernel-level runtime
  MUX interface, and the BIOS firmware-attributes driver does not surface a
  `gpu_mode` attribute on current firmware (MACN38WW).  To switch GPU modes use
  one of the following manual alternatives:
  - [envycontrol](https://github.com/bayasdev/envycontrol) — CLI tool that
    manages modprobe blacklists and udev rules; requires a reboot after each
    mode change.
  - BIOS Setup (press **F2** at POST) → Configuration → GPU Mode (Hybrid /
    Discrete / iGPU Only); also requires a reboot.

  See [`docs/research/gpu-switch-linux.md`](docs/research/gpu-switch-linux.md)
  for the full investigation.
