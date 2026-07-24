# GNOME UI rework — 2026-07-24

Branch: `gnome-ui`. Goal: make legionix look native-quality on GNOME-based
desktops without introducing any DE-specific UI code.

## Shipped

- Tray "digits" style: full-height temperature digits + profile-coloured fan
  underline; pixel-snapped strokes, integer pixel font at 16px, `HI` marker
  for ≥100°C at compact sizes. Fixes the icon rendering at ~half the height
  of neighbouring panel glyphs.
- Tray "dial" style: the classic ring gauge repainted flat (no gradients /
  shadows / backing disc). User-selectable via tray menu → Icon style;
  persisted as `tray_icon_style` in gui.json (default: digits).
- App icon (`dist/legionix-mark.svg`) on the GNOME HIG 128px grid: margins,
  rounded 104×104 tile, gradient tile/arc/bolt, centred bolt.
- `install.sh`: on GNOME without any AppIndicator/SNI extension, installs the
  distro package (apt/dnf/pacman) so the tray isn't silently invisible.
- DOX docs: root CLAUDE.md + per-crate AGENTS.md (CLAUDE.md symlinks),
  `.claude/agents/` auditors, `.editorconfig`.

## Pending

- Slint GUI restyle: Adwaita-inspired tokens in `ui/theme.slint`
  (radii/typography/spacing), text-overflow hardening, component splits for
  `pages/dashboard.slint` (~780 lines) and `pages/performance.slint` (~680).
- Dead code sweep (clippy + unused deps: `ksni`/`tiny-skia` in legionix-gui).
- Core additions for AMD-only Legions (see hardware audit in the session
  notes): amd_pstate EPP per profile, `charge_types` (Fast/Standard/
  Long_Life), ideapad `usb_charging` toggle, wifi/acpitz temps in telemetry.
