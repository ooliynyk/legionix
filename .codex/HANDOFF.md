# Legionix handoff — 2026-07-25 (exact presets, fan curve, CI gate)

## Current milestone

- Branch `main`; nothing from this batch has been pushed.
- The implementation batch is complete and is being committed together with
  this handoff. Treat `HEAD` as the source baseline.
- Do not bump the workspace version: the new CI contract intentionally reserves
  version bumps for release checkpoints.

## Implemented

- Added an exact `ProfileTarget { profile, preset }` boundary. A preset is kept
  only for `custom`; stale/missing named presets fail before daemon mutation.
- Tray custom-profile selection, AC/battery automation, and application rules
  can target a named Custom preset. Application-rule reverts restore the exact
  prior Custom state.
- Preset rename/delete updates or disables references. Legacy configuration
  remains deserializable.
- Named presets can own a verified ten-level fan curve; GUI and tray apply it in
  the existing atomic profile-state transaction.
- Reworked the fan editor into a connected curve with fill, draggable points,
  temperature/RPM readouts, and all complete raw Custom firmware records. Raw
  records remain labelled by instance/fan/sensor; do not invent CPU/GPU names.
- Direct editing of built-in firmware profiles remains a NO-GO on the current
  ABI. The safe model is an immutable built-in baseline copied into Custom.
- GitHub heavy build/audit/publish jobs now run only when
  `[workspace.package].version` changes, or on manual dispatch.

## Evidence already obtained

- `cargo fmt --all --check`
- `git diff --check`
- `cargo check -p legionix-core -p legionix-tray -p legionix-gui`
- `cargo test -p legionix-tray`: 35 passed, 1 ignored
- GUI targeted tests passed:
  `curve_readout_keeps_every_complete_custom_firmware_table`,
  `fan_curve_point_edits_preserve_nondecreasing_order`, and
  `headless_layout_and_installer_journal_regressions`.
- Core GUI-config tests passed earlier in the batch: 4 passed.
- No firmware, EC, WMI, sysfs, or fan-curve write was performed.

## Next session

- Read root `AGENTS.md`, this handoff, and the latest commit.
- Inspect the committed diff once, then run semantic live GUI E2E with
  `legionix-ui` enabled. Exercise fan-curve dragging without pressing Apply;
  verify preset selectors and persistence without introducing an untracked
  hardware write.
- If semantic E2E is clean, report completion. If it finds a defect, make one
  bounded fix and rerun only the affected check plus final crate check.
