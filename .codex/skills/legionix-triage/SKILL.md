---
name: legionix-triage
description: Compact Legionix symptom-to-evidence diagnostic workflow.
---

Use this for a concrete Legionix bug before changing code:

1. Identify the UI, D-Bus, daemon, HAL, kernel, and firmware layers involved.
2. Read the existing detailed logs and run the smallest capability probe.
3. Reproduce only the named safe action; record before/requested/read-back/after.
4. Classify the failure at the first layer where observed state diverges.
5. Change the narrowest layer, add a regression test/log if practical, and run
   the smallest targeted check before broader E2E.

Do not use screenshots when semantic state and logs can prove the result.
