# Legionix handoff — 2026-07-24 (16APH8 compatibility batch)

## Baseline

- Branch `gnome-ui`; `f673628` landed the GPU/EPP/USB batch plus the first
  half of the 16APH8 compatibility fixes; the follow-up commit adds
  custom-only tunable gating and the model knowledge pages.
- Second test machine in play: Legion Slim 5 16APH8 (82Y9, M3CN49WW,
  Debian 13 GNOME Wayland). Full report:
  `docs/knowledge/models/16aph8-82y9.md`. Machine facts must not be
  generalized from the 14APH8 reference.

## Key 16APH8 findings (all fixed, verified live)

- Bridge treated CapData `DYNAMIC_DISPLAY support=0x6` (VALID clear) as
  unknown and hid raw GPU policy; now declared-invalid ⇒ authoritatively
  unsupported ⇒ `gpu_working_modes = 0 1 2` exposed. DYNAMIC_DISPLAY probe
  fallback removed (firmware echoes CapData defaults).
- Firmware-attribute writes apply ONLY in `custom`: `max-power` returns
  EBUSY with unchanged read-back (live write-test). New
  `profile::allows_attribute_writes()` gates every editor/reapply path;
  `is_custom_family()` stays for presentation grouping only.
- AMD `kind()` decodes the `gpu_metrics` header (v1 discrete, v2/v3 APU);
  VRAM heuristic is fallback only. `acpitz` label is now honest `acpi`.
  fan_table parser tolerates the DKMS startup race. Capability flap logs
  damp to debug after 4 transitions.

## Verification state

- cargo check/test clean across hal/core/daemon/gui/tray (14+9+17+6 tests).
- Bridge .ko builds clean against kernel 7.0.13 headers; installed via DKMS
  and confirmed on firmware: `gpu_raw_policy_rw=1`, read-back mode 0.
- Live write-tests: profile round-trip OK on all three layers
  (daemon/gamezone-node/acpi); attribute EBUSY matrix recorded.
- E2E (Slint MCP): en+uk, five pages, zero text overlaps.

## Open items

- Fn+Q physical keypress check (needs a human).
- Layout pass on the fractional-1.5 internal panel (window sat on the
  scale-1.0 external display during E2E); uk + font-scale-1.3 pass covers
  the layout-stress contract meanwhile.
- Slint duplicates of the custom-only condition live in
  `pages/dashboard.slint` and `app.slint` (string compares) — fold into a
  single exported property if they grow.

## Context economy

- Start from this handoff plus `docs/knowledge/models/16aph8-82y9.md`.
- Default to at most two narrow read-only subagents and 1–3 turn forks.
- Reuse passed checks while source is unchanged.
