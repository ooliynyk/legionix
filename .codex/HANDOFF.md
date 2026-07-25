# Legionix handoff — 2026-07-25 (exact presets, fan curve, CI gate)

## Current milestone

- Branch `main`; nothing from this batch has been pushed.
- The implementation and semantic live E2E are complete. The E2E-discovered
  preset-index fix is being committed together with this handoff; treat `HEAD`
  as the source baseline afterward.
- Workspace version `0.3.55` is the release checkpoint for this completed
  batch; pushing its bump intentionally triggers the heavy CI and rolling
  publish workflow.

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
- `./scripts/release-patch.sh` automates an ordinary patch checkpoint from a
  clean synchronized `main`: bump, lock refresh, validation, commit, and push.
  It refuses unexpected diffs and supports `--dry-run` / `--no-push`.
- Fixed the automation preset ComboBox mapping found by live E2E: index zero
  clears the target and index one now persists the first real preset rather
  than the localized "Off" label.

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
- The new targeted GUI regression
  `app::tests::automation_preset_indices_skip_only_the_off_option` passed.
- Final `cargo check -p legionix-gui` passed after the E2E fix.
- Live semantic E2E at `702dd85` verified:
  - dragging fan point 6 changed only the local preview to L7 and updated all
    three raw Custom readouts (`#9/#10/#11`);
  - Apply became available but was never invoked;
  - AC and battery Custom preset selectors were present;
  - the corrected battery `opt` selection persisted as `preset_on_battery =
    "opt"` and was restored to Off afterward;
  - daemon logs contained no Set/Apply request during the run;
  - platform profile remained `custom` and the firmware curve remained
    `1 2 3 6 7 8 8 9 10 10`.
- No firmware, EC, WMI, sysfs, or fan-curve write was performed.

## Next session

- No work remains for the exact Custom preset, fan-curve, and CI-gate task.
- Release checkpoint `0.3.55` was validated with `cargo fmt --all --check` and
  `cargo check --workspace`; confirm the GitHub publish workflow before any
  installed-artifact diagnosis.
