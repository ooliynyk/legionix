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
3. Make one reversible change only. Never restart the display manager,
   compositor, or user session; never force GPU mode or unload Nvidia merely
   to exercise a control.
4. Verify UI transition, daemon log request/result, and firmware/kernel
   read-back. A successful D-Bus call alone is not a pass.
5. Restore the initial value when the scenario wrote hardware, then read back
   again. Report the first layer that diverges: UI, D-Bus, daemon, HAL, kernel,
   or firmware.

Before a non-trivial change, request `firmware_safety_auditor` for an
independent read-only safety memo. Keep the final decision and all writes in
the primary agent.
