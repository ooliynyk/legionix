# Legionix handoff — 2026-07-24

## Baseline

- `main`/`origin/main` end at `932e3ad` (`0.3.51`).
- The current working tree contains one bounded GPU state/safety/layout batch.
- Do not create a release merely to test ordinary changes.

## GPU findings

- Firmware policy is `gpu_working_mode=1` (iGPU-only), but NVIDIA
  `0000:01:00.0` is bound to `nvidia`, runtime `active`, PCI D0.
- NVIDIA owns connected+enabled `HDMI-A-1`; AMD owns internal `eDP-2`.
- Runtime bridge exposes modes `0/1/2`, but no `deactivate_dgpu`,
  dynamic-display, or dGPU-notify endpoint. Static BIOS `_WDG` inventory must
  not override this runtime capability evidence.
- LenovoLegionToolkit and LenovoLegionLinux both separate firmware policy from
  runtime state; LLL explicitly avoids using `nvidia-smi` as a passive probe.

## Implemented batch

- Snapshot separates firmware policy, vendor-driver binding, module set,
  display ownership, runtime PM/D-state, consumers, and optional metrics.
- `nvidia-smi` is never queried in iGPU-only or unknown firmware policy and is
  queried otherwise only for real workloads/active NVIDIA displays.
- Runtime state is tri-state; `resuming` is active and transitional/unknown
  values are not labelled suspended.
- NVIDIA unload is fail-closed on incomplete DRM, `/proc`, module, display,
  topology, service, or consumer evidence. It never kills applications;
  rollback verifies the exact pre-operation module set.
- Load/remove-blacklist remain recovery actions; unload/enable-blacklist retain
  safety gates.
- GUI distinguishes the live iGPU-policy mismatch, uses explicit action names,
  hides unsupported firmware deactivation, and has separate CPU/GPU rows plus
  wrapped vertical action layouts.
- E2E rules and launcher now allow stopping exact Legionix GUI/tray processes
  after resolving `/proc/<pid>/exe`; compositor/display manager/session remain
  out of bounds.

## Verification

- Passed: `cargo check -p legionix-gui -p legionixd`.
- Passed: 12 HAL tests, 2 targeted NVIDIA telemetry tests, 9 GUI tests.
- Passed: `cargo fmt --check`, `git diff --check`, and launcher `bash -n`.
- Live Slint MCP confirmed the NVIDIA card says the policy mismatch rather than
  “unavailable”; semantic geometry and one screenshot showed no overlap.
- No GPU mode, firmware, module, service, compositor, or session mutation was
  used for validation.

## Context economy

- Start from this handoff plus the latest diff.
- Default to at most two narrow read-only subagents and 1–3 turn forks.
- Query exact semantic IDs/log patterns and reuse passed checks while source is
  unchanged.
