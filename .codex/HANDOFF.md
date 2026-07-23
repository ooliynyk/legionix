# Legionix handoff — 2026-07-23

## Session state

- Workflow configuration and this handoff are committed as `4480c46`
  (`chore(codex): add efficient agent workflow and handoff`). The local branch
  is one commit ahead of `origin/main`; the worktree is clean.
- Current package version is `0.3.47`. The version-bump rule is strict: before
  a new release commit, inspect `@{upstream}..HEAD` for an **unpublished**
  version bump. If none exists, bump once; do not use remote history as a
  substitute for that check.
- The dev GUI used for live E2E was stopped cleanly. No `legionix-gui` process
  or MCP listener remains on port `17880`.
- User explicitly permits stopping the installed GUI when genuinely needed for
  live testing. Do not restart a compositor, display manager, or user session.

## Workflow configuration completed

- Converted the two project agent role descriptions from unsupported `.md`
  files to real `.toml` custom-agent files:
  - `legionix_explorer`: `gpt-5.4-mini`, low, read-only.
  - `legionix_e2e_auditor`: `gpt-5.6-luna`, low, read-only.
- Updated repo `AGENTS.md` with the delegation routing and a two-agent cap.
- Global `~/.codex` configuration (outside this repository) now has:
  - default subagent `gpt-5.4-mini`, low;
  - `microtask` (`gpt-5.3-codex-spark`) for tiny mechanical extraction;
  - `scout` (`gpt-5.4-mini`) for bounded code/log/docs discovery;
  - `e2e_auditor` (`gpt-5.6-luna`) for semantic read-only E2E;
  - `reviewer` (`gpt-5.5`, high) for risky change review;
  - `architect` (`gpt-5.6-sol`, high) only for exceptional architecture or
    firmware/kernel decisions.
- `codex --strict-config --help` passed. User will restart Codex so it loads
  the new profiles.

## Immediate development batch (not yet implemented)

### 1. Updater journal remains broken in the installed build

User reports the scrollbar has disappeared and mouse wheel over the journal
still scrolls the dashboard behind the modal. Existing relevant commits:

- `c85528b fix(gui): capture updater journal scrolling`
- `a37d25f fix(gui): make updater journal scrollbar interactive`

Source to inspect: `crates/legionix-gui/ui/components/installer-progress-dialog.slint`.
Use the `legionix-e2e` skill and dev GUI/MCP. Reproduce with an overflowing
log, then assert semantically that journal `viewport-y` changes after the wheel
or drag while the background `ScrollView::flickable` viewport does not. Do not
use screenshots unless semantic geometry cannot identify the defect.

### 2. dGPU block on Overview needs a structural refactor

User says the current result is visually broken and semantically wrong: all
discrete-GPU controls must form a compact subgroup inside a shared GPU/Graphics
area. It must not look as though the app manages only the dGPU, and labels,
controls, and text must not overflow.

Read-only agent audit (completed) found in
`crates/legionix-gui/ui/pages/dashboard.slint`:

- Current dGPU card begins around lines 477–493 directly after Power Mode;
  there is no shared GPU header.
- It labels the whole card “Discrete GPU” but places global firmware `GPU mode`
  first (around 495–515), including a duplicate label above the ComboBox.
- Mode selector and fixed 160px deactivate button share the right column;
  this causes pressure at narrow widths/localized text.
- dGPU consumers are rendered as large competing nested cards (around 643–703).
- The iGPU-primary policy is incorrectly nested as a dGPU control (705–745).

Recommended implementation:

1. Add one shared GPU/Graphics section and card after Power.
2. Put global firmware mode and iGPU-primary in its top-level rows (one label
   each; flexible left text, fixed ComboBox only where necessary).
3. After a divider, add a compact explicit `Discrete GPU` subgroup with runtime
   badge, deactivation action, concise consumer summary/list, Nvidia runtime
   and boot toggles.
4. Use a reusable setting-row layout with `horizontal-stretch: 1` for text and
   natural-width buttons/switches so localized text cannot push controls out.
5. Test through semantic MCP geometry at compact and normal window sizes; avoid
   screenshot loops.

## User priorities

- Continue autonomously, but batch related changes into one commit.
- Use agents only for independent read-heavy work; keep architecture,
  hardware writes, integration, and commits in the primary agent.
- Favor lightweight models; reserve Sol for genuinely exceptional hard work.
- Diagnose UI with semantic tree/geometry, logs, and read-back before images.
