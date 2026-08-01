# Layered architecture migration

## Goal

Make Legionix a thin-client system with dependencies pointing inward:

```text
Slint view
  -> GUI presenters/controllers
    -> client transport adapter
      -> legionixd application API
        -> core use cases and domain policy over ports
          -> HAL mechanical adapters
```

The view emits user intent and renders view state only.  One user-visible
hardware or lifecycle action invokes one typed daemon method.  The daemon
authorizes once, serializes the whole mutation, invokes one use case and
returns authoritative read-back.  HAL reads or performs the narrow mechanical
operation; it never chooses user policy, formats UI text or calls upwards.

This is deliberately an incremental migration, not a parallel framework.  A
feature moves only when its old path is deleted or made a compatibility adapter
over the new path.

## Non-negotiable boundaries

- A Slint callback cannot compose firmware, module, PCI, process, profile or
  persistence operations.
- GUI Rust does not decide a hardware verdict from raw facts.  It maps typed
  daemon/core state into localized presentation state.
- D-Bus, polkit, zbus and daemon-unavailable policy are outer transport
  concerns, not `legionix-core` concerns.
- A domain use case depends on ports; an adapter depends on the domain
  vocabulary.  A lower layer never imports a higher layer.
- Command success is an observed domain result, never merely a completed
  transport call.  Results carry outcome, authoritative observation,
  advisories and rollback/partial state where relevant.
- Sensitive process inventory stays caller-scoped.  Process termination keeps
  its separate polkit action and never becomes part of a generic hardware
  command.

## First reference vertical slice: discrete graphics recovery

`EnableDiscreteGraphics` is the reference shape for a safe mutation:

1. The GUI emits exactly one intent and renders a structured result.
2. `legionixd` authorizes once and holds the global mutation lock for the
   complete operation.
3. `GpuService` owns the sequencing and policy: firmware recovery, managed
   boot policy, complete module stack, exact PCI binding, DRM read-back and
   truthful `enabled_now` / `reboot_required` / `partial` outcome.
4. GPU ports state the evidence needed by the use case.  PCI/modules/firmware
   adapters only carry out exact, additive mechanics and fail closed on
   foreign ownership.

No GUI sequence may replace this use case.

## Prioritized migration batches

### P0: eliminate multi-call GUI mutations

- Fan-curve apply uses one `ApplyProfileState` transaction instead of
  `SetProfile -> ApplyTunables -> SetFanCurve -> local read-back`.
- Replace the remaining profile/preset composition with a typed
  `ApplyProfileIntent` use case.  Core owns custom-profile eligibility,
  preset resolution, normalized tunables, fan curve, persistence intent,
  rollback and final read-back.
- Replace local GPU status reconstruction and direct recovery primitives with
  the GPU read model and `EnableDiscreteGraphics`.

### P1: establish transport and typed read models

- Move `Manager1` zbus proxy from `legionix-core::client` to outer
  `legionix-client`; GUI, CLI and tray use it without making core depend on
  D-Bus.
- Preserve the current ABI during the mechanical move.  Then replace
  `Option<Proxy>` ambiguity with a client error that distinguishes an absent
  daemon from a broken transport.
- Add authoritative overview and feature command envelopes.  GUI startup and
  refresh stop mixing daemon samples with direct sysfs/WMI fallback samples.
- Return observed feature state and capability from platform/GPU toggles;
  retire `()` wire results feature by feature.

### P2: put profile/preset persistence and automation in the application

- Move preset store mutation, collision handling, app rules, automatic
  targets, learned hardware capabilities and verified curves from GUI config
  into core/daemon-owned application services.
- Keep file picker, clipboard, rendering, localization and ephemeral modal/
  editor state in the GUI.  The GUI never commits domain state itself.
- Replace Slint preset-navigation state machines with explicit Rust
  presenter state; Slint retains only visual/ephemeral interaction state.

### P3: isolate platform/session integration

- Keep portal theme, clipboard, file chooser and tray-window integration in
  GUI platform adapters.
- Remove any automatic compositor/display-manager/session restart path from
  hardware recovery.  If a user-session recovery feature is still required,
  it needs its own user-session agent and explicit contract, not root daemon
  process control.

## Migration acceptance checks

Every batch must demonstrate all applicable points:

- no direct sequence of hardware D-Bus calls in a GUI callback;
- one daemon authorization and mutation lock per command transaction;
- domain unit tests exercise success, refusal, partial state and read-back;
- no UI formatting/path/command leakage from lower layers;
- no new `legionix_core::client` or direct GUI hardware fallback after the
  relevant feature migrated;
- focused Rust checks/tests plus production Slint headless and browser-preview
  semantic checks at English/Ukrainian and narrow/large-text boundaries;
- hardware-affecting live checks use only product paths and have a documented
  safe restore/read-back plan.
