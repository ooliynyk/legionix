# Legionix handoff — 2026-07-24 (preset and fan-curve UX)

## Baseline

- Branch `main`, based on `9311306` (`gnome-ui (#7)`).
- Current batch makes the Custom-profile requirement explicit for fan curves,
  adds stock-profile performance defaults as preset sources, and adds
  config-only preset cloning.
- Hardware facts remain model-specific. Reference pages:
  `docs/knowledge/models/16aph8-82y9.md` and the repository knowledge index.

## Current behavior

- Fan curve edits stay local until Apply. Outside exact `custom`, the action
  says it will switch to Custom first. GUI sequencing is verified
  `SetProfile(custom)` then `SetFanCurve`; daemon re-checks exact `custom`
  under the mutation lock. Failed curve writes preserve the dirty draft.
- Stock parameters come only from the exact `provider|product|BIOS` baseline.
  Known attributes from partial captures remain usable and visibly partial;
  baseline RPM/threshold tables are never converted to method-5 curve levels.
- New presets can start from current sliders or a stock profile. Loading a
  stock source previews it for Save into the selected preset. The pending
  source is bound to that preset, includes hidden attrs, and cannot leak across
  a selector race. Clone deep-copies tunables and optional fan fields without
  changing active state or hardware.
- LLT confirms the newer WMI/GodMode curve is Custom-only. LLL can overlay
  curves on stock modes through a different direct EC/hwmon path, but must
  reapply them after mode changes; see `docs/knowledge/05-ui-and-installer.md`.

## Verification state

- Pure Rust coverage: preset clone/source semantics, partial baseline behavior,
  complete compatibility identity, exact-Custom curve/tunable daemon gates,
  and strict preset-restore outcome parsing.
- GUI headless suite covers EN/UK and its existing width/display/text scaling
  matrix, including the dense preset toolbar and hidden-only baseline Save.
  No live firmware/EC write was performed in this batch.
- Re-run the smallest affected core/daemon/GUI checks after any source change;
  use the hardware-safety and E2E skills before live validation.

## Open validation

- On a supported machine, explicitly confirm the user-visible partial failure:
  profile switch succeeds, curve write fails, Custom remains active and the
  dirty curve remains available for retry.
- Confirm the preset popups on GNOME/Wayland at the largest supported text
  scale using semantic geometry before considering screenshots.

## Context economy

- Start from this handoff and the two edited knowledge pages:
  `docs/knowledge/05-ui-and-installer.md` and
  `docs/knowledge/08-bios-static-analysis.md`.
- Default to at most two narrow read-only subagents and 1–3 turn forks.
- Reuse passed checks only while the covered source state is unchanged.
