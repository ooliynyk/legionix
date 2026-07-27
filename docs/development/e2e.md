# Legionix E2E

Legionix has two complementary E2E environments. Do not substitute one for
the other:

| Environment | Covers | Does not cover |
| --- | --- | --- |
| Host | Real WMI/EC, kernel drivers, firmware read-back, actual thermals and dGPU state | Repeatable desktop/installer breakage without affecting the working session |
| KVM guest | GUI layout and interaction, updater/installer, autostart, tray behaviour across supported desktops | Lenovo firmware, EC, WMI, fan or GPU power controls |

For fast pixel-level layout work there is also a hardware-free browser visual
lab. It compiles the exact production `crates/legionix-gui/ui/app.slint` tree
to WebAssembly and injects deterministic mock telemetry, profiles, presets and
settings:

```sh
./scripts/run-ui-preview.sh
```

Open `http://127.0.0.1:4173`. This preview is safe for clicking every control
because it does not link Legionix core, D-Bus, HAL, sysfs or firmware code.
Use it to inspect canvas rendering at different browser sizes, languages,
themes and text scales. It complements rather than replaces native MCP
semantics and host read-back tests.

The host flow is evidence-driven: a UI transition alone is not a pass. Every
hardware-affecting scenario must confirm the daemon result and authoritative
kernel/firmware read-back, then restore its initial value.

## On-demand MCP setup

The global `legionix-ui` entry is disabled by default so ordinary Codex
sessions do not attempt an MCP connection. Start an E2E Codex session with an
explicit override:

```sh
codex --config 'mcp_servers.legionix-ui.enabled=true'
```

It is loopback-only and exists only while the development GUI is running. A
session using this override discovers the configured server automatically. Do
not add the endpoint to packaged/release builds.

## Host GUI flow

Before every live run, make the preconditions explicit:

```sh
./scripts/e2e-preflight.sh
```

An installed-build E2E must use `./scripts/install-local-build.sh <label>`
without `--skip-gui-restart`. That flag is only for the GUI updater's own
restart dialog or an explicit owner request. Confirm every running
`legionix-gui` and `legionix-tray` resolves to the newly installed executable,
not a `(deleted)` inode, before treating the installed GUI as tested.

Before a thermal/load scenario, also inspect the current top CPU consumers.
An unrelated enabled service or a stuck browser media process can keep the
package hot and invalidate the idle baseline even when Legionix itself is
healthy. Do not kill unrelated processes automatically: identify the exact
PID/unit, report it, and obtain the owner's direction. Require a stable
temperature, package-power, utilization, and RPM baseline rather than relying
on temperature alone.

Run the actual GUI against the running `legionixd` and firmware, while exposing
Slint's development-only, loopback MCP endpoint:

```sh
./scripts/run-gui-e2e.sh
```

The launcher stops exact installed `/usr/local/bin/legionix-gui` and
`legionix-tray` processes, plus stale companions from this repository, before
starting E2E. It resolves `/proc/<pid>/exe` and refuses unknown/another-worktree
executables. It never stops the display manager, compositor, or desktop
session. Two GUI instances would issue real calls to the same daemon and
firmware.

Use the MCP UI tree, element IDs, properties, clicks and accessibility actions
as the assertion surface. Never create, open, inspect, or analyze screenshots;
this applies equally to subagents and browser automation. Diagnose paint and
layout through semantic geometry and element properties.

Interactive controls must expose an accessible role and a user-visible label.
E2E scenarios select controls by that semantic data (or a stable qualified
element ID), never by screen coordinates. Missing semantic metadata is a GUI
bug to fix before automating that control.

### Standard Slint ComboBoxes

Keep product ComboBoxes as ComboBoxes. The development MCP endpoint does not
map names such as `ArrowDown` to Slint keys, and `set_element_value` cannot
select a ComboBox item. To drive one semantically, click/expand the resolved
ComboBox and send Slint's private-use key characters through
`dispatch_key_event`: down `\uF701`, up `\uF700`, then Return `\n` to close.
After every hardware-backed selection, assert the ComboBox value, daemon log,
and firmware read-back; restore the initial mode before ending the scenario.

For every scenario, verify all three layers:

1. Intended UI state and enabled/disabled controls.
2. Daemon request/result and errors in `/var/log/legionix/`.
3. Actual firmware or kernel read-back from the relevant sysfs/WMI endpoint.

The endpoint is enabled only by the launcher (`SLINT_EMIT_DEBUG_INFO`,
`SLINT_MCP_PORT`, and the `slint/mcp` Cargo feature). Do not use that feature in
release/package builds.

`LEGIONIX_E2E_PORT=17881 ./scripts/run-gui-e2e.sh` selects another unprivileged
loopback port. Hardware-writing scenarios must save their initial state, make
one change at a time, check read-back, and restore the state on completion.

## Scenario protocol

For each scenario, record a compact result in the development note or commit:

1. Initial UI properties and relevant `dev.legionix.Manager1.Status` JSON.
2. Exactly one semantic MCP action (not a coordinate click or screenshot).
3. Resulting UI properties, daemon log lines, and firmware/kernel read-back.
4. Restore result for any value that was written.

The first host scenarios are: profile/custom-preset reapply; CPU PPT and
thermal-limit effectiveness under bounded load; fan curve apply/restore; and
GPU mode control availability/read-back. Never change dGPU mode, unload a GPU
driver, restart the compositor, or restart a display manager as a routine
test. Those actions require a dedicated recovery plan.

## VM flow

Use a Linux KVM guest with a disposable qcow2 overlay and snapshots for UI,
updater, installer, tray, autostart, and desktop-environment scenarios. The
guest must run its own `legionixd`; it must not be given the host's WMI/EC
devices. Reset the snapshot after each destructive scenario.

The current host has libvirt/KVM available, but a suitable Linux test guest has
not been selected or provisioned yet. Provisioning is intentionally separate:
the distro, desktop environment, and image source determine what package and
tray paths are actually being tested.
