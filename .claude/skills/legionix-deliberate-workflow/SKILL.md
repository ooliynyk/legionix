---
name: legionix-deliberate-workflow
description: Plan and execute complex Legionix work with evidence gates, bounded batches, verification, and session handoff. Use for ambiguous requirements, cross-module behavior, risky changes, or work needing multiple implementation milestones; do not use for a well-scoped local fix with an obvious acceptance check.
---

# Deliberate Workflow

Turn uncertain work into the smallest trustworthy sequence. Keep repository
contracts and hardware safety authoritative; this skill coordinates them but
does not duplicate them.

## Frame

1. State the user-visible outcome, constraints, and proof of completion.
2. Read the root and nearest owning contracts plus only the relevant knowledge
   and code.
3. Locate the first uncertain or divergent layer before proposing edits.
4. Separate facts, assumptions, and decisions. Ask the user only when a missing
   choice would materially change the result.

## Plan

Create or update a compact task plan only after the first evidence pass.

- Make each step decision-bearing and independently verifiable.
- Mark exactly one step in progress.
- Name the files or subsystem, risk boundary, and acceptance evidence.
- Prefer one coherent implementation batch. Add milestones only when they
  reduce rollback or context risk.
- Delegate only an independent evidence slice with positive total-work ROI.

Stop planning when the next safe batch and its proof are clear. Do not generate
a plan document unless the work must survive a session boundary or the user
requests one.

## Execute

1. Implement the bounded batch without opportunistic redesign.
2. Use deterministic checks closest to the changed behavior before broad
   validation.
3. On failure, revise the diagnosis and rerun only the affected check.
4. Review the final diff for contract, safety, localization, and unintended
   scope; use a separate reviewer only when risk justifies its cost.
5. Claim completion only from fresh evidence on the final source state.

Do not impose universal TDD, a review subagent per task, or exhaustive test
suites. Choose the smallest validation that can falsify the relevant failure.

## Control context

- Keep output and quoted source bounded; summarize evidence once.
- At each committed milestone, decide whether the same context still improves
  the next batch.
- When unrelated investigations, compaction, or repeated rediscovery make the
  thread costly, update `.codex/HANDOFF.md` with objective, committed state,
  evidence, remaining steps, and hazards, then start a fresh chat according to
  the root contract.
- After a disproportionately expensive batch, run only the lightweight
  efficiency audit required by the root contract.

## Finish

Leave the repository in a coherent state, update stable contracts only when
behavioral invariants changed, commit the related batch, and report the outcome,
proof, remaining risk, and whether a fresh session was started or prepared.
