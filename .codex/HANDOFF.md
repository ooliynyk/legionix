# Legionix handoff — 2026-07-25

## Current milestone

- Branch `main` is clean and synchronized with `origin/main`.
- HEAD `c1b4c94` is release `0.3.60`; GitHub Actions run `30154294877`
  completed successfully, including build, audit, and rolling-gist publish.
- Main implementation commits:
  - `23aeead fix(ui): reconcile persisted hardware state`
  - `246c089 feat(firmware): safely tune standard profiles`
  - `ee0c2e0 fix(firmware): harden profile tuning preflight`
  - `5e570b0 fix(installer): stage safe local updates`

## Updater contract now implemented

- `scripts/install-local-build.sh <label> [--skip-gui-restart]` builds the
  workspace with a non-conflicting identity such as
  `0.3.60-local.<label>.g<sha>[.dirty]`.
- It invokes the normal installed updater entry point:
  `/usr/local/bin/legionix-installer --local-package ABS_PATH CUSTOM_VERSION`.
- The local path has its own polkit action, validates an absolute non-symlink
  package and a `-local.` version, then follows the same install lifecycle as a
  remote update.
- DKMS versions include a source hash. A new registration is built and
  installed before the old working registration is touched; old registrations
  are retained. An already loaded bridge is not hot-unloaded by the updater.
- CI and targeted source validation passed, including shell syntax, Rust
  checks/tests, and a custom-version binary probe. The live installed updater
  path has not yet been accepted end-to-end on this host.

## Immediate next task

Answer the user's question with evidence by performing the live updater
acceptance, not merely rerunning source tests:

1. Re-read root `AGENTS.md`, `CLAUDE.md`, and use
   `legionix-release-provenance`, `legionix-hardware-safety`, and
   `legionix-e2e`.
2. Re-check source → rolling metadata/archive → installed/runtime provenance.
   Last observed installed/running artifacts were `0.3.58`; do not assume that
   remains true.
3. Use the normal updater path to install published `0.3.60`. The repository
   owner explicitly authorizes stopping exact resolved `legionix-gui` and
   `legionix-tray` processes for testing. Never stop the display manager,
   compositor, or desktop session.
4. Verify installed binary provenance, daemon state/logs, DKMS registrations,
   and that the currently loaded bridge is intentionally unchanged until
   reboot when one was already resident.
5. Then exercise the local-build flag through the same updater with a custom
   label, verify the installed custom version, and report/restore to the
   intended final version through the updater. Keep every transition
   recoverable and do not make a firmware value change merely to test install.
6. If the session has no `legionix-ui` MCP connector, report that semantic GUI
   E2E layer separately; use authoritative package/process/D-Bus/kernel
   read-back for the updater acceptance.

## Still requested afterward

- Review Dima's `.claude/agents/` additions for useful Codex equivalents,
  especially Slint. Preliminary finding: hardware safety overlaps the existing
  specialist; Slint/tray checklists may contain small reusable validation
  rules, but avoid duplicating roles already covered by GUI contracts,
  localization, E2E, and Linux GUI auditors.
- Research the actual exposed functionality of upstream
  `lenovo-wmi-gamezone` and changes targeting Linux 7.2. Use current primary
  kernel sources/docs and distinguish MOF-declared methods from functions the
  driver really exposes.

## Session discipline

This handoff exists because the previous session accumulated unrelated
investigations and compacted. Do not continue that pattern: finish the updater
acceptance as one bounded batch, refresh this file at the next safe committed
milestone, and start another session before context compaction.
