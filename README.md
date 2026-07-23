# legionix

Control Lenovo Legion laptops on Linux: platform profiles, firmware tunables
(temperature/power limits, GPU cTGP) and telemetry — through the in-tree
`lenovo-wmi-*` kernel drivers. Ships an optional DKMS bridge module for
accurate fan RPM on kernels older than 7.2, where the mainline
`lenovo-wmi-other` driver doesn't yet expose fan hwmon.

## What it does

- **Platform profiles** — switch between Quiet, Balanced, Performance and
  Custom (plus Battery Saver / Max Performance on models that expose them),
  from the CLI, the GUI or the tray.
- **Firmware tunables** (active in Custom on AC) — CPU sustained / burst /
  peak / cross-load power limits, CPU and GPU temperature caps, GPU cTGP
  and dynamic boost. Reads range from the firmware and clamps writes.
- **Presets** — save and apply named sets of tunables, import backups from
  Lenovo Legion Toolkit, export/share as JSON. GUI auto-loads presets on
  selection and can update a preset in-place when firmware clamps values.
- **Battery** — charge %, live rate (W, signed for charge / discharge),
  current + design capacity, cycle count, health, voltage. Conservation
  mode (80 % cap) and Rapid Charge toggles where supported.
- **System toggles** — Fn Lock and hardware camera privacy.
- **Live telemetry** — CPU / GPU temperature, clock, power (via RAPL /
  amdgpu), utilisation, NVMe temperature, RAM usage, and true fan RPM via
  the DKMS bridge (with `yogafan`/level fallback on older machines).
- **Tray icon** — CPU temperature inside a fan-speed gauge that recolours
  per power mode, right-click menu with the profile list, two-line hover
  tooltip.
- **Quality of life** — GitHub rolling-release auto-updates, autostart at
  login, dark / light / auto theme, five font sizes, English / Ukrainian UI.

## Components

- **`legionix-core`** — sysfs access layer: platform profiles
  (`/sys/class/platform-profile`), firmware attributes
  (discovered `lenovo-wmi-other-*` instance), hwmon sensors, presets.
- **`legionix`** — CLI: `status`, `profile`, `attr`, `preset list|show|save|apply`,
  `import` (Lenovo Legion Toolkit backup), `battery`.
- **`legionixd`** — system daemon on D-Bus (`dev.legionix`), authorization via
  polkit: an active local session manages settings without passwords. The CLI
  and GUI route writes through the daemon and fall back to direct sysfs (root)
  when it is not running.
- **`legionix-gui`** — the desktop app. At-a-glance dashboard of CPU/GPU
  temps, load, clocks and fan RPM. One-click power-mode switching (Quiet /
  Balanced / Performance / Custom). Full firmware tuning on Custom — power
  limits, temperature caps, GPU TGP — with named presets you can import
  from Lenovo Legion Toolkit backups and share as JSON. Battery view with
  charge, health, capacity, cycles and live discharge rate. Tray icon with
  CPU temp + fan gauge and a right-click profile menu. Auto-updates from
  GitHub. Dark and light themes, English / Ukrainian.

## Requirements

- Kernel with the in-tree `lenovo-wmi-*` drivers (roughly 6.14+).
- `polkit` and a system D-Bus (present on any desktop install).
- For the tray on GNOME: the *AppIndicator and KStatusNotifierItem Support*
  extension (KDE supports it natively). The app warns in-window if no tray host
  is found.
- Optional (for accurate fan RPM on kernels < 7.2): `dkms` package + the
  kernel headers matching your running kernel (e.g. `linux-headers`).
  The installer builds and loads `legionix-wmi-bridge` automatically; if
  either is missing it prints a warning and everything else keeps working.

## Install from a GitHub build

No need to compile — grab the latest binaries from the **rolling-release**,
which is rebuilt on every push to `main`.

**One-liner install** — fetches `install.sh` from the unlisted distribution
gist and pipes it to sh. The script itself downloads the rolling-release
tarball and installs into `/usr/local/bin` + standard system paths; a
`pkexec` prompt will appear to authorise the write.

Inspect the script first:

```sh
curl -sSL https://gist.githubusercontent.com/ooliynyk/a5ee12fa3dec39b36de616b653c109aa/raw/install.sh | less
```

Then run it:

```sh
curl -sSL https://gist.githubusercontent.com/ooliynyk/a5ee12fa3dec39b36de616b653c109aa/raw/install.sh | sh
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
- Fan curves use the known Lenovo `Fan_Get_Table` / `Fan_Set_Table` ABI with
  fixed layouts, range checks, serialization and read-back. Legionix never
  issues guessed raw EC/WMI methods or buffers.
- `legionix-wmi-bridge` (in `dist/legionix-wmi-bridge/`) is a small kernel
  module that calls `wmi_evaluate_method` against the Lenovo Gaming AMD
  `DC2A8805` GUID and publishes fan RPM through the standard hwmon
  interface. It doesn't own the WMI device — the in-tree `lenovo-wmi-other`
  driver keeps its firmware-attributes intact — so the two coexist.
  On kernel 7.2+ the mainline driver ships the same feature; the DKMS
  install skips itself there via `BUILD_EXCLUSIVE_KERNEL`.
