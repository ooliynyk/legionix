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
- The interface may change freely with a release — the repository owns every
  consumer — but a rename or removal updates the D-Bus surface, both dist
  policy files and every in-repo caller in the same commit.
- `Status` is the explicit full snapshot and may inventory dGPU holders.
  `Telemetry` is the high-frequency read surface and must not walk
  `/proc/*/fd`; mutations still run their own fresh fail-closed preflight.
- `PlatformProfileStateV1` is the versioned profile read boundary. It returns
  one coherent `active + choices` snapshot under the mutation lock and rejects
  a changing or unadvertised active profile rather than publishing mixed
  capability state. Legacy `Status` remains unchanged during migration.
- `ProfileTunables` is read-only. `ApplyProfileTunables` uses the existing
  manage action, runs off the bus loop under the global mutation lock, and
  must preserve core's all-record prevalidation and rollback semantics.
- `ApplyProfileState` is a thin transport around
  `legionix_core::profile_state`: parse the JSON request, authorize once, hold
  the global mutation lock for the complete use case, and serialize the typed
  result without deriving transaction or rollback policy in the daemon.
- GPU methods are a thin mapping over `legionix_core::gpu`: legacy `GpuState`
  returns the domain snapshot as JSON while versioned `GpuStateV1` maps it to
  the `legionix-api` envelope during the compatibility window. `RequestGpuMode`
  returns the outcome (`already_active` / `applied` / `reboot_required`),
  `ReconcileGpu` reports repairs, `ReprobeGpuDevices` re-probes the bus
  additively. The daemon adds no safety gate of its own — the domain owns gates
  and firmware owns whether a mode transition is accepted.
- `--gpu-reconcile-boot` is the only reconciliation entry point and runs from
  `ExecStartPre`, before the display manager; the GUI may also request it
  through `ReconcileGpu`. Do not delete that `ExecStartPre` as redundant — the
  daemon's own start does not reconcile. It removes only files earlier versions
  installed and judges an earlier mode request; it never writes display
  routing.
- `GpuState` holds the mutation lock like every other GPU method: an
  unsynchronized snapshot can pair pre-mutation topology with post-mutation
  module state, and the GUI derives control availability from that pairing.
- Detailed dGPU holder data is caller-scoped and polkit-authorized. Process
  control treats every boot/PID/starttime/UID selector from the client as
  untrusted, repeats the complete scan under the mutation lock, and sends
  SIGTERM only through a pidfd after matching `/proc` again. It never targets
  a PID/PGID from caller input directly, falls back to `kill(2)`, escalates to
  SIGKILL, or relaunches.

## Verification

`cargo check -p legionixd && cargo test -p legionixd`; live smoke only via
exact `systemctl restart legionixd` + `legionix status`. The root standing E2E
authorization covers that service restart when needed for validation; verify
the exact unit, status and matching binary before continuing.
