# legionix-api — transport contract

Versioned, serialization-only application contracts shared by Legionix
clients and servers.

## Local contracts

- This crate depends only on serialization/value crates. It must never depend
  on `legionix-core`, HAL, D-Bus, filesystem/platform APIs, daemon, GUI, tray
  or CLI crates.
- API DTOs are independent vocabulary, never aliases or re-exports of domain
  models. Adapters on either side own exhaustive conversion.
- A query describes a read-only observation; a command describes one
  user-visible intent. Do not add generic JSON payloads or mechanical sysfs
  steps to this boundary.
- Every response envelope carries an explicit API version. Missing or future
  versions are protocol errors; never silently infer compatibility.
- Add fields additively with safe defaults. A missing safety verdict must be
  distinguishable from an explicit allow and clients must fail closed.
- Keep serialized names stable once published. A compatibility bridge belongs
  in the daemon/client adapter, not in GUI or core.

## Verification

`cargo fmt --check && cargo test -p legionix-api`
