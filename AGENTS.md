# Legionix Codex entrypoint

`CLAUDE.md` is the single canonical root contract for every agent and tool in
this repository. Read it completely before acting, then read the nearest
crate/subtree `AGENTS.md` for local invariants.

Do not duplicate project rules here. When a root workflow or safety contract
changes, update `CLAUDE.md`; this file remains only a stable discovery shim so
Codex and Claude cannot drift into conflicting root contracts.
