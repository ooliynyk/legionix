# Legionix handoff — 2026-07-24

## Baseline

- `main`/`origin/main` currently end at `9e27a88` (`0.3.50`).
- The 0.3.50 GUI updater test completed successfully: installed GUI restarted
  from `/usr/local/bin`, and the tray reacquired `dev.legionix.Tray`.
- Do not create another release merely to test ordinary changes. Use local
  debug builds unless release provenance is the behavior under test.

## Current local verification

- Local `target/debug/legionix-gui` and `target/debug/legionix-tray` are running.
  The installed daemon remains `/usr/local/bin/legionixd`.
- A locally built `legionix-wmi-bridge` is loaded transiently; it is not
  installed into DKMS and will not survive reboot.
- Read-back after loading the module: GPU policy `1`, modes `0 1 2`, fan curve
  `1 2 6 7 7 8 10 10 10 10`, conservation `1`, platform profile `custom`.
  No GPU or firmware control was changed during E2E.

## Pending commit batch

- Restore Overview GPU visibility independently of firmware mode-list
  availability; gate each control by its own capability.
- Restore installer journal wheel/touchpad scrolling and bottom-follow without
  stealing a manually scrolled viewport.
- Expose raw GPU policy modes `0/1/2` only from complete authoritative CapData;
  keep mode `3` and dGPU deactivation unavailable without dynamic-display
  support.
- Avoid repeated telemetry warnings for the optional legacy GPU status node.
- Headless GUI regressions, Rust checks, module build, semantic live UI check,
  kernel read-back, and release provenance check passed.

## Context economy

- Start from this handoff plus the latest diff; do not replay the full chat.
- Default to at most two narrow read-only subagents and 1–3 turn forks.
- Query exact semantic IDs/log patterns and do not dump full trees or journals.
- Reuse passed checks while the source state they cover is unchanged.
