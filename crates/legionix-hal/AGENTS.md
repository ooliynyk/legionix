# legionix-hal — contract

Mechanical access to GPU and platform hardware surfaces. One module per
kernel or firmware surface, no policy of any kind.

## Local contracts

- **No decisions here.** These modules read, write and verify; they never
  gate an action, compose a user-facing sentence or infer a role. Rules live
  in `legionix-core::gpu` (domain) and reach hardware through its ports.
- `gpu/firmware.rs` passes working-mode requests to the bridge unchanged.
  Firmware owns acceptance: never add a refusal of your own here.
- `gpu/pci.rs`, `gpu/drm.rs` report exactly what sysfs states. A read failure
  is an error, never a value — the domain must be able to tell an absent
  driver from an unreadable one.
- `gpu/modules.rs` performs module changes and verifies them by read-back,
  rolling back its own partial work. Whether removing the driver is safe is
  the domain's call.
- `gpu/hygiene.rs` removes exactly one class: files earlier versions of this
  product installed to steer the compositor. It never reads, moves or rewrites
  configuration written by anyone else. An earlier version quarantined whole
  user files whose device pin named a `cardN` missing from the current boot —
  but `cardN` is per-boot and this product's own iGPU-only mode legitimately
  removes a card, so that could rename a login profile.
- `gpu/consumers.rs` is a read-only mechanical scanner: it reports exact open
  dGPU nodes plus bounded `/proc` identity and ancestry facts. It never groups,
  classifies, authorizes or signals a process; any process-control action is
  daemon-owned and must start from its own fresh scan.
- **Nothing imposes display routing.** No `KWIN_DRM_DEVICES`, no Xorg
  `PrimaryGPU` policy, no Mutter udev tags. Firmware's `boot_vga` already
  tells every compositor which GPU to prefer; the product observes and
  reports instead.
- Firmware writes are allowed only through a capability-shaped bridge
  endpoint that owns exact read-back and rollback.
- Standard-profile tuning consumes only the bridge's `profile_tunables`
  inventory; never promote the truncated diagnostic `capdata01` page into
  write authority.
- `gpu/telemetry.rs` is presentation-only per-GPU metrics. Its VRAM-based
  `GpuKind` is never authority for a mutation.
- Periodic GPU telemetry must not read PCIe link attributes
  (`current_link_speed` / `current_link_width`): some kernels resume a
  runtime-suspended dGPU for those reads. Use only confirmed non-waking
  runtime-PM state as idle evidence.
- Never restart a compositor, display manager or session.

## Verification

`cargo check -p legionix-hal && cargo test -p legionix-hal`
