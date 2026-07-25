# Legionix handoff — 2026-07-25

## Current milestone

- Branch `main`; workspace version `0.3.58`.
- `23aeead` fixes persisted learned capabilities, physical-battery identity,
  iGPU-session applied state, GPU runtime consistency, real fan-curve axes,
  Ukrainian GPU policy text/layout, and tray readability/names.
- The next bounded milestone adds capability-gated editing of standard
  firmware profiles across bridge → HAL → core → daemon → GUI. It is ready to
  commit after validation.

## Standard firmware-profile tuning

- The kernel bridge fully scans Capability Data 01 internally. It publishes
  `profile_tunables` only when the inventory is complete and at least one exact
  allowlisted standard-profile record is coherent and VALID+GET+SET.
- Custom mode is excluded. Every write checks ID/range/step, snapshots with
  method 17, writes with method 18, requires bounded exact read-back, and
  restores the prior value after every unverified outcome.
- HAL strictly parses the compact endpoint. Core maps raw IDs to portable
  profile/tunable names, validates the whole requested batch before mutation,
  and rolls back earlier records if any later write or final read-back fails.
- D-Bus exposes read-only `ProfileTunables` and polkit-protected
  `ApplyProfileTunables`; both run off the bus loop under the global mutation
  lock.
- Performance UI shows a separate localized “Firmware profiles” editor only
  for advertised writable records. Apply is explicit and does not switch the
  active platform profile.

## Validation

- Kernel module builds for running `7.1.2-3-cachyos`.
- `cargo check` passes for `legionix-hal`, `legionix-core`, `legionixd`, and
  `legionix-gui`.
- Targeted HAL parser, core mapping, daemon transaction-policy, GUI i18n, and
  semantic headless layout tests pass.
- `cargo fmt --all --check` and `git diff --check` pass.

## Safety and remaining live acceptance

- No new module/binary was installed or loaded and no firmware write was made.
- Installed/running 0.3.58 artifacts still come from older commit `5441c60`;
  source is newer under the same workspace version.
- This session has no `legionix-ui` MCP connector. In a fresh MCP-enabled
  session, install only with explicit approval, confirm the new read-only
  endpoint/capability verdict first, then test one reversible profile-tunable
  transaction with exact before/after/restore read-back. Never infer support
  from the generic `firmware-attributes/current_value` provider.
