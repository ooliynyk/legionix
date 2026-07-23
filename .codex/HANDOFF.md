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
- Updated repo `AGENTS.md` with delegation routing; independent read-only
  audits may run in parallel when they materially help.
- Global `~/.codex` configuration (outside this repository) now has:
  - default subagent `gpt-5.4-mini`, low, with up to six concurrent threads
    per session;
  - `microtask` (`gpt-5.3-codex-spark`) for tiny mechanical extraction;
  - `scout` (`gpt-5.4-mini`) for bounded code/log/docs discovery;
  - `e2e_auditor` (`gpt-5.6-luna`) for semantic read-only E2E;
  - `reviewer` (`gpt-5.5`, high) for risky change review;
  - `architect` (`gpt-5.6-sol`, high) only for exceptional architecture or
    firmware/kernel decisions.
- `codex --strict-config --help` passed. User will restart Codex so it loads
  the new profiles.

## Completed development batch — 2026-07-23

- Updater journal: removed the full-size `journal-wheel` input overlay. It
  intercepted pointer presses while handling only wheel events, blocking
  `ScrollView` drag panning. The native Flickable now owns wheel/drag input;
  the dedicated high-contrast scrollbar thumb remains interactive.
- Overview GPU area: global firmware mode and iGPU-primary policy now appear in
  a shared GPU section. dGPU runtime state, consumers, deactivate action, and
  Nvidia runtime/boot controls are a compact subgroup below its divider.
- Semantic live check at 980×800 verified the Ukrainian GPU Mode ComboBox is
  160px wide and iGPU-primary Switch remains visible at the right edge. No
  GPU/hardware control was changed. The installer modal was not triggered,
  because doing so would invoke the real updater.

## User priorities

- Continue autonomously, but batch related changes into one commit.
- Use agents only for independent read-heavy work; keep architecture,
  hardware writes, integration, and commits in the primary agent.
- Favor lightweight models; reserve Sol for genuinely exceptional hard work.
- Diagnose UI with semantic tree/geometry, logs, and read-back before images.
