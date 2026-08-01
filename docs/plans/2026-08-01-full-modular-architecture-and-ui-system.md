# Full modular architecture and UI-system migration

## Decision

Legionix will become a thin-client, capability-driven system with a small,
stable application API.  The migration is incremental: a vertical slice moves
only when its old orchestration path is deleted or reduced to a compatibility
adapter.  This is not a rewrite and it must not create a crate for every
toggle.

The immediate UI work and the longer architecture work share one purpose:
pages must compose stable components and render state; they must not derive
hardware policy, invent layout rules, or become a second application backend.

## Outcomes and non-negotiable invariants

- One visible hardware or lifecycle action maps to one typed application
  command, one authorization, one mutation lock, and one authoritative result.
- A query has no side effect.  A command exposes its preconditions, observed
  result, partial/rollback state, and a stable error code.
- The GUI, tray and CLI consume the same read models and commands.  An absent
  daemon is unavailable state, never permission to silently choose a different
  local hardware backend.
- Lower layers do not import higher layers.  Domain code knows no Slint, zbus,
  polkit, filesystem paths, localized strings, desktop session or HTTP.
- Linux/Lenovo mechanics are replaceable adapters selected by explicit runtime
  capability, not by a model-name or value heuristic.
- Shared UI components own geometry, tokens, semantics and responsive rules.
  Pages may choose a documented variant or content slot; they may not override
  internal width, radius, touch target or popup geometry ad hoc.
- No screenshot is ever a validation path.  UI proof is semantic accessibility,
  logical geometry, browser state and native E2E read-back.
- Legionix never restarts a compositor, display manager or user session.  The
  existing compositor SIGTERM path is P0 removal work, not an API to preserve.

## Evidence requiring this migration

The workspace already has two good reference slices: `GpuService` over narrow
ports and `ProfileStateService` with validated rollback.  The rest is uneven.

- `legionix-client` transports complex requests and results as JSON `String`,
  and erases connection failures in `Option`.
- GUI, tray and CLI can still fall back to direct core/sysfs work, producing
  multiple authorities for one hardware fact.
- `legionixd` mixes D-Bus transport, caller authorization, locks, process
  policy, telemetry cache and application orchestration in one large module.
- `legionix-core` still owns direct Linux adapters and file repositories, while
  `legionix-hal` contains cross-feature policy and rollback decisions.
- Slint pages and `app.rs` contain hardware eligibility, persistence and
  state-machine policy that belongs in presenters or application use cases.
- The UI has several unrelated button, selector, dialog, card and list
  implementations.  Intrinsic text sizing and page-local fixed widths make
  translations and dynamic collections change the layout.

## Target dependency graph

```text
                    legionix-api
             typed wire DTOs, error codes, versioning
                           ^              ^
                           |              |
                  legionix-client     legionixd
                 typed D-Bus adapter  transport/auth/composition
                           ^              ^
                           |              |
       GUI / tray / CLI / sessiond   legionix-platform-linux
       presenters and platform IO       port implementations
                                         ^              ^
                                         |              |
                                   legionix-core    legionix-hal
                              domain/use cases/ports  Linux/Lenovo mechanics
```

`legionix-api` depends only on serialization/value crates.  It is a transport
contract, not the domain model.  `legionix-core` owns domain values, use cases
and narrow ports; it does not depend on API, HAL, D-Bus, paths or UI.  The
daemon maps API DTOs to core commands and composes concrete Linux adapters.

Only three additional crate boundaries are justified:

1. `legionix-api` — versioned request/result/error DTOs used by client and
   daemon.
2. `legionix-platform-linux` — implementations of core ports using HAL and
   Linux persistence/adapters.
3. `legionix-sessiond` — optional unprivileged user-session service for
   automation and user intent, isolated from the root daemon and visual UI.

The preview stays hardware-free and compiles the production Slint tree.  It
uses the same presenter contracts with mock typed clients; it never forks
presentation components or gains application policy.

## Responsibilities by layer

| Layer | Owns | Must not own |
| --- | --- | --- |
| Slint view | rendering, focus, ephemeral popup/editor state, emitting intent | hardware policy, API sequencing, persistence, process/session control |
| Presenter/controller | view model, intent-to-client call, localized error-code presentation | sysfs/WMI parsing, transaction policy, raw D-Bus/JSON |
| Client | typed transport, connection/error classification, API compatibility | policy, localization, UI state, local hardware fallback |
| D-Bus adapter | parse/map DTO, caller identity, polkit, mutation serialization, logging | use-case sequencing or safety verdicts |
| Core | use cases, domain rules, validation, transaction/rollback policy, ports | transport, UI, paths, kernel mechanics |
| Platform adapter | compose declared providers and repositories behind ports | UI semantics, cross-feature decisions not owned by a use case |
| HAL | one mechanical Linux/Lenovo operation plus exact read-back | capability policy, cross-feature rollback, user-facing errors |
| Session service | user-owned automation, desired intent, session-safe operations | root hardware access, Slint rendering |

## API rules: D-Bus transport, REST-like semantics, MCP only for testing

The privileged local API stays D-Bus: it carries caller identity and works with
polkit without a network listener.  “RESTful” means resource discipline, not
adding HTTP to a laptop daemon:

- read-only queries are distinct from commands;
- one command represents one user intent rather than a sysfs step list;
- setters are idempotent where their desired state permits it;
- every request/result is a typed, additive DTO with API version, capability
  generation, request/correlation id, stable code and observed `before/after`;
- no generic `Execute(json)` endpoint and no user-visible free-form error
  strings from lower layers.

The common envelope is conceptually:

```text
CommandResult<T> {
    request_id,
    status: already_applied | applied | reboot_required | partial |
            rolled_back | state_unknown,
    before: T,
    observed_after: T,
    component_results,
    rollback,
}

DomainError {
    code,
    category: invalid | unsupported | unauthorized | blocked | io |
              timeout | verification | rollback | conflict,
    retryable,
    technical_detail,
}
```

MCP is development-only test instrumentation.  It exposes semantic element
inspection and actions for E2E; it is never a runtime application dependency
or a product control plane.  A future HTTP adapter, if a real remote use case
exists, maps the same `legionix-api` DTOs outside the daemon without changing
core or UI code.

## UI foundation contract

The target is a small component system, not an unconstrained design framework.
All variants use tokens from `theme.slint`; no page-local geometry changes a
shared component's contract.

| Foundation component | Safe customization | Fixed responsibility |
| --- | --- | --- |
| `AppButton` | one `primary`/`secondary`/`danger`/`quiet` style; label, enabled | height, touch target, focus, border/radius, disabled state, a11y default action, elision |
| `AppIconButton` | one `quiet`/`outlined`/`attention` style; compact/standard size, icon, label, enabled | square target, icon centering, focus, tooltip anchor and accessible name |
| `ActionGroup` | action order, variants, responsive policy | equal widths in a row; full-width stack when constrained; no intrinsic label widths |
| `AppSelect` | model, selected value, icons/accent, width policy `fill/trailing/adaptive` | combobox semantics, keyboard/focus/popup bound, min/max bound and safe elision |
| `CardSurface` / `AppCard` / `SectionCard` | documented `flat`/`outlined` surface, title, subtitle, icon, body slot, density | card chrome, padding, shared boundaries, text containment |
| `MetricRow` | label, value, unit, optional scale/status | label/value columns, scale placement, unknown state, overflow semantics |
| `CollectionCard` | row model, empty/loading state, disclosure policy | one dynamic vertical collection, separators, bounded scroll/disclosure, no horizontal squeezing |
| `FormRow` / `SettingsRow` | text, control slot, status/notice | adaptive content/control stacking and alignment |
| `PageHeader` | icon, title, trailing action slot | header height, icon badge, title elision, action alignment and region semantics |
| `PopoverShell` / `MenuActionRow` | form/menu content, documented placement and width variant | popup chrome, bounded placement/width, outside-close, menu action semantics and wrapping |
| `DialogShell` / `ActionGroup` | title, body, action variants | modal bounds, focus trap, scrollable body, responsive actions |
| `SegmentedTabs` | tab model, selected index | equal accessible tabs, overflow strategy, keyboard navigation |

Every interactive component publishes accessible role, label/value/enabled
state and default action.  Dynamic text always has a shrinking container and
`elide` or intentional word wrap.  Tooltips supplement truncated text; they
are never the only name.  A page cannot pass arbitrary fixed widths to
selectors or buttons; it chooses a documented width policy and its parent
container owns the available space.

The storage card is the reference dynamic collection: one domain card owns a
vertical repeated list of drives with separators.  Each drive has Capacity,
Utilization, Temperature, then unscaled `Read | Write`.  Zero, one and many
drives must not change sibling widget widths.

## Phased migration backlog

### P0 — stop unsafe and duplicate paths

1. Delete compositor restart UI, dialog, callback and SIGTERM helper.  Do not
   move it into the daemon.
2. Freeze the existing opt-in VT recovery watcher: do not extend or use it as
   a generic recovery mechanism.  Its later home is a typed unprivileged
   session agent with explicit seat/VT preconditions, timeout, unconditional
   return attempt and logind read-back.
3. Finish the immediate dynamic UI repairs: Storage `CollectionCard`, power
   automation controls on Power & Battery, and equal adaptive GPU consumer
   actions.

Acceptance: no compositor/session signal path remains; current GUI safety and
layout tests pass in English/Ukrainian at the supported text scales.

### P1 — establish the UI foundation

1. Turn current `ActionButton` into `AppButton` and introduce `ActionGroup`.
2. Evolve `SolidDropdown` into `AppSelect`; remove caller-specific width
   knobs and native ComboBoxes except for a documented exceptional input.
3. Extract `AppCard`, `CollectionCard`, `FormRow`, `DialogShell` and
   `SegmentedTabs`; migrate Dashboard, Graphics, Power/Battery, Settings,
   Performance and update dialogs feature by feature.
4. Add presentation lint/tests: no shared-control hardcoded width/radius,
   no raw `Button`/`ComboBox` outside foundation allowlist, and no dynamic
   text without containment semantics.

Acceptance: equivalent controls share visual/a11y behavior; any action group
is equal-width or stacks, never stretches from a translation.

### P2 — typed API and one read authority

1. Add `legionix-api` DTOs, `ClientError`, API/capability version negotiation
   and D-Bus introspection contract tests.
2. Keep `Manager1` wire compatibility briefly inside adapters, then add typed
   query/command methods and remove raw JSON parsing from GUI, tray and CLI.
3. Introduce `OverviewSnapshot` and `TelemetrySnapshot`; remove direct GUI and
   tray hardware fallback sampling.

Acceptance: GUI/tray/CLI show the same daemon observation; absent daemon is a
typed unavailable state, not a different scan or policy.

### P3 — complete application use cases

1. Add power-feature use cases for charge mode, Fn lock, USB and camera.
   Move mutual exclusion, capability learning and rollback out of HAL/GUI.
2. Add `ApplyProfileIntent`; move preset resolution, vendor filtering,
   persistence intent and response verification out of GUI/tray.
3. Complete GPU command results and control capabilities.  Slint receives
   `enabled/action/reason`, never raw safety conditions.
4. Move dGPU process-close policy to a core use case over `ProcessInventory`
   and `ProcessSignal` ports; daemon retains caller scope, polkit and lock.

Acceptance: every migrated action has fake-port tests for applied/refused,
read-back mismatch, partial state and rollback failure; every UI action sends
one typed request.

### P4 — invert hardware dependencies

1. Create `legionix-platform-linux` and migrate battery/platform features,
   firmware attributes/fan, telemetry and GPU adapters one bounded context at
   a time.
2. Reduce HAL to strict primitives.  Cross-feature policy such as rapid versus
   conservation, EPP/profile coordination and boot-policy transactions lives
   in core use cases.
3. Move user/application persistence behind explicit repositories.  Split UI
   preferences from presets, automation, learned capabilities and manual
   intent; each has one writer and a versioned atomic migration.

Acceptance: `cargo tree -p legionix-core` no longer contains HAL; alternate
provider/fake implementations exercise the same use case unchanged.

### P5 — isolate user services and thin frontends

1. Create `legionix-sessiond` only after characterization tests capture tray
   automation epochs, retries, AC transitions, manual overrides and exact
   preset selection.  It owns automation without requiring a tray host.
2. Reduce tray to SNI rendering plus typed client state; reduce CLI to typed
   client commands while preserving scripted stdout.  Remove implicit direct
   privileged CLI fallback; a recovery tool, if justified, is explicit and
   uses the same use cases.
3. Split GUI Rust into per-page presenters and platform adapters.  Move preset
   leave/navigation state from Slint into a presenter; leave visual transient
   state in Slint.  `app.rs` becomes composition/wiring only.
4. Isolate installer, diagnostics, clipboard, portal and process supervision
   behind outer GUI/session adapters.  UI callbacks never invoke `pkexec`,
   `systemctl`, signals or hardware tools directly.

Acceptance: restarting tray does not change automation intent; preview runs
the production Slint tree through mock typed presenters; client-side source
has no hardware paths or domain sequencing.

### P6 — compatibility removal and hardening

1. After a declared migration window, remove legacy raw JSON methods and
   overlapping primitive endpoints that have typed intent replacements.
2. Add dependency/firewall CI checks, schema evolution tests, architecture
   decision records and per-provider contract fixtures.
3. Harden units only after a complete inventory of required write paths and
   capabilities; do not guess sandbox permissions.

Acceptance: all shipped clients use the typed API; no compatibility adapter
has a production caller; safety and provenance tests pass on a clean upgrade.

## Migration ledger

### Batch 1 — shared UI foundations and typed GPU observation

Completed in the first bounded migration batch:

- canonical `AppButton` styles and `AppIconButton`; legacy `ActionButton`
  callsites were removed rather than preserved as a parallel control system;
- `CardSurface`, `Divider`, `PageHeader`, `PopoverShell` and `MenuActionRow`,
  with Dashboard, Graphics, Settings, System and the preset toolbar migrated
  to them;
- `legionix-api` and the `GpuStateV1` read-only query, with an explicit
  versioned envelope, exhaustive daemon mapper, locked D-Bus `(b) -> s`
  introspection alongside legacy `GpuState`, and typed client protocol errors;
- the Graphics presenter now reads GPU state through the typed client. A
  missing driver-removal observation remains blocked instead of being treated
  as permission to unload a driver.

Compatibility deliberately remains only for unmigrated GPU commands and
detailed-consumer actions; it is not a new GUI escape hatch. The next bounded
read slice is `PlatformProfileStateV1` (`active + choices`), because it
removes direct profile observation from GUI/tray decision paths before the
larger telemetry migration.

## Verification matrix

Every migration batch supplies the smallest evidence that can falsify it:

- domain/use-case fake-port tests for success, refusal, stale precondition,
  read-back mismatch and rollback/partial outcomes;
- daemon/client contract tests for typed DTO, polkit and caller scope;
- adapter fixtures for Linux/Lenovo mechanics and provider capability shape;
- architecture CI checks for forbidden dependencies/imports and a stable
  D-Bus introspection snapshot;
- semantic Slint/headless and browser-preview matrices across English,
  Ukrainian, text scale `0.7/0.85/1.0/1.2/1.4`, narrow/wide viewports and
  dynamic collection sizes `0/1/2/4/8`;
- native E2E only through product APIs: capture initial state, perform one
  action, verify UI + daemon correlation log + authoritative read-back, restore
  and verify restoration.  No screenshots and no compositor/display/session
  restart are valid evidence.

## Migration risk controls

- Do not make a big-bang workspace replacement.
- Add a new API beside a legacy one for one compatible release only; installer
  mixed-build protection requires both sides to be explicit.
- Version and atomically migrate user stores before removing old readers.
- Preserve CLI stdout as a scripting contract even while its backend changes.
- Hardware operations are compensating transactions, not imagined ACID
  transactions.  A result must tell the truth when hardware applied but user
  intent persistence or later read-back did not.
- The root daemon never controls graphical session lifecycle.  User-session
  operations are unprivileged, capability-gated and separately modeled.
