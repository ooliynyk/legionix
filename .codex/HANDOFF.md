# Legionix handoff — 2026-07-25 (UI fixes and Codex workflow)

## Baseline

- Branch `main`; local history is eight commits ahead of `origin/main` before
  the current workflow commit. Nothing has been pushed.
- The latest product commit is `f541fe5`: settings scrolling, changelog
  scrolling, and the Graphics settings layout were fixed and validated.
- Subsequent commits tune the agent contract: compact subagent status,
  bounded UI validation, preserved build caches, and lightweight
  token-efficiency auditing.

## Codex workflow

- Global Codex defaults are `gpt-5.6-sol` at `medium`; Plan mode is explicitly
  `high`.
- Global `legionix-ui` MCP registration is disabled by default. Start an E2E
  chat with
  `codex --config 'mcp_servers.legionix-ui.enabled=true'`.
- `codex://threads/new` is handled locally by
  `~/.local/bin/codex-url-handler`; it opens a new Konsole tab, selects the
  requested workspace, and submits the URL-encoded initial prompt.
- Root `AGENTS.md` now makes delegation ROI-based, routes reasoning effort by
  task complexity, byte-caps unknown output, and assigns session lifecycle to
  the primary agent.
- Use the project skill `legionix-deliberate-workflow` only for ambiguous,
  cross-module, risky, or multi-milestone work. Small local fixes stay on the
  compact workflow.

## Validation

- Both changed project skills pass `skill-creator`'s `quick_validate.py`.
- `codex mcp list` reports `legionix-ui` disabled by default.
- `codex --config 'mcp_servers.legionix-ui.enabled=true' mcp list` reports it
  enabled.
- No Cargo validation is required for this documentation/configuration batch.

## Next session

- This thread accumulated multiple unrelated investigations and was compacted.
  The primary agent can now start the next task automatically through the
  registered `codex://threads/new` handler using this handoff and root
  `AGENTS.md`.
- There is no pending implementation batch or runtime cleanup.
