# legionix-hal — contract

Session-level hardware helpers that don't belong in core: GPU discovery,
compositor primary-GPU pinning.

## Local contracts

- Everything here must be reversible by deleting the file/flag it wrote —
  no persistent firmware state.
- Compositor tuning writes `systemd --user` environment.d files only; it
  never restarts the compositor, display manager or session (the user
  re-logs on their own terms).
- GPU discovery is read-only; keep it robust to iGPU-only machines (e.g.
  Legion Slim AMD variants have no dGPU at all).

## Verification

`cargo check -p legionix-hal && cargo test -p legionix-hal`
