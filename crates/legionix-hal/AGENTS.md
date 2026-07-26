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
- Pre-session routing prefers a viable iGPU as primary but keeps every
  connected display owner in the compositor device list. It must never hide
  NVIDIA merely to avoid a session holder, and it never restarts a
  compositor, display manager or session.
- Legacy explicit iGPU-primary intent and applied state remain separate facts;
  the automatic login policy does not require that intent to exist.
- GPU discovery is read-only; keep it robust to iGPU-only machines (e.g.
  Legion Slim AMD variants have no dGPU at all).
- Firmware GPU-mode mutation repeats fail-closed topology evidence immediately
  before writing: iGPU-only requires an iGPU-owned boot panel plus no active
  NVIDIA display. Current-session compositor holders may delay runtime power
  off until logout, but do not block the firmware policy request; dGPU-only
  requires a bound NVIDIA display function, its boot-capable modules, and no
  NVIDIA boot blacklist.

## Verification

`cargo check -p legionix-hal && cargo test -p legionix-hal`
