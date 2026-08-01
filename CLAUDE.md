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
- `crates/legionix-hal` — mechanical GPU/firmware/sysfs surfaces, no policy.
- `dist/` — packaging: installer, desktop files, icons, DKMS bridge module.

Dependency rule: UI crates depend on core; core depends only on hal; hal
depends on nothing in-repo. Never the reverse. Cross-crate features route
writes through `legionixd`.

**Action boundary:** one user-visible hardware or lifecycle action maps to one
daemon API method. The GUI is a client: it sends intent and renders the
structured result. Any multi-step recovery, locking, capability checks,
rollback and authoritative read-back belong to the core domain behind that
one daemon method, never to a sequence of lower-level calls in the GUI.

**Layer boundary:** keep dependencies pointing inward. Slint renders
presentation state and emits intent; the GUI client/presenter maps it to the
daemon's application API; daemon methods authorize, serialize and delegate;
core owns use cases and domain policy over ports; HAL implements mechanical
adapters only. A lower layer never imports, calls back into, or formats for a
higher layer. Cross-layer results are typed request/response models, not
UI-ready strings or leaked paths/commands. Depend on ports at the domain
boundary and keep framework/D-Bus/UI concerns at their outer adapters.

One authority per hardware fact. Exactly one module composes each verdict the
user can read; every other layer forwards it verbatim. Telemetry is
presentation and never becomes a verdict — two pages once described the same
PCI function differently because each derived its own.

## Agent workflow

- Read the nearest `docs/knowledge/` page and the code around your change
  before changing behavior. `00-index.md` maps symptom to page. Read the
  `## Local contracts` of every crate you touch; its `## Owns` / `## Layout`
  sections are reference, not a required read for a local fix.
- Playbooks live in `.claude/skills/` (`.codex/skills` symlinks to them, so
  both tools load the same files): `legionix-triage` before fixing a reported
  bug, `legionix-deliberate-workflow` for ambiguous cross-module work,
  `legionix-hardware-safety` before any hardware-affecting path,
  `legionix-e2e` for live validation, `legionix-rust-validation` after
  implementation, `legionix-release-provenance` for installed or published
  artifact reports. They implement the standing authorization below and must
  not narrow it into a no-write or UI-only audit.
- `.claude/agents/*.md` frontmatter uses `model: opus` for review needing
  judgement and `model: sonnet` for narrow read-only sweeps. Never `fable`: its
  quota is exhausted and a pinned agent dies mid-run with a limit error while
  the session model looks healthy. When a subagent fails that way, read its
  definition before blaming the session.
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
- Fan curves may be written only through the product's validated levels-`1..10`
  path (`ApplyProfileState` → `set_fan_curve`, which verifies by read-back and
  restores on mismatch). A hand-built `Fan_Set_Table` write and commit, EC RAM
  or `/dev/mem` writes, `acpi_call` fan writes and `SetSmartFanMode` / `FLBT`
  fan commits are banned permanently — those, not the product path, caused five
  hard power-offs on this exact BIOS. Reads of any of those surfaces are fine.
- Every firmware/sysfs write: clamp to the firmware-reported range, verify by
  read-back, stay reversible, and restore the captured initial state after the
  scenario. These are test acceptance requirements, not reasons to omit
  hardware-affecting E2E. No guessed WMI/EC methods or buffers, ever.
- A successful write is not evidence. `Ok(())` from D-Bus, exit code 0, or a
  sysfs store that did not error proves only that the call was accepted. Proof
  is an independent read-back of the authoritative surface afterwards
  (firmware attribute, `gpu_working_mode`, hwmon, `/proc/modules`,
  `/proc/<pid>/exe`) plus the daemon log line for the request. Report the first
  layer that disagrees; never reconcile the disagreement in the UI.
- Never restart the display manager, compositor, or user session from code,
  tests, or shell commands. The product never routes displays either: no
  compositor device pin, no Xorg primary-GPU policy, no Mutter udev tags.

## Reference hardware

Development and E2E happen on the owner's machine: DMI `82Y5`, Legion Slim 5
14APH8, BIOS `MACN38WW`, EC 1.31, CachyOS, KDE/Wayland, AMD `0000:06:00.0`
(`boot_vga=1`) plus NVIDIA `0000:01:00.0`. It is one chassis, not the fleet:
never generalize a capability, unit or offset from it, and gate by explicit DMI
product or BIOS-family identifier rather than by inspecting a runtime value.
Other tested chassis live in `docs/knowledge/models/`.

## User-visible text

Say the cause, not the mechanism. Every sentence the user reads names why the
state exists ("off by the active mode", "returns after a restart", a real
anomaly), never the plumbing that revealed it ("driver not bound", "attribute
missing", "D-Bus error 32"). One test per advisory family asserts this in the
module that composes the sentence — see
`gpu_view::an_unbound_gpu_names_its_cause_rather_than_the_mechanism`.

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
For an ordinary patch release from a clean synchronized `main`, run
`./scripts/release-patch.sh`; it bumps, validates, commits and pushes. After
the work is complete and validated, agents may run the full release; use
`--no-push` only when the release must remain a local checkpoint.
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
first), the exact release push performed by `release-patch.sh`, tray preview
(`cargo test -p legionix-tray --release -- --ignored writes_visual_preview_sheet`
→ `/tmp/legionix-tray-preview-{digits,dial}.png`), SVG preview via
`gdk-pixbuf-thumbnailer`. Unrelated ad-hoc `sudo`, arbitrary `git push`, and
killing user processes other than exact `legionix-gui`/`legionix-tray` targets
remain outside that standing authorization.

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
- `crates/legionix-hal/AGENTS.md` — mechanical hardware surfaces, no decisions.
- `AGENTS.md` (root) — discovery shim pointing to this canonical contract.
