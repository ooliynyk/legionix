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

## Shipped (second pass, same day)

- Text-overflow hardening: 71 dynamic Texts across 16 .slint files.
- Font-independent wordmark (baked Fira Sans Black outlines — fixes the
  red NIX landing mid-word on machines without Fira Sans).
- Camera privacy USB-authorized fallback (kernels that drop the VPC
  `camera_power` node on CFG bit 19 unset).
- EPP follows platform profile (amd_pstate/intel_pstate; chokepoint in
  `profile::set`, custom exempt). Always-on USB toggle, full stack.
- Dead deps dropped (`ksni`/`tiny-skia` in legionix-gui), clippy clean.
- Installer-journal layout test pumps bindings until geometry settles.

## Pending

- Slint GUI restyle: Adwaita-inspired tokens in `ui/theme.slint`
  (radii/typography/spacing) — wants live visual iteration with the user.
- Component splits for dashboard.slint / performance.slint (agent pass).
- Candidate features, not started: fan-curve preview from live RPM,
  battery charge-limit slider via `charge_control_end_threshold` where
  exposed, keyboard-backlight where the driver provides it.
