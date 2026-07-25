# Legionix handoff — 2026-07-25

## Current milestone

- Branch `main` is clean. This local handoff commit is one commit ahead of
  `origin/main` at `f85da95`.
- HEAD `c1b4c94` is release `0.3.60`; GitHub Actions run `30154294877`
  completed successfully, including build, audit, and rolling-gist publish.
- Main implementation commits:
  - `23aeead fix(ui): reconcile persisted hardware state`
  - `246c089 feat(firmware): safely tune standard profiles`
  - `ee0c2e0 fix(firmware): harden profile tuning preflight`
  - `5e570b0 fix(installer): stage safe local updates`

## Updater live acceptance completed

- Provenance was coherent at `0.3.60` through source `c1b4c94`, rolling
  metadata, selected `tar.zst`, and all four archive binaries. The first
  initial divergence was the installed/running `0.3.58`.
- The normal installed updater successfully installed official `0.3.60`.
  All four installed binaries expose embedded `0.3.60`; `legionixd` logs
  `v0.3.60`, D-Bus is reachable, and GUI/tray now execute the current
  `/usr/local/bin` artifacts.
- `scripts/install-local-build.sh updater-acceptance --skip-gui-restart`
  successfully installed and ran
  `0.3.60-local.updater-acceptance.gf85da95d` through the dedicated polkit
  path. A second normal remote update restored official `0.3.60`.
- Firmware state was not mutated for the install test. The profile remained
  `custom`, the fan curve remained `1 3 4 5 5 6 8 10 10 10`, and the loaded
  bridge srcversion remained `FBD63A61107531B8D614EA7`.
- Official DKMS `0.3.60+73232961e152` is installed and selected for the next
  boot; the resident old bridge was intentionally not hot-unloaded.
- One live DKMS discrepancy was found: the local build with the identical
  bridge source hash registered and built
  `0.3.60-local.updater-acceptance.gf85da95d+73232961e152`, but `dkms install`
  refused to replace the already installed unversioned module without
  `--force`. The installer reported a graceful bridge failure and exited zero;
  local userspace/daemon installation still succeeded and the prior bridge
  remained usable. Diagnose and fix this separately before claiming that every
  same-source local update installs its own DKMS version.
- This Codex session had no `legionix-ui` MCP connector. Package, process,
  user/system D-Bus, daemon, DKMS, and kernel read-back passed; semantic Slint
  installer-dialog E2E remains a separate layer.

## Immediate next task

Diagnose the same-source local DKMS collision above before changing code.
The first divergent layer is `dkms install`: DKMS permits the differently
stamped registration to build, but refuses to install it over the existing
unversioned module path. Keep the resident-module no-hot-unload rule and old
working registrations intact when designing the fix.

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
