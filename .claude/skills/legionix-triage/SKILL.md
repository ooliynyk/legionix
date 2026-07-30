---
name: legionix-triage
description: Compact Legionix symptom-to-evidence diagnostic workflow for GUI, daemon, Linux systems, drivers, updater, and firmware reports. Use before changing code to find the first divergent layer.
---

Use this for a concrete Legionix bug before changing code:

1. Identify the UI, D-Bus, daemon, HAL, kernel, firmware, installer, or
   desktop-session layers involved.
2. Delegate an independent read-only evidence pass when it materially helps:
   `Explore` for bounded symbol/diff/test inventory and ambiguous code or log
   paths, `hardware-safety-auditor` for firmware/sysfs write paths,
   `slint-ui-auditor` for GUI work
   reports.
3. Read the existing detailed logs and run the smallest capability probe.
4. Reproduce only the named safe action; record before/requested/read-back/after.
5. Classify the failure at the first layer where observed state diverges.
6. Change the narrowest layer, add a regression test/log if practical, and run
   the smallest targeted check before broader E2E.

Do not use screenshots when semantic state and logs can prove the result.
