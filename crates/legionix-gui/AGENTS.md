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
  connected curve with exactly ten draggable stage points. On the validated
  V3 layout, merge the sorted unique active thresholds from
  `(fan 1,sensor 1)`, `(fan 1,sensor 4)` and `(fan 2,sensor 5)` into scale
  context; exclude `127` disabled tails from that scale. Never promote every
  threshold or RPM target into a handle/axis label. Each validated stage
  tooltip contains exactly the CPU `(fan 1,sensor 4)` and GPU
  `(fan 2,sensor 5)` rows; the low `(fan 1,sensor 1)` record and disabled
  `127` sentinels never appear there. Unknown layouts keep ten stage positions
  and every active raw table identity.
- **No DE branches** in look (root rule); capability checks (tray host
  presence) may branch on the environment, styling may not.
- **Bounded telemetry polling**: Dashboard samples at the persisted Settings
  interval (1/2/3/5/10 seconds, default 2), Battery at five seconds, static
  pages stop polling, and hidden windows skip timer samples. Periodic samples
  use scan-free `Telemetry`; entering Settings and explicit actions may request
  full `Status` inventory. Do not restore a global full-status loop.
- **Fan chart authority**: the merged threshold union is a sparse temperature
  ruler, not sixteen editable curve points. Validated V3 point positions follow
  the CPU curve: use the three active `(fan 1,sensor 1)` thresholds, then
  continue with `(fan 1,sensor 4)` after the `127` sentinel, yielding
  `40,45,50,67,72,76,80,83,88,92`. Y is always the writable L1..L10 transport;
  GPU thresholds and per-table RPM targets belong in the tooltip. The ruler is
  presentation, not a claim that independent controller sensors are one
  CPU-package temperature.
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
