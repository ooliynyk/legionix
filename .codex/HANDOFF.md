# Legionix handoff — 2026-07-25 (V3 fan-curve CPU/GPU readout)

## Current milestone

- Branch `main`; workspace version `0.3.57`.
- The V3 fan-table decoder, controller-temperature endpoints, live-response
  evidence, and detailed KB are synchronized with `origin/main` through
  `bce0c83`.
- The GUI now recognizes only the validated three-record V3 layout and presents
  exactly two point rows:
  - CPU thresholds `40,45,50,67,72,76,80,83,88,92`, composed from
    `(fan 1,sensor 1)` low stages followed by `(fan 1,sensor 4)` high stages;
  - GPU thresholds `53,53,53,53,56,59,63,68,74,74` from
    `(fan 2,sensor 5)`.
- Composition requires exactly those three complete Custom records, matching
  fan-1 RPM tables, and the sensor-1 `127` disabled tail. Any inconsistency
  preserves every raw table/identity.
- Targeted composition/fallback tests, the Slint headless readout contract,
  `cargo fmt --check`, `cargo check -p legionix-gui`, and `git diff --check`
  pass. The current Codex session does not have the `legionix-ui` MCP enabled,
  so no live semantic MCP assertion was claimed; no hardware write occurred.
- Kernel module compiles for running `7.1.2-3-cachyos`; `cargo check -p
  legionix-hal` and `git diff --check` pass.
- DKMS `0.3.56` is installed, signed, and now loaded for the running kernel;
  loaded and installed `srcversion` both equal
  `FBD63A61107531B8D614EA7`. Its source
  SHA-256 `c9134c488fab638a479e7de1114afd7f81ec057733000c1f3f598601d8c2eab9`
  matches the committed bridge source exactly. The owner explicitly
  authorized stopping Legionix processes; exact daemon/GUI/tray processes
  were stopped, the zero-refcount module was reloaded, and all three were
  restarted successfully without touching the desktop session.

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
- They are simultaneous strongest-demand inputs, but their thresholds
  intentionally form an effective low/middle/high envelope: sensor 1 provides
  distinct `40/45/50` steps then disables its tail with `127`; GPU repeats 53
  for the first four stages then provides the middle range; CPU repeats 67 for
  the first four stages then provides the high tail. This confirms the
  owner's ordering observation without treating the records as one
  single-sensor table.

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

## Live E2E results

- Corrected `fan_table` read-back exposes Custom records:
  `(fan 1,sensor 4)`, `(fan 1,sensor 1)`, `(fan 2,sensor 5)`.
- Bridge hwmon exposes `CPU=0x05040000`, `GPU=0x05050000`; discovery verdicts
  are both true. Initial clean baseline was controller `50/50°C`, curve
  `[1,3,4,7,8,10,10,10,10,10]`, fans `2900/3000 RPM`, profile `custom`.
- Sensor-1 marker: daemon `SetFanCurve` changed only point 3 `L4→L5`.
  Firmware read-back matched; at unchanged `50/50°C`, fans ramped to
  `3300/3300`, exactly L5. Timed watchdog plus explicit restore returned the
  exact curve and `2900/3000`. Sensor 1 is active at low temperatures, but its
  physical meaning/live endpoint remains unknown.
- GPU scenario: four `vkcube` processes used only AMD 780M. Firmware GPU rose
  through 53°C while firmware CPU stayed below 67°C; after about 14 seconds
  fan 2 reached exact L7 `4500 RPM` and fan 1 synchronized at `4200 RPM`.
  A single `vkcube` had shown `amdgpu edge=55°C` while controller GPU was only
  51°C, proving the driver sensor is not a threshold oracle.
- CPU scenario: AVX crypto reached firmware CPU 67°C with GPU 51°C. Five
  workers held CPU 67–68°C for 11 samples while GPU remained 51–52°C, but no
  fan response began before GPU heat-soak reached 53°C. Dynamic isolation of
  sensor 4 is therefore inconclusive, not failed; stronger/hotter testing was
  refused. LLT static mapping remains the identity evidence.
- EC upward response delay was about 14 seconds; downward RPM hysteresis after
  the GPU scenario lasted roughly two minutes. All workloads are gone, final
  controller temperature is `52/51°C`, fans `2900/3000`, curve and profile
  exactly restored. No GPU mode, power policy, EC-direct path, method-8 call,
  display manager, compositor, or session was touched.

## Environmental cleanup

- The initial hot baseline was caused mainly by unused NordLayer 3.5.0:
  its enabled service had spent 1d18h CPU time in an expired-token retry loop.
  At the owner's explicit request the package, service/socket, namespaced
  journal, `/etc/nordlayer`, runtime directory, account, and group were
  removed. Snapper pre/post snapshots are 851/852.
- A Firefox RDD media-decoder process had also consumed ~66% of one core for
  over five hours and ignored SIGTERM before becoming defunct. It now consumes
  no CPU; Firefox was not restarted and no unsafe permanent sandbox-disable
  preference was added.

## Remaining acceptance work

1. Commit and push the V3 CPU/GPU readout change.
2. In a future session started with
   `codex --config 'mcp_servers.legionix-ui.enabled=true'`, run a read-only
   semantic assertion that the live Custom point readout exposes only localized
   CPU and GPU rows. Do not apply or edit the curve for that check.
