---
name: legionix-hardware-safety
description: Safety workflow for Legionix changes or investigations that can write firmware, EC, WMI, sysfs, fan curves, GPU modes, Nvidia modules, battery limits, or compositor GPU routing. Use before implementing or testing any hardware-affecting path.
---

# Legionix Hardware Safety

Read `AGENTS.md`, `docs/knowledge/01-hardware-and-firmware.md`, and the
relevant device knowledge page before acting. Use `legionix-e2e` for live GUI
or hardware scenarios.

1. Record the initial UI state and authoritative firmware/kernel value.
2. Identify the complete Rust userspace -> D-Bus -> daemon -> HAL ->
   sysfs/WMI/EC path, including capabilities, units, clamps, session/GPU
   holders, polkit, and a recovery path.
3. Execute a bounded scenario with one mutation in flight at a time. A
   scenario may cover multiple advertised controls when needed for meaningful
   product validation. Never restart the display manager, compositor, or user
   session. GPU-mode and Nvidia-module controls may be exercised when the
   product advertises them and preflight establishes a working display,
   holder safety, recovery and restoration path; never invent unsupported raw
   values or bypass product capability gates merely to create coverage.
4. Verify UI transition, daemon log request/result, and firmware/kernel
   read-back. A successful D-Bus call alone is not a pass.
5. Restore the initial value when the scenario wrote hardware, then read back
   again. Report the first layer that diverges: UI, D-Bus, daemon, HAL, kernel,
   or firmware.

Before a non-trivial kernel/firmware implementation change, request
the `hardware-safety-auditor` subagent for an independent read-only memo. The
primary agent owns the safety scope and final decision, but an explicitly
assigned E2E executor may perform the standing-authorized product writes and
restoration inside that scope. Do not downgrade such an audit to UI-only
evidence merely because it is delegated.
