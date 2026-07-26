# legionix-gui — contract

Slint desktop app. Owns the window UI, settings, updater flow and the tray
process lifecycle (spawns `legionix-tray`, never renders the tray itself).

## Layout of `ui/`

- `app.slint` — window shell, navigation, page switching.
- `pages/` — one file per page (dashboard, performance, battery, settings, system).
- `components/` — reusable widgets; a widget used by 2+ pages lives here.
- Settings has three stable tabs: General, Graphics and Appearance. GPU policy
  and dGPU lifecycle controls belong to Graphics; app theme, font scale and
  tray artwork belong to Appearance; Dashboard keeps GPU telemetry only.
- Settings owns one page-level `ScrollView` with a `VerticalLayout` viewport;
  tab components must not be direct conditional children of the scroll view,
  and switching tabs resets the document offset to the top.
- Graphics is a vertical list of separate policy/runtime cards: firmware mode,
  session routing, dGPU status/consumers, runtime power and boot policy. Do not
  collapse these concerns back into one nested card or fixed-width table.
- The installer journal declares its viewport height from wrapped log content.
  Manual review suspends bottom-follow until the reader scrolls back down.
- `theme.slint` — ALL design tokens: colors, radii, spacing, typography.
- `types.slint`, `tooltip.slint` — shared structs/helpers.

## Local contracts

- **Tokens only**: pages/components take colors, spacing, radii and font
  sizes from `theme.slint`. No hardcoded hex/px values in pages — a new
  visual value starts life as a token.
- **Dark/light**: both palettes live in `theme.slint`, switched by the
  portal-driven preference. A new color is added to both palettes at once.
- **Text never overflows**: any `Text` whose content is dynamic (i18n,
  telemetry, preset names) gets `overflow: elide` and a container that can
  actually shrink (`min-width: 0` in the flex direction). Verify with the
  longest locale (Ukrainian) at font scale 1.3.
- **i18n**: no user-visible literals in `.slint` or Rust; keys go through
  `t!` and land in both `en.yml` and `uk.yml`.
- **Profile notifications**: translate the firmware profile name and include
  the active preset whenever Custom is active; a preset-only change while
  remaining in Custom is a new notification state.
- **Component size**: a page/component approaching ~400 lines gets split
  along visual-section boundaries into `components/`.
- **Fan curve evidence**: render the editable L1..L10 transport as one
  connected curve. On the validated V3 layout, merge the sorted unique active
  thresholds from `(fan 1,sensor 1)`, `(fan 1,sensor 4)` and
  `(fan 2,sensor 5)`; exclude the sensor-1 `127` disabled tail. Every visible
  point retains all contributing raw table/stage records in its hover/drag
  tooltip. Repeated thresholds use their highest stage as the effective
  draggable point because the writable curve is non-decreasing. Unknown
  layouts keep ten stage positions and every complete raw table identity.
- **No DE branches** in look (root rule); capability checks (tray host
  presence) may branch on the environment, styling may not.
- **Bounded telemetry polling**: Dashboard samples at the persisted Settings
  interval (1/2/3/5/10 seconds, default 2), Battery at five seconds, static
  pages stop polling, and hidden windows skip timer samples. Periodic samples
  use scan-free `Telemetry`; entering Settings and explicit actions may request
  full `Status` inventory. Do not restore a global full-status loop.
- **Fan chart authority**: only the validated V3 tuple gets real non-uniform
  axes: X is the union of active controller thresholds and Y is the union of
  source RPM targets. The merged X ordering is presentation, not a claim that
  independent controller sensors are one CPU-package temperature. Unknown
  layouts keep L1..L10/raw identity. UI dragging still emits only safe
  firmware levels, and every point sharing a stage moves from the same value.
- **Fan telemetry names**: show localized CPU/GPU names only from the
  structured driver role, preserve arbitrary driver labels, and number
  auxiliary fans separately with their firmware capability ID when known.
  Never infer a role from display order.
- **Session state wording**: iGPU-primary shows a relogin warning only while
  the pin file is newer than the current login session; otherwise report it
  as applied.
- **Installer verdicts**: an exit-zero installer may still emit a structured
  degraded-result warning (for example, optional DKMS was skipped). Keep the
  restart action available, but never render that outcome as full success.
- **Firmware-profile editor**: keep standard-profile controls separate from
  Custom presets, render only daemon-advertised writable records, require an
  explicit batch Apply, and never imply that applying switches the active
  profile.

## Verification

`cargo check -p legionix-gui && cargo test -p legionix-gui`
(needs `pkg-config`, `libfontconfig-dev`, `libxkbcommon-dev`).
Visual check: run `target/release/legionix-gui` on the live session.
