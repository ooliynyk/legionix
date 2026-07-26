---
name: legionix-e2e
description: Run and debug Legionix live end-to-end scenarios through Slint's development MCP endpoint, daemon logs, and firmware/kernel read-back. Use when changing or investigating Legionix GUI interactions, GPU modes, profiles, fan curves, updater dialogs, tray behavior, telemetry, or hardware-control safety.
---

# Legionix E2E

Test the real desktop app against the real daemon and hardware through semantic
Slint MCP inspection and coordinate-free accessibility actions.

The repository owner provides standing authorization for hardware-affecting
E2E of any supported product behavior, not only the current diff. Exercise the
advertised controls needed by the scenario; safety checks, read-back and
restoration are acceptance criteria, not reasons to replace the test with a
UI-only audit or ask for per-run permission.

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

For installed-build E2E, install through the normal local-build restart flow.
Do not pass `--skip-gui-restart` merely to avoid disturbing the user's window;
that flag is reserved for the GUI's own restart-dialog flow or an explicit
user request. Before testing, resolve `/proc/<pid>/exe` for every live
`legionix-gui` and `legionix-tray` and reject stale `(deleted)` executables.

## Scenario discipline

1. Record the initial UI state and firmware/kernel state.
2. Perform one user-visible action.
3. Assert UI state, daemon log request/result, and authoritative read-back.
4. Restore the initial state for hardware-writing tests, then verify it.

Do not infer success from a click, notification, optimistic UI label, or a
request being sent. Treat firmware read-back as authoritative.

## Safety and efficiency

- Never create, open, inspect, or analyze screenshots unless the repository
  owner explicitly requests one for the current task. Use semantic element
  state, geometry, properties, event recording, logs, and hardware read-back.
- Do not run a second GUI instance and do not restart the display manager,
  compositor, or user session.
- GPU-mode and module-lifecycle controls may be tested when advertised by the
  product and the scenario has holder preflight, a working display fallback,
  recovery and restoration. Never force unsupported raw modes or bypass those
  gates merely to manufacture coverage.
- Keep production builds free of `slint/mcp`; the endpoint is development-only
  and can operate real controls.

## Required evidence

Report the exact scenario, observed UI transition, log file/lines, read-back,
and cleanup result. If a layer disagrees, report that discrepancy as the bug;
do not paper over it with a UI-only fix.
