# legionixd — contract

System daemon exposing `dev.legionix` on the system D-Bus; polkit authorizes
an active local session to manage settings without passwords.

## Local contracts

- Every mutating method: validate + clamp inputs (do not trust callers, the
  GUI included), delegate the actual write to `legionix-core`, log outcome.
- The D-Bus interface, `dist/dev.legionix.conf` (bus policy) and
  `dist/dev.legionix.policy` (polkit actions) form ONE surface — a method
  added or renamed means all three change in the same commit.
- Never block the bus loop on hardware: slow firmware calls get their own
  thread/timeouts.
- Interface changes are breaking for installed CLIs/GUIs; keep methods
  backward compatible or version them.
- `Status` is the explicit full snapshot and may inventory dGPU holders.
  `Telemetry` is the high-frequency read surface and must not walk
  `/proc/*/fd`; mutations still run their own fresh fail-closed preflight.
- `ProfileTunables` is read-only. `ApplyProfileTunables` uses the existing
  manage action, runs off the bus loop under the global mutation lock, and
  must preserve core's all-record prevalidation and rollback semantics.

## Verification

`cargo check -p legionixd && cargo test -p legionixd`; live smoke only via
exact `systemctl restart legionixd` + `legionix status`. The root standing E2E
authorization covers that service restart when needed for validation; verify
the exact unit, status and matching binary before continuing.
