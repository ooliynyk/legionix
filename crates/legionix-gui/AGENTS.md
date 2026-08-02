# legionix-gui — contract

Slint desktop app. Owns the window UI, settings, updater flow and the tray
process lifecycle (spawns `legionix-tray`, never renders the tray itself).

## Layout of `ui/`

- `app.slint` — window shell, navigation, page switching.
- `pages/` — one file per top-level page (dashboard, performance, settings,
  battery, system).
- `components/` — reusable widgets; a widget used by 2+ pages lives here.
- Graphics is a top-level page (index 5) directly below Performance in the
  rail: GPU mode, discrete-GPU state and driver lifecycle are hardware
  controls, not application preferences. Settings keeps two stable tabs,
  General and Appearance; app theme, font scale and tray artwork belong to
  Appearance. Read-only system inventory is a separate top-level page placed
  below Power & Battery.
  Clicking a system inventory row copies its `Name: value` line; a compact
  icon immediately beside the page title copies the full inventory using the
  same plain-text format. Both actions report clipboard success or failure
  through the global toast.
  Dashboard may mirror only the capability-gated firmware GPU-policy selector,
  with a direct link to the Graphics page; dGPU lifecycle controls stay there.
- Settings owns one page-level `ScrollView` with a `VerticalLayout` viewport;
  tab components must not be direct conditional children of the scroll view,
  and switching tabs resets the document offset to the top.
- Power & Battery owns both charge-policy controls and AC/battery automatic
  profile targets. Settings may configure application-triggered rules, but
  must not duplicate the power-source selectors.
- Branded selectors shared by Dashboard and Appearance use `AppSelect` from
  `components/solid-dropdown.slint`. Long fixed catalogs use its bounded
  palette; do not replace them with an unbounded platform ComboBox.
- Shared UI foundations live in `components/`: `AppButton`/`AppIconButton`/
  `AppSwitch`/`ActionGroup`, `AppSelect`, `CardSurface`/`AppCard`/`CollectionCard`/
  `MetricRow`, `SectionCard`/`FormRow`/`SettingsRow`, `PageHeader`,
  `PopoverShell`/`MenuActionRow`, `Divider`, `DialogFrame`/`DialogShell`, and
  `SegmentedTabs`. A page chooses a documented variant or supplies content;
  it must not reimplement shared chrome, pass arbitrary control dimensions,
  or introduce a second button, selector, card, tab, collection, popover or
  modal system. Purpose-built interaction geometry (for example the fan
  chart) is the narrow exception and remains tokenized.
- Global action feedback is a short-lived content toast below the header at
  the top right, away from bottom-page actions. Clicking its message body
  copies the complete, unelided message; its only separate control dismisses
  the toast. Automatic loading of the already-active preset is silent.
- The header diagnostics action exports one user-owned `.tar.gz` bundle with
  rotated GUI/tray logs, daemon logs, bounded journals, a status snapshot and
  build provenance. Never require user processes to write into `/var/log`.
- The Graphics page is a vertical list of policy/runtime cards: firmware mode,
  dGPU status/consumers, and NVIDIA driver lifecycle. Runtime module control
  and the next-boot blacklist share one driver card with explicit
  current-session/future-boots labels. Manual iGPU session pinning is not
  exposed and no display-owner repair is advertised.
- GPU state has exactly one author: `gpu_view` maps the typed
  `legionix-api` snapshot into properties and localizes its advisory codes.
  It reaches that state only through `legionix-client::Client`, never by
  parsing a raw D-Bus response. Neither
  `service.rs` nor any `.slint` file may compose a hardware verdict from
  telemetry — that is what once made two pages describe the same PCI function
  differently. A mode request reports only what the daemon answered
  (`already_active` / `applied` / `reboot_required`); the restart affordance
  lives in the shared selector and follows the pending-reboot advisory, so it
  survives a GUI restart.
- Say the cause, not the mechanism. An unbound discrete GPU is reported as
  "off by the active mode", "returns after a restart" or a genuine anomaly —
  never as "driver not bound", which describes plumbing rather than a reason.
  The per-GPU dashboard card takes the discrete verdict from that same domain
  line and only reports runtime state for the integrated GPU.
- The installer journal declares its viewport height from wrapped log content.
  Manual review suspends bottom-follow until the reader scrolls back down.
- `theme.slint` — ALL design tokens: colors, radii, spacing, typography.
- `types.slint`, `tooltip.slint` — shared structs/helpers.

## Local contracts

- **Tokens only**: pages/components take colors, spacing, radii and font
  sizes from `theme.slint`. No hardcoded hex/px values in pages — a new
  visual value starts life as a token.
- **Foundation owns geometry**: standard controls expose safe variant,
  content and width-policy APIs, not caller-provided pixel geometry. Dynamic
  collections are vertical by construction. Action groups use equal widths or
  a full-width stack; dialogs use a documented frame variant. A new local
  control is allowed only when its interaction cannot be represented by the
  foundation, with that reason recorded beside the component.
- **Dark/light**: both palettes live in `theme.slint`, switched by the
  portal-driven preference. A new color is added to both palettes at once.
- **Text never overflows**: any `Text` whose content is dynamic (i18n,
  telemetry, preset names) gets `overflow: elide` and a container that can
  actually shrink (`min-width: 0` in the flex direction). Verify both locales
  across the shipped `0.7/0.85/1.0/1.2/1.4` text scales, with Ukrainian at
  `1.4` as the longest-label boundary.
- **i18n**: no user-visible literals in `.slint` or Rust; keys go through
  `t!` and land in both `en.yml` and `uk.yml`.
  Keep the universally recognized hardware abbreviations `CPU` and `GPU`
  unchanged in both locales; do not alternate them with translated initials.
- **Profile notifications**: translate the firmware profile name and include
  the active preset whenever Custom is active; a preset-only change while
  remaining in Custom is a new notification state. All GUI reads of the active
  platform profile and advertised choices use the typed
  `legionix-client::Client` state endpoint; never rediscover the sysfs profile
  interface or parse its D-Bus wire representation in the GUI.
- **Preset tray colour**: the Performance preset toolbar owns the
  presentation-only colour picker. Palette, manual `#RRGGBB`, and reset update
  only the selected preset metadata; they never apply or switch a profile.
- **Tray artwork refresh**: after Settings persists a stable tray artwork
  identifier, it requests an immediate refresh through the tray's private
  session-bus control interface. Persistence remains authoritative; an absent
  or older tray still picks up the value through its normal config refresh.
- **Component size**: a page/component approaching ~400 lines gets split
  along visual-section boundaries into `components/`.
- **Fan curve evidence**: collapse validated firmware records in Rust into one
  ten-element Slint model. Every row contains ordinal `1..10`, editable level,
  CPU/GPU thresholds, and the CPU/GPU RPM lookup for the firmware level equal
  to that ordinal. Slint must never receive raw tables, source rows, separate
  RPM arrays, or a separate temperature-axis model. X geometry uses the
  ordinal so all ten draggable points are evenly spaced, while its labels show
  the real CPU thresholds. Y geometry and labels use real CPU RPM. The tooltip
  renders exactly CPU first and GPU second; each row keeps the fan label
  adjacent to its temperature and places current-level RPM in the same row.
  Disabled `127` sentinels never cross the presentation boundary.
- **No DE branches** in look (root rule); capability checks (tray host
  presence) may branch on the environment, styling may not.
- **Bounded telemetry polling**: Dashboard samples at the persisted Settings
  interval (1/2/3/5/10 seconds, default 2), Battery at five seconds, static
  pages stop polling, and hidden windows skip timer samples. Periodic samples
  use scan-free `Telemetry`; entering Settings and explicit actions may request
  full `Status` inventory. Do not restore a global full-status loop.
- **Fan chart authority**: X distance is the point ordinal, never a
  temperature-derived distance, but X labels are the real CPU thresholds.
  CPU thresholds are the active `(fan 1,sensor 1)` prefix followed by
  `(fan 1,sensor 4)` after `127`; GPU thresholds come from
  `(fan 2,sensor 5)`. Y is the categorical writable firmware level with equal
  spacing; its ten labels are the exact allowed CPU RPM values from the
  validated table. GPU temperature/RPM remain the second tooltip row and do
  not affect point geometry; the same selected level automatically resolves
  the GPU RPM. Firmware writes remain discrete levels `1..10`; never invent
  intermediate RPM writes from the read-only table. During pointer drag, pin
  the captured hit-area geometry and keep a small midpoint hysteresis so the
  moving rendered point cannot make the input coordinate system bounce
  between adjacent levels.
- **Fan telemetry names**: show localized CPU/GPU names only from the
  structured driver role, preserve arbitrary driver labels, and number
  auxiliary fans separately with their firmware capability ID when known.
  Never infer a role from display order.
- **Session routing**: the product never routes displays — no manual
  iGPU-primary control, no compositor device pin, no environment generator.
  Firmware `boot_vga` decides and Legionix observes; the GUI must never imply
  that anything was rerouted.
- **Installer verdicts**: an exit-zero installer may still emit a structured
  degraded-result warning (for example, optional DKMS was skipped). Keep the
  restart action available, but never render that outcome as full success.
  A replaced DKMS payload with an already resident bridge is a separate
  successful-but-reboot-required state: offer a system reboot, never imply
  that restarting only Legionix activates the new kernel module.
- **Unavailable hardware toggles**: when a learned firmware write capability
  is unavailable, keep its switch disabled and visually off across every
  telemetry refresh. Read-only hardware state must not make an unsupported
  action look enabled.
- **Firmware-profile editor**: keep standard-profile controls separate from
  Custom presets, render only daemon-advertised writable records, require an
  explicit batch Apply, and never imply that applying switches the active
  profile.
- **Preset navigation**: entering Performance selects and previews the
  currently active preset, including its stored fan curve, without writing
  hardware or announcing a preview toast. The leave dialog guards only real
  unsaved editor changes or a pending built-in baseline, never a persisted
  preset merely differing from live firmware. Discard reloads the selected
  preset from the persisted store before completing the pending navigation.
  An explicit transition to Custom applies the selected preset's profile,
  tunables and optional fan curve as one verified daemon transaction; even an
  empty neutral preset must still be allowed to establish Custom.
- **Startup hardware sync**: GUI startup performs staged read-back of firmware,
  GPU/power state, tunables, fan curve and effective preset. Show bounded
  tooltip-style progress while this runs, keep it read-only, and never turn
  the observed state into persisted user intent.
- **Browser visual lab**: `legionix-ui-preview` compiles this exact
  `ui/app.slint` tree to WebAssembly with deterministic mock data. Keep it
  hardware-free and never fork or copy the production Slint components.
  Browser-only controls may mirror input properties, but must not introduce
  product behavior that differs from the native callbacks.

## Verification

`cargo check -p legionix-gui && cargo test -p legionix-gui`
(needs `pkg-config`, `libfontconfig-dev`, `libxkbcommon-dev`).
Visual check: run `target/release/legionix-gui` on the live session.
