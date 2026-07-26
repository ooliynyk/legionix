# legionix-hal — contract

Session-level hardware helpers that don't belong in core: GPU discovery,
compositor primary-GPU pinning.

## Local contracts

- Session/compositor helpers must be reversible by deleting the file/flag
  they wrote. Firmware writes are allowed only through a capability-shaped
  bridge endpoint that owns exact read-back and rollback.
- Standard-profile tuning consumes only the bridge's `profile_tunables`
  inventory; never promote the truncated diagnostic `capdata01` page into
  write authority.
- Compositor tuning writes `systemd --user` environment.d files only; it
  never restarts the compositor, display manager or session (the user
  re-logs on their own terms).
- iGPU-primary desired state (env file exists) and applied state (the current
  login session started after that file was written) are separate facts.
- GPU discovery is read-only; keep it robust to iGPU-only machines (e.g.
  Legion Slim AMD variants have no dGPU at all).
- Firmware GPU-mode mutation repeats fail-closed topology evidence immediately
  before writing: iGPU-only requires an iGPU-owned boot panel plus no active
  NVIDIA display/critical holder; dGPU-only requires a bound NVIDIA display
  function, its boot-capable modules, and no NVIDIA boot blacklist.

## Verification

`cargo check -p legionix-hal && cargo test -p legionix-hal`
