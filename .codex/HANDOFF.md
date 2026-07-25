# Legionix handoff — 2026-07-25 (V3 fan-table/live-temperature validation)

## Current milestone

- Branch `main`; fix commit `e828541` (`0.3.56`) is synchronized with
  `origin/main`.
- Worktree is clean.
- Kernel module compiles for running `7.1.2-3-cachyos`; `cargo check -p
  legionix-hal` and `git diff --check` pass.
- DKMS `0.3.56` is installed and signed for the running kernel; its source
  SHA-256 `c9134c488fab638a479e7de1114afd7f81ec057733000c1f3f598601d8c2eab9`
  matches the committed bridge source exactly. Do not hot-reload it; ask the
  owner for a planned reboot before live validation.

## Verified defect and fix

- `LENOVO_FAN_TABLE_DATA` is a fixed 72-byte record. The old bridge emitted
  `fan_id=data[1]` and `sensor_id=data[2]`, causing false `F0/S1` and `F0/S2`
  labels.
- Correct decoded fields are `Mode=u16 LE @0`, `Fan_Id=u16 LE @2`, and
  `Sensor_ID=u32 LE @28`. All IDs are range-checked before narrowing to the
  HAL's byte-sized contract.
- The observed Custom tuples therefore decode as:
  - `(fan 1, sensor 4)` — LLT V3 CPU table;
  - `(fan 1, sensor 1)` — additional CPU-fan demand table, sensor meaning and
    live endpoint unknown;
  - `(fan 2, sensor 5)` — LLT V3 GPU table.
- They are simultaneous controller inputs, not proven sequential pieces of one
  temperature curve. Sensor-1 tails at `127` are likely inactive points, but
  that interpretation remains non-authoritative.

## Firmware temperature ABI

- Upstream evidence is pinned in
  `docs/knowledge/01-hardware-and-firmware.md`:
  LenovoLegionLinux commit
  `7c19579d13ce686cf1e237699b9a78e80d03c977` and LenovoLegionToolkit commit
  `63c173024495bae37283e247f11953a09f79ba11`.
- LLT V1/V2 uses `LENOVO_FAN_METHOD` method 8 with selectors 3/4. LLT V3 does
  not: it reads CPU `0x05040000` and GPU `0x05050000` through
  `LENOVO_OTHER_METHOD` method 17.
- This 14APH8's complete runtime CapData00 declares both V3 attributes
  `support=0x3` (VALID+GET). Its booted AML Fan-method handler contains methods
  5/6 only, so guessed method-8 calls are forbidden.
- The bridge now publishes labelled standard hwmon CPU/GPU temperatures only
  with complete CapData00, exact VALID+GET, one Other-method instance,
  successful read, and a `1..125°C` result. Sensor 1 has no fallback.

## Live-test safety state

- The old `0.3.55` module remains loaded in memory; `0.3.56` is the installed
  next-boot module. No module reload or firmware write occurred in this
  investigation.
- Baseline: profile `custom`, firmware curve
  `[1,3,4,7,8,10,10,10,10,10]`, CPU limit 85°C, fans approximately
  4600/4800 RPM. Re-read immediately before any test.
- The previous sample (~58°C, 27% CPU, 17 W) failed the cooldown precondition.
  Do not load-test until CPU/controller ≤55°C, utilization <10%, and package
  power <10 W continuously for 60 seconds.
- For each scenario change at most one curve point and only upward, read back,
  use ≤10 seconds of bounded load, stop load first, cool below 65°C, then
  restore and verify the exact prior curve.
- Abort immediately at controller/k10temp/acpitz ≥78°C, >5°C rise in 2 s, fan
  RPM <1800 or >20% fall while temperature rises, missing telemetry, curve or
  profile mismatch, WMI error, or rollback error.
- No direct EC access, guessed WMI methods, curve decreases/zero, GPU-mode
  change, module unload, or compositor/display-session restart.

## Remaining acceptance work after reboot

1. Confirm loaded module is the newly installed `0.3.56` DKMS build.
2. Verify `fan_table` emits the three corrected Custom tuples and hwmon exposes
   labelled controller CPU/GPU temperatures.
3. Record 1 Hz controller CPU/GPU, k10temp, amdgpu/acpitz, fan RPM, curve, and
   profile through idle/cooldown.
4. Run separate bounded CPU and iGPU workloads with the upward-only marker
   protocol. This can validate CPU table 4 and GPU table 5 response
   correlation; sensor 1 remains indirect because firmware exposes no live
   read ABI.
5. Restore the exact baseline curve/profile, verify read-back, update this
   handoff with results, and report the precise evidence boundary.
