# Legionix handoff — 2026-07-24 (PR #8 profile automation)

## Baseline

- Branch `llt-parity`, rebased onto `673c676` (`origin/main`).
- PR #8 adds process-triggered profile rules and AC-transition automation.
  The follow-up batch hardens ordering, exact Custom state, daemon
  transactionality, `/proc` identity checks, and shared config writes.
- Hardware facts remain model-specific. Reference pages:
  `docs/knowledge/models/16aph8-82y9.md` and the repository knowledge index.

## Current behavior

- Tray menu, process, and AC requests share one executor. Manual requests
  advance an epoch before enqueue; stale automation is cancelled. Every
  process and AC completion carries a request ID, so an old same-target result
  cannot confirm a newer flight.
- AC edges remain pending across failures. Process rules suppress on explicit
  manual intent until exit, retain the original revert state across handovers,
  and retry partial Custom engage/revert states.
- `ApplyProfileState` applies profile + exact attrs + optional verified curve
  under one daemon mutation lock. Inputs and exact ranges/increments are
  validated before mutation; complete response coverage and final profile
  read-back are required. Partial writes restore attrs/curve while Custom is
  still writable, then restore the old profile.
- Custom revert state is an immutable live attrs/firmware-curve snapshot, not
  a preset name reloaded later. Capability absence permits empty attrs or a
  curve-only Custom transaction; ambiguous/transient reads fail closed.
- Process discovery is same-UID and revalidates `/proc/PID/stat` starttime
  after reading exe/argv0/comm, closing PID-reuse attribution.
- `GuiConfig::update` serializes GUI/tray read-modify-write across processes;
  writes use process/sequence-unique temp files before rename.
- Stock parameters come only from the exact `provider|product|BIOS` baseline.
  Known attributes from partial captures remain usable and visibly partial;
  baseline RPM/threshold tables are never converted to method-5 curve levels.
- New presets can start from current sliders or a stock profile. Loading a
  stock source previews it for Save into the selected preset. The pending
  source is bound to that preset, includes hidden attrs, and cannot leak across
  a selector race. Clone deep-copies tunables and optional fan fields without
  changing active state or hardware.
- LLT confirms the newer WMI/GodMode curve is Custom-only. LLL can overlay
  curves on stock modes through a different direct EC/hwmon path, but must
  reapply them after mode changes; see `docs/knowledge/05-ui-and-installer.md`.

## Verification state

- `cargo fmt --check` passed.
- Checks passed for `legionix-core --features client`, `legionixd`,
  `legionix-tray`, `legionix-gui`, and `legionix`.
- Tests passed: core 19/19, daemon 4/4, tray 33/33 plus one ignored visual
  developer aid, GUI 10/10 including headless EN/UK layout coverage.
- Independent firmware safety audit returned GO. No live firmware/EC write,
  daemon replacement, GUI/tray kill, or session mutation was performed.

## Open validation

- A future supported-machine pass should exercise the new D-Bus method and
  verify rollback/read-back using a reversible test preset. This was
  deliberately not simulated against live firmware during the source audit.
- External GUI/CLI writes that change tunables while keeping the same Custom
  profile are serialized by the daemon but are not interpreted as a tray
  manual profile override; profile changes remain the observable boundary.

## Context economy

- Start from this handoff, `crates/legionix-tray/AGENTS.md`, and
  `docs/knowledge/05-ui-and-installer.md`.
- Default to at most two narrow read-only subagents and 1–3 turn forks.
- Reuse passed checks only while the covered source state is unchanged.
