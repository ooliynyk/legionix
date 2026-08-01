# legionix (CLI) — contract

Thin command-line front over `legionix-core`. No business logic here: parsing,
formatting, exit codes.

## Owns

`status`, `profile`, `attr`, `preset list|show|save|apply`, `import`
(Lenovo Legion Toolkit backup), `battery`.

## Local contracts

- Writes route through the daemon transport (`legionix_client::connect`) first; direct
  sysfs is the root-only fallback — keep both paths behaviourally identical.
- Output is stable-ish plumbing: keep field names/units unchanged unless the
  change is deliberate (people script against `legionix status`).
- New subcommands mirror an existing core capability; if the logic is new,
  it belongs in `legionix-core`, not here.

## Verification

`cargo check -p legionix && cargo test -p legionix`; smoke: `legionix status`.
