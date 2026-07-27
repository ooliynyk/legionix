# legionix — root contract

Control app for Lenovo Legion laptops on Linux: platform profiles, firmware
tunables, telemetry. Rust workspace; GNOME-first UI polish happens on the
`gnome-ui` branch (upstream: github.com/ooliynyk/legionix, remote `upstream`).

## DOX chain

This file is the single canonical root contract. Root `AGENTS.md` is only a
discovery shim that points here and must not duplicate project rules. For any
edit, read this file, then the `AGENTS.md` of every crate you touch (each crate
dir has `CLAUDE.md` symlinked to its `AGENTS.md`). Nearest docs control local
details but may not weaken this contract. After a meaningful change, update
the closest owning contract when its stable invariant changed. Contracts are
not changelogs; dated design records go to `docs/plans/`.

## Architecture (one line each)

- `crates/legionix-core` — sysfs/firmware access, presets, config, i18n. No UI.
- `crates/legionix` — thin CLI over core.
- `crates/legionixd` — D-Bus system daemon (`dev.legionix`), polkit-gated writes.
- `crates/legionix-gui` — Slint desktop app; owns tray lifecycle.
- `crates/legionix-ui-preview` — hardware-free browser visual lab for the exact GUI tree.
- `crates/legionix-tray` — standalone SNI tray process (no Slint).
- `crates/legionix-hal` — session/compositor/GPU tuning helpers.
- `dist/` — packaging: installer, desktop files, icons, DKMS bridge module.

Dependency rule: UI crates depend on core; core depends only on hal; hal
depends on nothing in-repo. Never the reverse. Cross-crate features route
writes through `legionixd`.

## Agent workflow

- Read the relevant `docs/knowledge/` page and nearby code before changing
  behavior.
- Use `legionix-triage` before fixing a reported bug,
  `legionix-deliberate-workflow` for ambiguous/cross-module work,
  `legionix-release-provenance` for installed or published artifact reports,
  and `legionix-rust-validation` after implementation.
- Use `legionix-hardware-safety` as the execution protocol for
  hardware-affecting work and `legionix-e2e` for live GUI/daemon/hardware
  validation. These skills implement the standing authorization below; they
  must not narrow it into a no-write or UI-only audit.
- Never create, open, inspect, or analyze screenshots. This applies to the
  primary agent, every subagent, MCP/browser automation and generated preview
  artifacts; delegation never weakens the rule. Diagnose and validate GUI
  behavior through semantic Slint/browser accessibility state,
  geometry/properties, daemon/kernel read-back and bounded logs.

## Hardware safety (hard rules)

- The repository owner grants standing authorization for hardware-affecting
  E2E through Legionix whenever needed to validate any supported product
  behavior, not only the current diff. Agents must not invent a
  `no hardware writes` policy or require fresh per-run approval; they should
  exercise relevant advertised profiles, tunables, fan curves, GPU controls
  and reapply flows through the product.
- Every firmware/sysfs write: clamp to the firmware-reported range, verify by
  read-back, stay reversible, and restore the captured initial state after the
  scenario. These are test acceptance requirements, not reasons to omit
  hardware-affecting E2E. No guessed WMI/EC methods or buffers, ever.
- Never restart the display manager, compositor, or user session from code,
  tests, or shell commands.

## Cross-DE rule

No `if GNOME` / `if KDE` branches in UI or rendering code. Theme, accent and
dark/light come from xdg-desktop-portal; tray goes through SNI; icons through
hicolor. DE-conditional code is allowed only for capability detection
(tray-host warning text, installer bootstrap) — never for look.

## Hygiene

Preserve `target/debug`, `target/release`, Cargo registry sources, and other
reusable build caches across sessions. Routine cleanup is forbidden because it
forces cold rebuilds. Delete caches only at the user's explicit request or
after measuring real disk pressure and reporting the exact proposed targets.

GitHub Actions build, audit, and publish jobs run only for an actual workspace
version bump or explicit manual dispatch; intermediate commits stay local.
For an ordinary patch release from a clean synchronized `main`, use
`./scripts/release-patch.sh`; it bumps, validates, commits, and pushes.
Local system builds use `./scripts/install-local-build.sh <label>` and always
carry a `-local.` prerelease identity. DKMS updates preserve the last working
registration. A stale resident bridge may be replaced only by the tested,
never-forced unload/load lifecycle with loaded-versus-disk verification; a
busy, failed, or unverifiable reload leaves the old module intact where
possible and requires reboot.
For installed-GUI work, agents must use the script's normal restart flow.
`--skip-gui-restart` is allowed only when the running GUI itself owns the
post-install restart dialog or when the user explicitly requests it; avoiding
window disruption is not a reason. After installation, verify every live
`legionix-gui`/`legionix-tray` executable resolves to the new file and not a
`(deleted)` inode before claiming installed E2E.

## Commands

Standing authorization covers exact Legionix service restarts, local
test/install commands and product-driven hardware actions required by the
workflows above; do not ask again merely because they elevate through the
project's polkit/systemd path. Also allowed without asking:
`cargo check/test/build/clippy` (add `export PATH="$HOME/.cargo/bin:$PATH"`
first), tray preview
(`cargo test -p legionix-tray --release -- --ignored writes_visual_preview_sheet`
→ `/tmp/legionix-tray-preview-{digits,dial}.png`), SVG preview via
`gdk-pixbuf-thumbnailer`. Unrelated ad-hoc `sudo`, `git push`, and killing user
processes other than exact `legionix-gui`/`legionix-tray` targets remain
outside that standing authorization.

## User preferences

- Answer in Ukrainian; code, comments, commit messages stay English.
- Commit style follows upstream: `feat(scope):`, `fix:`, `chore:` + body
  explaining the why.

## Child DOX index

- `crates/legionix-core/AGENTS.md` — sysfs contracts, config, locales.
- `crates/legionix/AGENTS.md` — CLI surface.
- `crates/legionixd/AGENTS.md` — D-Bus interface + polkit invariants.
- `crates/legionix-gui/AGENTS.md` — Slint structure, theming, i18n, layout rules.
- `crates/legionix-ui-preview/AGENTS.md` — browser fixture and hardware-isolation rules.
- `crates/legionix-tray/AGENTS.md` — icon styles, pixel rules, preview flow.
- `crates/legionix-hal/AGENTS.md` — GPU/compositor tuning limits.
- `AGENTS.md` (root) — discovery shim pointing to this canonical contract.
