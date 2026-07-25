---
name: legionix-e2e
description: Run and debug Legionix live end-to-end scenarios through Slint's development MCP endpoint, daemon logs, and firmware/kernel read-back. Use when changing or investigating Legionix GUI interactions, GPU modes, profiles, fan curves, updater dialogs, tray behavior, telemetry, or hardware-control safety.
---

# Legionix E2E

Test the real desktop app against the real daemon and hardware. Prefer semantic
Slint MCP inspection over screenshots and coordinate automation.

## Start a session

1. Read `docs/development/e2e.md` in the repository.
2. Confirm that the current Codex session has the `legionix-ui` MCP enabled.
   If it is unavailable, preserve the current work in the handoff and start a
   fresh session with
   `codex --config 'mcp_servers.legionix-ui.enabled=true'`; do not enable it
   globally.
3. Ensure no installed `legionix-gui` or non-companion tray is running. This
   repository's owner authorizes stopping exact Legionix GUI/tray processes
   for E2E; resolve `/proc/<pid>/exe` first and do not stop any display
   manager, compositor, or desktop session.
4. Start `./scripts/run-gui-e2e.sh` from the repository and connect to the
   printed loopback MCP endpoint.
5. Inspect the window/element tree and use element IDs, properties,
   accessibility actions and event recording. Request narrowly scoped output.

## Scenario discipline

1. Record the initial UI state and firmware/kernel state.
2. Perform one user-visible action.
3. Assert UI state, daemon log request/result, and authoritative read-back.
4. Restore the initial state for hardware-writing tests, then verify it.

Do not infer success from a click, notification, optimistic UI label, or a
request being sent. Treat firmware read-back as authoritative.

## Safety and efficiency

- Query the smallest useful element subtree; do not repeatedly capture full
  screenshots. Use a screenshot only for a visual defect that the semantic tree
  cannot establish.
- Do not run a second GUI instance and do not restart the display manager,
  compositor, or user session.
- Do not unload a dGPU or force a GPU mode merely to test a UI path. Use modes
  dynamically advertised by firmware and keep a working display fallback.
- Keep production builds free of `slint/mcp`; the endpoint is development-only
  and can operate real controls.

## Required evidence

Report the exact scenario, observed UI transition, log file/lines, read-back,
and cleanup result. If a layer disagrees, report that discrepancy as the bug;
do not paper over it with a UI-only fix.
