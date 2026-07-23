# Live GUI E2E

Run the actual GUI against the running `legionixd` and firmware, while exposing
Slint's development-only, loopback MCP endpoint:

```sh
./scripts/run-gui-e2e.sh
```

Close the installed GUI first. The launcher refuses to run two instances: both
would issue real calls to the same daemon and firmware.

Connect the Codex MCP client to the URL printed by the launcher, normally:

```sh
codex mcp add legionix-ui --url http://127.0.0.1:17880/mcp
```

Use the MCP UI tree, element IDs, properties, clicks and accessibility actions
as the primary assertion surface. Take a screenshot only to diagnose a
paint/layout issue that cannot be established from the tree.

For every scenario, verify all three layers:

1. Intended UI state and enabled/disabled controls.
2. Daemon request/result and errors in `/var/log/legionix/`.
3. Actual firmware or kernel read-back from the relevant sysfs/WMI endpoint.

The endpoint is enabled only by the launcher (`SLINT_MCP_PORT` and the
`slint/mcp` Cargo feature). Do not use that feature in release/package builds.

`LEGIONIX_E2E_PORT=17881 ./scripts/run-gui-e2e.sh` selects another unprivileged
loopback port. Hardware-writing scenarios must save their initial state, make
one change at a time, check read-back, and restore the state on completion.
