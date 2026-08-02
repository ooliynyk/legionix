# legionix-client — contract

Blocking system-D-Bus transport adapter for `dev.legionix.Manager1`.

## Owns

- Generated proxy declarations and connection construction for the system
  daemon.
- Strict endpoint-version decoding and typed transport responses; callers do
  not parse daemon JSON or fall back to local hardware reads.

## Local contracts

- Transport only: no UI text, i18n, sysfs, firmware, persistence, hardware
  sequencing, fallback policy or domain decisions.
- Keep one explicit proxy method per daemon API method.  Do not replace
  polkit-separated actions with a generic command method.
- A daemon ABI change updates this proxy and the daemon interface together.
- `connect()` intentionally preserves the old `Option` semantics during the
  mechanical migration.  A later typed client error must distinguish absent
  daemon from transport failure without changing hardware policy here.

## Verification

`cargo check -p legionix-client && cargo test -p legionix-client`
