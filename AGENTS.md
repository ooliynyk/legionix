# Legionix agent workflow

## Working agreement

- Read the relevant `docs/knowledge/` page and nearby code before changing behavior.
- Prefer one bounded implementation batch and one commit for related fixes.
- Do not spend tokens on screenshots unless a layout regression cannot be diagnosed semantically.
- Use `cargo check -p <affected-crate>` first, then the smallest relevant test or live scenario.
- Keep hardware operations reversible and verify the result from firmware/kernel read-back.
- Never restart the display manager, compositor, or the user's session as part of an automated test.

## Delegation

- Delegate bounded read-only audits, grep/code archaeology, translation checks, and test-plan drafting to Terra.
- Keep architecture, firmware safety decisions, cross-module changes, and final integration in the primary agent.
- Ask delegated agents for findings only; they should not create overlapping commits.
- Run independent audits in parallel when they do not touch the same files; use
  as much concurrency as materially helps the batch.
- Use `legionix_explorer` for low-cost code/log/capability discovery and
  `legionix_e2e_auditor` for read-only semantic MCP preparation or UI state
  checks. Reserve global `reviewer`
  for a final independent check of risky cross-module changes and `architect`
  for exceptional firmware/kernel or architecture decisions.

## Legionix E2E

- For GUI, firmware, telemetry, GPU, fan, updater, or tray work, use the `legionix-e2e` skill and semantic Slint MCP controls.
- Prefer the live dev GUI and daemon read-back over image-based assertions.
- Treat `target/debug` builds and installed `/usr/local/bin` builds as separate processes; do not kill the installed tray during tests.
- Record failures in the detailed diagnostics logs and report the exact layer: UI, D-Bus, daemon, HAL, kernel, or firmware.

## Context economy

- Start new sessions from the latest commit plus this file and a short task handoff, not the entire chat transcript.
- Quote only the relevant function/file ranges in delegated prompts.
- Summarize test output once and reuse that summary; do not rerun unchanged probes.
