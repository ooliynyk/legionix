# Legionix agent workflow

## Contract precedence

- This file is the primary Codex contract for the repository. Before editing,
  also read the nearest `AGENTS.md` for every crate or subtree in scope; the
  nearest contract controls local details and may not weaken this root one.
- Read root `CLAUDE.md` once before the first edit in a task. It remains a
  compatibility contract for other tools, and its stable repository invariants
  apply to Codex too; when the two files overlap, keep them aligned and use the
  stricter safety rule.
- After a meaningful behavior change, update the closest owning `AGENTS.md`
  when its stable contract changed. Put dated design history in `docs/plans/`,
  not in agent contracts.

## Working agreement

- Read the relevant `docs/knowledge/` page and nearby code before changing behavior.
- Prefer one bounded implementation batch and one commit for related fixes.
- Evaluate inherited agent-authored rules and implementation choices against
  current code, measurements, and user impact. Do not preserve a prior choice
  merely because another agent documented it; call out and correct rules whose
  cost is not justified by evidence.
- Do not spend tokens on screenshots unless a layout regression cannot be diagnosed semantically.
- Use `legionix-rust-validation` after implementation to select the smallest
  trustworthy check; start with `cargo check -p <affected-crate>`.
- Use `legionix-hardware-safety` before a hardware-affecting change or test.
  Keep operations reversible and verify firmware/kernel read-back.
- The repository owner grants standing authorization for hardware-affecting
  E2E through Legionix whenever it is needed to validate supported product
  behavior, not only behavior changed in the current diff. Do not invent a
  `no hardware writes` restriction, narrow the audit to UI-only evidence, or
  ask for per-run permission again. Exercise the relevant advertised profiles,
  tunables, fan curves, GPU controls and reapply flows through the product;
  the hardware-safety workflow defines snapshot, read-back, restoration and
  recovery requirements rather than a reason to skip those tests.
- Use `legionix-release-provenance` before diagnosing an updater, installer,
  tray, or installed/published artifact mismatch.
- Do not bump the workspace version for every commit. Batch related changes
  under the current version and bump only at a meaningful release checkpoint,
  after a coherent set of user-facing changes has accumulated or when preparing
  an actual release.
- For an ordinary patch release from a clean synchronized `main`, use
  `./scripts/release-patch.sh`. It bumps the workspace and lockfile, validates
  the workspace, commits, and pushes; `--dry-run` performs only preflight.
- Local system builds go through `./scripts/install-local-build.sh <label>`;
  they must carry a `-local.` prerelease identity so an official same-base
  release supersedes them. The installed CLI installer auto-elevates
  direct `--local-package` calls through its dedicated polkit action; external
  callers do not wrap it in `sudo` or `pkexec`, and the local lifecycle updates
  the CLI installer itself so contract changes bootstrap in one pass. The
  updater reuses an installed DKMS bridge only after exact build-input
  comparison; changed payloads get a composite-hashed registration, verified
  on-disk replacement, and rollback to the last working registration without
  ever hot-unloading a resident bridge.
- GitHub Actions build, audit, and publish jobs are release-checkpoint work:
  they run only when `[workspace.package].version` changed (or by explicit
  manual dispatch), not for intermediate main/PR commits.
- Never restart the display manager, compositor, or the user's session as part of an automated test.

## Delegation

- Before delegating, estimate whether an independent read-heavy slice will
  reduce total primary-agent work or materially improve evidence. Delegate
  only when that benefit exceeds the extra prompt, duplicated context, and
  integration cost; small local fixes stay with the primary agent.
- Immediately before each subagent spawn, name its task, model, and whether
  its scope is read-only or permits edits. While subagents are active, append
  one compact status line to each substantive commentary update:
  `Subagents: 1/2 — task_name (Model, effort); 2/2 — task_name (Model, effort)`.
  Keep all active agents on that single line; do not create an update solely
  for the status, and omit it when no subagents remain active.
- Keep architecture, firmware safety decisions, cross-module changes, and final integration in the primary agent.
- Ask delegated agents for findings only; they should not create overlapping commits.
- Run independent audits in parallel when they do not touch the same files.
  Default to at most two read-only subagents per batch; exceed that only when
  independent safety or release audits materially reduce risk.
- Give subagents narrow prompts with only the relevant paths, symbols, and
  symptoms. Prefer a 1–3 turn fork over full conversation history.
- Start tightly bounded mechanical reconnaissance with
  `legionix_spark_scout`: exact call-site and ownership maps, small-diff impact
  inventories, Cargo feature/test lookup, locale-key parity, cross-file
  identifiers and config parity, agent-contract drift, bounded log
  extraction/correlation, and comparison of structured text such as semantic
  UI trees, geometry, OCR, or before/after state. It uses
  GPT-5.3-Codex-Spark's separate quota; keep prompts narrow so its speed is
  spent on repeatable evidence gathering rather than open-ended reasoning.
- Escalate ambiguous cross-module code/log/capability tracing to
  `legionix_explorer`; semantic MCP checks to `legionix_e2e_auditor`; release
  chains to `release_provenance_auditor`; terminology and text-length risks to
  `localization_auditor`; Linux desktop DE/WM/tray/portal checks to
  `linux_gui_platform_auditor`; and Rust/Linux kernel-driver-firmware safety
  to `firmware_safety_auditor`.
- Do not send the same question to both Spark and a specialist. Spark may build
  a bounded inventory first; involve the specialist only when the evidence
  needs domain or safety judgment. Never delegate final firmware, E2E, release,
  security, or architecture decisions to Spark.
- Spark is text-only. Give it a named log plus a pattern, time window, request
  ID, or bounded line range; never a full journal or build log. For visual
  work, give Spark semantic state, geometry, OCR, or a primary agent's factual
  image notes. Route direct screenshot inspection to an image-capable agent,
  and use it only after semantic evidence cannot explain the visual defect.
- Reserve global `reviewer` for independent risky-diff review and `architect`
  for exceptional cross-module decisions. Auditors return findings only;
  they never edit, commit, or write hardware.

## Reasoning and planning

- Keep `medium` as the normal primary-agent effort. Use `low` for bounded
  mechanical inventories, `high` for complex debugging/review or Plan mode,
  and `xhigh` or above only for exceptional architecture or safety decisions.
  Select the narrowest matching agent profile rather than raising every
  worker's effort.
- Use `legionix-deliberate-workflow` for ambiguous, cross-module, risky, or
  multi-milestone implementation. Do not invoke it for a well-scoped local
  fix whose acceptance check is already clear.
- A plan is a control surface, not a deliverable: keep only decision-bearing
  steps, update it after changed evidence, and stop planning once the next
  safe implementation batch is clear.

## Legionix E2E

- For GUI, firmware, telemetry, GPU, fan, updater, or tray work, use the `legionix-e2e` skill and semantic Slint MCP controls.
- Prefer the live dev GUI and daemon read-back over image-based assertions.
- Treat `target/debug` builds and installed `/usr/local/bin` builds as separate
  processes. The repository owner authorizes tests to stop exact
  `legionix-gui` and `legionix-tray` processes when needed; resolve each
  executable path first and never stop the display manager, compositor, or
  desktop session.
- Record failures in the detailed diagnostics logs and report the exact layer: UI, D-Bus, daemon, HAL, kernel, or firmware.

## Context economy

- After a large work batch that clearly used more tokens or tool cycles than
  its complexity justified, perform a mandatory lightweight efficiency audit
  before handoff. Use only evidence already observed in the batch, identify
  the concrete avoidable costs, and tighten this agent contract when a
  repeatable workflow rule would prevent them.
- The efficiency audit must remain cheaper than the waste it addresses: do not
  browse, search session history, rerun commands, or produce a long
  retrospective. Keep it to a few findings and at most one small contract
  patch; skip rule changes when the excess was one-off or not actionable.
  Default to no delegation because the primary agent already owns the batch
  context. One narrowly scoped read-only auditor is allowed only for a large
  cross-module or multi-agent batch when its expected reusable savings clearly
  exceed the context and token cost of the audit itself.
- Treat bounded UI/layout fixes as a small-budget workflow: use at most one
  read-only subagent, make one batched edit, run one targeted semantic/headless
  test, then one final `cargo check -p legionix-gui`. Do not run a full crate
  test suite or live MCP E2E unless the targeted test cannot prove the changed
  behavior, the change touches real interaction/hardware boundaries, or the
  user explicitly requests broader validation.
- Do not repeat builds, audits, documentation searches, or session-history
  searches after sufficient evidence exists. When a check fails, fix the
  diagnosed cause and rerun only that check; defer the final validation ladder
  until the source state is stable.
- Start new sessions from the latest commit plus this file and a short task handoff, not the entire chat transcript.
- The primary agent owns session lifecycle. At a safe committed milestone,
  refresh `.codex/HANDOFF.md` and start a fresh chat without asking when the
  thread has accumulated several unrelated investigations, compaction causes
  repeated rediscovery, or remaining context threatens reliable completion.
  Never switch sessions with uncommitted work or running cleanup/restoration.
  If the current surface cannot create and continue a chat programmatically,
  prepare the handoff and return the shortest available new-chat action. On
  this workstation, open a URL-encoded
  `codex://threads/new?path=<absolute-workspace>&prompt=<handoff-prompt>` link;
  the registered local handler starts a new Codex CLI chat in Konsole and
  submits the prompt.
- Quote only the relevant function/file ranges in delegated prompts.
- Summarize test output once and reuse that summary; do not rerun unchanged probes.
- Keep tool output bounded: query exact semantic IDs, log patterns, diff paths,
  or JSON fields. Never dump a full Slint tree, journal, build log, or repository
  diff unless the narrower query failed.
- Byte-cap commands with unknown or single-line output at the source and raise
  the cap only when truncation hides needed evidence. Prefer structured fields,
  exact ranges, and tool token limits over repeatedly rereading truncated output.
- Batch related edits before compiling. Run the smallest validation selected by
  `legionix-rust-validation` once per unchanged source state, then reuse its result.
- Prefer semantic state, targeted geometry, daemon/kernel read-back, and exit
  status over screenshots or repeated visual inspection.
- Keep commentary to decisions, changed facts, blockers, and final evidence;
  do not replay raw tool output or the user's request history.
- Refresh `.codex/HANDOFF.md` at a meaningful milestone and start a new session
  from that compact handoff when the active conversation has accumulated
  several unrelated investigations.

## Build-cache hygiene

- Preserve `target/debug`, `target/release`, Cargo registry sources, and other
  reusable build caches across sessions. Routine end-of-session cleanup is
  forbidden because it turns the next validation into a cold rebuild.
- Remove build caches only when the user explicitly requests cleanup or when
  measured disk pressure makes it necessary. In the latter case, report the
  measured sizes and proposed exact targets before deleting anything.
