# Legionix handoff — 2026-07-24 (preset state and apply UX)

## Baseline

- Branch `main`, based on `e8a0e97` (`origin/main`, version `0.3.52`).
- Current batch targets version `0.3.53`.
- Relevant behavior is documented in
  `docs/knowledge/05-ui-and-installer.md`.

## Current behavior

- Preset selection, the preset loaded into the Performance editor, and the
  preset confirmed active on hardware are separate states. Previewing or
  cloning never changes the active marker.
- Apply is an explicit top-toolbar action and stays available after a preset
  is loaded, including for a deliberate reapply. Save/Reset remain editor
  actions. Low-frequency actions live in a responsive More menu.
- New, clone, source, and rename dialogs derive their width and height from
  available space and content. Rename preserves the preset payload and moves
  the active marker when the active preset is renamed.
- Overview shows an Active preset selector directly below the platform-profile
  card while the firmware profile is Custom. Selecting another entry applies
  that stored preset in one action.
- GUI preset apply sends all currently supported normalized tunables plus the
  verified custom fan curve through `ApplyProfileState`. It accepts success
  only after exact profile, attribute, curve, outcome, and rollback validation,
  then persists the active marker.
- The daemon runs the transaction off the async executor under one mutation
  lock, requires confirmed AC power, performs aggregate final read-back, and
  verifies every rollback write. Unknown AC state fails closed.

## Verification state

- `cargo fmt --all -- --check` passed.
- Checks passed for `legionix-core --features client`, `legionixd`,
  `legionix-gui`, `legionix-tray`, and `legionix`.
- Tests passed: core 20/20, daemon 4/4, GUI 14/14, tray 33/33 plus one ignored
  developer-only visual aid.
- Semantic Slint E2E confirmed the Performance toolbar actions and geometry,
  the responsive More menu, and the Custom-only Overview preset selector at
  1.55 display scale. No Apply control was invoked.
- The daemon journal contains no profile/tunable/fan write request during the
  E2E window.
- Independent final review found no remaining blocker. It specifically
  rechecked partial presets, clamp ownership, in-flight mutation guards,
  strict response parsing, rename semantics, and daemon rollback behavior.

## Runtime note

- The E2E launcher stopped the installed GUI/tray and the development GUI/tray
  was stopped after validation. The installed daemon remains running.
- Do not test the new transactional response path with a `0.3.53` GUI against
  an older installed daemon as if that proved the complete new stack.

## Context economy

- Start from this handoff, repository `AGENTS.md`, and
  `docs/knowledge/05-ui-and-installer.md`.
- Reuse the validation results only while the covered source state is
  unchanged.
