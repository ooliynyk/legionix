# Legionix AI handoff

Keep this file short and update it only when the project state changes.

## Current state

- Latest committed work is on `main`; keep related fixes in one batch commit.
- The live GUI uses semantic Slint MCP on port `17880`; the dev launcher is
  `scripts/run-gui-e2e.sh`.
- Detailed user/daemon diagnostics live under `$XDG_STATE_HOME/legionix` or
  `~/.local/state/legionix`; system daemon logs are under `/var/log/legionix`.

## Known facts

- Firmware and kernel state must be verified by read-back; a successful D-Bus
  call is not proof that firmware applied a value.
- GPU operations must respect compositor/session holders and never restart the
  display manager during E2E.
- For GUI/hardware work, read `AGENTS.md` and use `legionix-e2e`.

## Session startup

Read `AGENTS.md` and this file, inspect `git status` and the latest commit, then
ask a Terra explorer for bounded reconnaissance only when it is independent of
the implementation. The primary agent owns integration, safety decisions,
verification, and commits.
