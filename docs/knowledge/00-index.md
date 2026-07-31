# Legionix knowledge base

**Purpose.** This repository knowledge base captures what we discovered about
the hardware, Lenovo Legion WMI firmware, driver-level dGPU control on Linux,
and the non-obvious UI/UX plumbing that took multiple iterations to get right.
It is versioned with the code so contributors and coding agents share the same
constraints and do not repeat unsafe experiments.

## When to consult this

- Before touching anything under `dist/legionix-wmi-bridge/` (kernel
  module ACPI/WMI code — read `02-bridge-kernel-module.md` first).
- Before adding a new dGPU-off strategy or session-primary tweak (read
  `03-dgpu-lifecycle.md` and `04-session-and-compositors.md`).
- Before extending the installer, tray, or Slint dialogs (read
  `05-ui-and-installer.md`).
- When a design instinct says "let's just X" — check
  `06-alternatives-tried.md` first, we may already have burnt on it.

## Files

| # | File | What it covers |
|---|------|---------------|
| 01 | [hardware-and-firmware.md](01-hardware-and-firmware.md) | Legion Slim 5 14APH8 topology, EC/BIOS state, validated Lenovo WMI ABIs, data-block layouts, battery charge modes and instance discovery |
| 02 | [bridge-kernel-module.md](02-bridge-kernel-module.md) | `legionix-wmi-bridge` DKMS module — why it exists, sysfs endpoints, ACPI object type handling, DKMS packaging notes |
| 03 | [dgpu-lifecycle.md](03-dgpu-lifecycle.md) | Full Nvidia dGPU story: runtime unload, PCI power-state, firmware iGPU-only mode, boot blacklist, consumer processes, PCI-fallback discovery |
| 04 | [session-and-compositors.md](04-session-and-compositors.md) | Wayland/X11 detection, session/seat facts, and the compositor lifecycle: what a wrapper-supervised compositor replacement actually costs, which clients survive it, why unit `Environment=` needs a fresh session, and the eight-way remedy table for an output left programmed after an unplug |
| 05 | [ui-and-installer.md](05-ui-and-installer.md) | Slint 1.17 caveats, tray icon piecewise sizing, installer live-progress protocol, i18n patterns |
| 06 | [alternatives-tried.md](06-alternatives-tried.md) | Dead-ends: PGID kill, hardcoded RPM ceiling, session-tracking observed-max, KDE-only compositor restart, direct rmmod without pre-flight, etc. |
| 07 | [no-runtime-heuristics.md](07-no-runtime-heuristics.md) | Hard rule: never guess with `if value < threshold: transform` magic; decode by documented firmware convention. Audit patterns + acceptable fallbacks. |
| 08 | [bios-static-analysis.md](08-bios-static-analysis.md) | BIOS image provenance, limits of static `_WDG` analysis, runtime CapData authority, and portable firmware capability boundaries |
| 09 | [gamezone-wmi-interface.md](09-gamezone-wmi-interface.md) | Complete published GameZone WMI method/data/event schema, native Linux 7.1 vs 7.2 coverage, live 14APH8 inventory and the endpoint-by-endpoint DKMS replacement matrix |
| 10 | [gpu-display-routing-82y5.md](10-gpu-display-routing-82y5.md) | Exhaustive 82Y5/MACN38WW GPU-route evidence: Windows/EFI diff, BIOS `Graphics Device`, live DRM topology, KDE recovery, experimental kernel transaction, 7.2 and updater provenance |
| — | [models/](models/) | Per-model compatibility test reports (one page per tested chassis): firmware identity, capability matrix, divergences and their fixes. First entry: [16aph8-82y9.md](models/16aph8-82y9.md) |

## Golden hard rules

- **Never issue guessed or unknown raw EC/WMI calls.** The historical hard
  freezes came from invoking Lenovo firmware methods with incorrect method
  IDs or buffer layouts, not from Legion fan control as a feature. The known
  `Fan_Get_Table` / `Fan_Set_Table` path is supported when the exact ABI is
  used, inputs are validated, mutations are serialized, and firmware
  read-back confirms the result. Do not generalize the old crash report into
  a ban on the Legionix fan-curve editor.
- **Never reuse the user's `gh` token** for CI secrets, gists, or
  binaries. Broader blast radius = no.
- **Human-style commits.** Use a terse natural subject line without automated
  attribution trailers.

## Big picture — what legionix is

Rust workspace, ~10 crates. Compiles to four binaries:

- `legionix` — CLI (rare, mostly for debugging + attribute writes).
- `legionixd` — root-side D-Bus service on `dev.legionix` (zbus + polkit)
  that owns every privileged write: firmware attributes, kernel-module
  requests and `/etc/modprobe.d/legionix-nvidia-blacklist.conf`. It writes no
  display routing of any kind.
- `legionix-gui` — Slint 1.17 desktop app. Talks to `legionixd` via D-Bus and
  reads sensors directly from sysfs. It observes the display topology and
  never steers it.
- `legionix-tray` — separate binary. StatusNotifier tray via `ksni 0.3`.
  Dynamic RPM/temperature icon has native pixel-fitted recipes for every
  advertised SNI size (16..256px); finished bitmaps are never scaled.

Supplemental firmware WMI access lives in a DKMS module,
`dist/legionix-wmi-bridge/`, published as sysfs on
`/sys/devices/platform/legionix-wmi-bridge/`. Mainline support is evaluated
per endpoint. Kernel version, module presence, product year and DMI model are
not capability gates.

## How the knowledge here was earned

Everything in these files is a scar. We did not read most of it from
documentation — most of it was:

1. Read LenovoLegionLinux (LLL) Python source to guess WMI method IDs.
2. Write kernel-module code, load it, watch dmesg.
3. See the sysfs value make no sense (see: 6400 vs 64).
4. Try alternative approach, watch the dGPU stay powered.
5. Learn one more constraint about firmware / compositor / kernel.
6. Re-write, ship, break something else, learn that too.

Preserve this hard-won context. Don't let a future session repeat the
loops.
