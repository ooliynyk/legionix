# Legionix handoff — GameZone dGPU-only implementation

## Current checkpoint — 2026-07-26

Static implementation is complete in:

- `649d302 feat(gpu): add GameZone dGPU-only route`

That commit adds the exact one-byte GameZone 40/41/42 ABI, one-instance and
support/status gates, Other-primary/GameZone-fallback route selection,
cross-route conflict refusal, canonical pair transactions, exact
read-back/rollback tests, HAL topology preflights, a blocking daemon worker,
reboot-aware GUI feedback, packaging, contracts, and knowledge docs.

Fresh final-source static proof:

- `make -C dist/legionix-wmi-bridge test` — PASS;
- bridge build against running `7.1.2-3-cachyos` headers — PASS;
- kernel `checkpatch.pl` — 0 errors/0 warnings for the new header and bridge
  change (only the source's pre-existing comment/braces categories ignored);
- `cargo fmt --check` — PASS;
- HAL 21, core 35, daemon 4, GUI 25 tests — PASS;
- `bash -n dist/install.sh` and `git diff --check` — PASS.

Read-only host preflight captured before any new install or firmware write:

- resident old bridge still advertises `gpu_working_modes="0 1 2"`;
- exact initial firmware state is Hybrid: `gpu_working_mode=0`, `gpu_mode=0`;
- AMD `card2`, `amdgpu`, `boot_vga=1` owns connected+enabled `eDP-2`;
- NVIDIA `0000:01:00.0` is bound to `nvidia`, `D0/active`, with all NVIDIA
  connectors disconnected+disabled;
- `nvidia`, `nvidia_modeset`, `nvidia_drm`, `nvidia_uvm` are loaded;
- no NVIDIA cmdline/modprobe blacklist was found;
- the fresh daemon inventory saw critical holders including `kwin_wayland`
  and `nvidia-powerd`, plus `nvidia-smi` and `cef_server`;
- no install, WMI/sysfs mutation, service change, module unload, or process
  termination has occurred in this implementation session.

Live completion remains gated:

1. Do not install while the concurrent GUI worktree is dirty. Wait for its
   coherent commit and a clean exact source state.
2. Install with `./scripts/install-local-build.sh gamezone-dgpu`; never use
   `--skip-gui-restart` and never hot-unload the resident bridge.
3. Verify staged DKMS/module resolver and all live Legionix executable
   provenance, then reboot so the new bridge becomes resident.
4. Start a fresh Codex session with
   `codex --config 'mcp_servers.legionix-ui.enabled=true'`; this session did
   not expose the `legionix-ui` MCP tool.
5. Re-capture the canonical pair, modes, `capabilities`, DRM, modules,
   blacklist and holders. The exact 82Y5 must advertise `0 1 2 3` with
   `gpu_route=gamezone`.
6. Through one semantic GUI action, apply Hybrid → dGPU-only, require daemon
   result plus both firmware read-backs, and communicate reboot-required state.
7. Restore exact Hybrid through the product path and verify both firmware
   values again. Do not restart the compositor/display manager/session.

## Objective

Implement the missing fourth firmware GPU working mode (`dGPU-only`,
user-facing Lenovo “Hybrid Off”) through the separate
`LENOVO_GAMEZONE_DATA` WMI route, without weakening the existing
capability/read-back/rollback safety model.

The completed behavior must expose `[Hybrid, iGPU-only, Auto, dGPU-only]`
only when the exact running firmware proves the fourth route readable and
writable. Machines without that proof must continue exposing only their
current safe subset.

## Repository state

- Branch: `main`
- Starting HEAD: `e0aa436ad6fab330399964835a4780946d73b366`
  (`chore(release): bump version to 0.3.64`)
- Worktree was clean before this handoff update.
- Relevant recent commits:
  - `0a51ec7 feat(gui): add GPU mode to dashboard`
  - `191c252 fix(tray): attach preset name to Custom`
  - `fab5ed2 fix(gui): restore fan curve fill`
  - `812d073 fix(telemetry): avoid redundant NVIDIA queries`

Read `CLAUDE.md`, nearest subtree `AGENTS.md`, and use:

- `legionix-deliberate-workflow`
- `legionix-hardware-safety`
- `legionix-rust-validation`
- `legionix-e2e` only after the implementation passes static/unit checks

Do not revert concurrent/user edits. Use `apply_patch` for edits.

## Confirmed evidence

Exact machine:

- `82Y5 / Legion Slim 5 14APH8`
- BIOS `MACN38WW`
- kernel `7.1.2-3-cachyos`
- NVIDIA RTX 4060 plus AMD iGPU
- AMD is `boot_vga=1` and owns the active internal `eDP-2`
- NVIDIA connectors were disabled/disconnected during the read-only audit

Current bridge evidence:

- `GPU_MODE 0x00010000 support=0x7`
- `DYNAMIC_DISPLAY 0x00040000 support=0x0`
- `gpu_raw_policy_rw=1`
- `gpu_combined_rw=0`
- `gpu_working_modes="0 1 2"`
- current raw/canonical mode `0` (Hybrid)

Separate GameZone evidence:

- GUID `887B54E3-DDDC-4B2C-8B88-68A26A8835D0`
- exact runtime `instance_count=1`
- bound upstream driver: `lenovo_wmi_gamezone`
- LenovoLegionLinux maps:
  - `IsSupportGSync = method 40`
  - `GetGSyncStatus = method 41`
  - `SetGSyncStatus = method 42`
- LenovoLegionToolkit canonical pairs:
  - Hybrid: `GSync=0`, `IGPUMode=0`
  - iGPU-only: `GSync=0`, `IGPUMode=1`
  - Auto: `GSync=0`, `IGPUMode=2`
  - dGPU-only/Hybrid Off: `GSync=1`, `IGPUMode=0`
- Exact-model Lenovo PSREF advertises DDS 1.0.

The prior read-only `firmware_safety_auditor` returned **conditional GO** for
an implementation with the gates and transaction below, and **NO-GO** for
exposing mode 3 merely because the GUID exists.

## Required capability model

GameZone must supplement, not replace, the existing OtherMethod dynamic
display route.

1. Require `wmi_instance_count(GameZone) == 1`; otherwise fail closed.
2. Method 40, with no arguments, must successfully return Integer or Buffer
   of at least four bytes with value `> 0` (`0x02` is known valid support).
3. Method 41 must successfully read exactly `0` or `1`.
4. `GPU_MODE` must remain proven by complete CapData00 as VALID+GET+SET.
5. Method 42 accepts only `{0,1}` using its exact one-byte `u8` buffer ABI.
   Do not reuse the eight-byte OtherMethod input ABI.
6. Expose separate diagnostics such as `gamezone_instance`,
   `gamezone_gsync_support/get/set`.
7. If Other `0x00040000` is fully VALID+GET+SET, keep it as the primary
   route. If it is authoritatively unusable, allow the GameZone fallback.
8. Never read through one route and set through another. If two usable
   routes disagree, hide mode 3 and log a capability conflict.

## Required transaction semantics

Snapshot `(IGPUMode, GSync)` under the bridge mutex.

- Hybrid/iGPU-only/Auto:
  1. `SetGSyncStatus(0)` and exact read-back.
  2. Set `GPU_MODE` to `0/1/2` and exact read-back.
- dGPU-only:
  1. Set `GPU_MODE=0` and exact read-back.
  2. `SetGSyncStatus(1)` and exact read-back.
- No-op transitions must not call setters.
- A canonical successful dGPU-only result is exactly `(IGPUMode=0,GSync=1)`.
- Diagnose non-canonical initial pairs; do not normalize them automatically.

On an explicit setter error, immediately reread both values, restore the exact
snapshot in dependency-safe order, and verify the restoration. If a setter
returns success but bounded read-back remains delayed/mismatched, return
NotApplied/EUCLEAN and do not blindly roll back over a possibly queued
firmware transition.

Method 41 proves configured firmware state, not live post-reboot DRM routing.
The UI must communicate reboot-required state. Never restart the display
manager, compositor, or user session.

## Userspace safety

Keep the existing path:

`GUI/CLI -> D-Bus SetGpuMode -> polkit dev.legionix.manage -> daemon global
mutation lock -> HAL sysfs -> bridge mutex -> WMI`

- Consider moving the longer `SetGpuMode` call to a bounded blocking worker
  while retaining the daemon mutation lock through preflight/write/read-back.
- Before mode 3, require a present NVIDIA VGA/3D PCI function, bound driver
  and modules, and no NVIDIA boot blacklist.
- Before iGPU-only, require a fresh fail-closed holder/DRM scan, positive
  AMD/Intel boot-VGA internal-panel fallback, and no active NVIDIA display or
  critical holders.
- Do not kill processes, unload modules, or alter services as an implicit
  part of switching modes.

## Implementation ownership and likely files

The implementation session owns the coherent cross-layer change:

- `dist/legionix-wmi-bridge/legionix-wmi-bridge.c`
- `crates/legionix-hal/src/wmi_bridge.rs`
- daemon/D-Bus call path under `crates/legionixd/` or the actual owning crate
- GUI strings/state only where reboot-required or capability feedback changes
- relevant `AGENTS.md` and knowledge docs

Do not change the existing numeric D-Bus mode contract (`0..3`) unless code
inspection proves it insufficient.

## Minimum verification

Before any live write:

- route-selection matrix: GameZone count `0/1/>1`, support `0/2/error`,
  status `0/1/invalid`, Other supported/unsupported/conflicting
- pack/unpack all four modes and reject non-canonical raw pairs
- exact sequence tests for both transition directions, no-op, failure of
  every step, successful rollback, rollback failure, delayed mismatch without
  false success
- sysfs visibility: exact 82Y5 fixture becomes `0 1 2 3`; no GameZone remains
  `0 1 2`
- build bridge against current headers
- smallest trustworthy HAL/core/daemon/GUI validation selected by
  `legionix-rust-validation`
- final diff review for ABI widths, mutex scope, localization, diagnostics,
  rollback, and unrelated changes

Live E2E is a later bounded milestone, not the first experiment:

1. Install through the supported local-build flow; no hot-unload of the
   resident bridge.
2. Reboot when needed to load the new bridge and verify provenance.
3. Capture initial raw pair, DRM topology, holders, blacklist and UI state.
4. Exercise one advertised `Hybrid <-> dGPU-only` transition at a time.
5. Verify UI, daemon request/result, both firmware read-backs, and
   reboot-aware DRM behavior.
6. Restore the exact initial Hybrid state and verify again.

Never invent unsupported raw values or bypass the product capability gate to
obtain coverage.

## Completion proof

The task is complete only when:

- mode 3 is advertised on the exact 82Y5 through proven GameZone support;
- unsupported/conflicting machines remain fail-closed;
- all unit/build/static validations pass on the final source state;
- the safe live transition and exact restoration pass after installing the
  correct bridge and rebooting as required;
- stable contracts/docs are updated and the coherent implementation is
  committed.
