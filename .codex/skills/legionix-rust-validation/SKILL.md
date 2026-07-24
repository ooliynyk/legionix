---
name: legionix-rust-validation
description: Select and run the smallest trustworthy Legionix Rust validation for a changed crate, Cargo feature, GUI, daemon, installer, or kernel-adjacent path. Use after implementation and before committing a Legionix change.
---

# Legionix Rust Validation

Ask `legionix_spark_scout` for an independent command ladder when the affected
crate or feature boundary is unclear. Keep that pass to Cargo metadata,
existing tests, and exact changed paths; the primary agent owns the final
validation choice. Then validate in this order:

1. Run `cargo fmt --check` for Rust changes.
2. Run `cargo check -p <affected-crate>` first.
3. Run the smallest existing unit/integration test that exercises changed
   behavior. Do not substitute a workspace-wide run for a targeted test.
4. For Slint GUI changes, also run `cargo check -p legionix-gui`; use live MCP
   only when semantic state or interaction is affected.
5. For installer, release, or tray process changes, run the smallest
   provenance/process probe and a shell syntax check where relevant.
6. For hardware-affecting paths, invoke `legionix-hardware-safety`; live E2E
   needs daemon and firmware/kernel read-back plus restoration.

Report commands, result, and the coverage boundary. Do not claim an unrun
scenario passed.
