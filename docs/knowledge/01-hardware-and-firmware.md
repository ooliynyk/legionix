# 01 — Hardware and Firmware

## Reference machine

- **Model:** Lenovo Legion Slim 5 14APH8
- **CPU:** AMD Ryzen 7 7840HS (Phoenix, `family=25 model=116`)
- **iGPU:** AMD Radeon 780M (`06:00.0`, `amdgpu`; `boot_vga=1` in
  Switchable mode)
- **dGPU:** NVIDIA RTX 4060 Max-Q (`01:00.0`, vendor `0x10de`)
- **BIOS/EC:** BIOS `MACN38WW`, EC `1.31` (fetched from
  `/sys/class/dmi/id/bios_version` and vendored EC via WMI capability
  query — DO NOT run raw EC-write WMI methods; see hard rules).
- **OS during dev:** CachyOS, Linux kernel 6.13-ish through 7.1.x.
- **Sudo GUI askpass:** plain `sudo` works from a graphical bash because
  `/etc/sudo.conf` points to `ksshaskpass` globally.

`dmidecode -t bios | grep Version` + `/sys/class/dmi/id/product_name`
are the reliable machine-identification path. Do NOT rely on
`/sys/class/dmi/id/board_name` (returns something generic like `LNVNB161216`
across many models).

## Legion firmware WMI surface — GUID table

For the complete published GameZone method/data/event schema and the native
Linux 7.1 versus 7.2 coverage matrix, see
[09-gamezone-wmi-interface.md](09-gamezone-wmi-interface.md).

The known Lenovo firmware surface is split across a handful of WMI GUIDs.
Never assume WMI instance zero: enumerate the method/data instances at runtime.
The bridge accepts a method GUID only when exactly one instance exists and
refuses ambiguous counts; data blocks are decoded per instance.

| Class name                | GUID (upper-case)                        | Purpose |
|---------------------------|------------------------------------------|---------|
| `LENOVO_OTHER_METHOD`     | `DC2A8805-3A8C-41BA-A6F7-092E0089CD3B`   | Feature reads/writes (attributes). Methods **17 = Get_Feature**, **18 = Set_Feature**. |
| `LENOVO_GAMEZONE_DATA`    | `887B54E3-DDDC-4B2C-8B88-68A26A8835D0`   | Firmware-defined dynamic-display/G-Sync method family. Methods **40 = IsSupportGSync**, **41 = GetGSyncStatus**, **42 = SetGSyncStatus**. This is not the dGPU-only route on every model. |
| `LENOVO_FAN_METHOD`       | `92549549-4BDE-4F06-AC04-CE8BF898DBAA`   | Fan control. Legionix uses **5 = Get_Table** and **6 = Set_Table** with fixed validated layouts. Method 3 is not used. |
| `LENOVO_GPU_METHOD`       | Not currently used from Linux — GPU mode reads through `LENOVO_OTHER_METHOD` feature attributes. |
| `CAPABILITY_DATA_00`      | `362A3AFE-3D96-4665-8530-96DAD5BB300E`   | Firmware capability discovery (which features/attributes exist). Mainline's capability-driven WMI work uses this rather than a DMI model list. |
| `LENOVO_FAN_TABLE_DATA`   | `87FB2A6D-D802-48E7-9208-4576C5F5C8D8`   | Per-instance `(mode, fan_id, sensor_id)` records with speed and temperature arrays. Read-only through `wmi_query_block()`. |

**Naming ambiguity.** LenovoLegionLinux Python code uses `LENOVO_OTHER_METHOD`
to mean "everything that isn't fan-specific". Do not confuse with any
Windows-side namespaces — the same GUID is what matters.

## `LENOVO_OTHER_METHOD` — feature attributes (methods 17/18)

Every "attribute" is a 32-bit ID packed from four fields:

```
0x <device:8> <feature:8> <mode:8> <type/extension:8>
   e.g. 0x04030001 = device=fan, feature=RPM, mode=NONE, channel=1
```

Feature IDs (only the ones we use):

| Feature | ID | Notes |
|---------|----|-------|
| `RPM`   | `0x04030001..04` | Current fan RPM. In a complete V3 CapData inventory, exact IDs `0x04030001` and `0x04030002` mean CPU and GPU current fan speed. The low byte/channel by itself is not a portable role label. |
| `GPU_MODE` | `0x00010000` | Raw iGPU policy: 0=Hybrid, 1=iGPU-only, 2=Auto. CapData must declare GET+SET before mutation is exposed. |
| `DYNAMIC_DISPLAY` | `0x00040000` | Optional display-route bit used only to assemble dGPU-only mode. Its absence must not hide raw policy 0/1/2. |
| `CPU_CURRENT_TEMPERATURE` | `0x05040000` | V3 firmware-controller CPU temperature in °C. Read-only; require complete CapData plus VALID+GET. |
| `GPU_CURRENT_TEMPERATURE` | `0x05050000` | V3 firmware-controller GPU temperature in °C. Read-only; require complete CapData plus VALID+GET. |
| `POWER_MODE` (platform profile) | Read from sysfs `/sys/firmware/acpi/platform_profile`, not WMI. |

**Write shape:** `input = u32 attribute_id | u32 value = 8 bytes LE`.

**Read shape:** the bridge sends
`struct { u32 attribute_id; u32 reserved_zero; }` (8 bytes LE), output =
`u32 value`. Keep the second word zero; it is part of the validated method-17
calling convention, not permission to pass another selector.

Return object type on Linux is `union acpi_object`:

- `ACPI_TYPE_INTEGER` — value is `obj->integer.value`.
- `ACPI_TYPE_BUFFER` — parse `obj->buffer.pointer[0..3]` via
  `get_unaligned_le32()`. Firmware sometimes returns int, sometimes
buffer — the module handles both.

GameZone is a separate ABI, not an alternate spelling of OtherMethod.
Methods 40/41 take no payload, but Linux WMI still requires an explicit empty
`acpi_buffer { length=0, pointer=NULL }` descriptor. Passing a NULL descriptor
makes the dispatcher fail before AML is evaluated. Their Integer or four-byte
Buffer result is domain-checked. Method 40 must return `>0`, method 41 exactly
`0` or `1`. Windows MOF/LLT exposes method 42 as integer `Data`, but Linux's
raw ACPI WMI transport uses a one-byte buffer in `{0,1}`, as documented and
implemented by LenovoLegionLinux. MACN38WW AML accepts it through
`ToInteger(Arg2)`. Never substitute the Windows property width or the
eight-byte OtherMethod structure for the proven Linux raw buffer.

Method 42 is also a lifecycle trap: it sends EC mailbox command `0xCA`
(`0→0x25`, `1→0x26`) for the next boot, while method 41 reads current-boot
`MSMF`. A successful setter followed by unchanged method 41 is not a failed
write and must not be “rolled back” with the opposite selector. LLT likewise
does not verify this setter through the getter and asks for a restart across
the dGPU-only boundary. Verify it after reboot with method 41 + method 64 +
Setup + actual DRM ownership.

## Audited BIOS `Graphics Device` route on 82Y5/MACN38WW

The official `MACN38WW` IFR defines `SystemConfig` in EFI variable
`Setup-a04a27f4-df00-4d42-b552-39511302113d`, payload size `0x2bc`.
Its `Graphics Device` question is at payload offset `0x258`:

| Raw byte | IFR choice | Legionix BIOS-route value |
|---:|---|---:|
| `4` | Switchable Graphics (default) | `0` |
| `1` | Discrete Graphics | `1` |

A controlled Windows/Vantage transition to dGPU-only changed that Setup byte
from `4` to `1`. No other byte in `Setup` changed. After reboot, NVIDIA was
`boot_vga=1` and owned both eDP and HDMI; AMD remained bound but had no
connected display. The first Linux probe incorrectly reported GameZone
support methods 40 and 63 as zero because the bridge passed a NULL input
descriptor for no-payload methods. After fixing that ABI bug, the same
firmware reports support `2` for 40, support `3` for 63 and the complete
four-mode GameZone route. `Setup` remains an independent coherence read-back,
not the preferred writer.

`AMD_PBS_SETUP` payload offset `5` also changed from `1` to `2`, but its
meaning and ownership are unresolved. Legionix must never write or infer a
route from that byte.

The bridge may read this Setup route only after exact product `82Y5`, BIOS
`MACN38WW`, variable GUID, size, attributes and raw-domain validation. Writing
remains experimental and is suppressed whenever the coherent GameZone route
is available. The recovery path for the live roundtrip is BIOS Setup →
**Graphics Device** → **Switchable Graphics**.

### Fan/sensor controller generations

Do not mix controller selectors across generations. At upstream revisions
LenovoLegionLinux `7c19579d13ce686cf1e237699b9a78e80d03c977` and
LenovoLegionToolkit `63c173024495bae37283e247f11953a09f79ba11`,
the reusable distinction is:

| LLT controller | Fan-table tuples used for support detection | Live temperature path |
|----------------|---------------------------------------------|-----------------------|
| V1 | sensor `0`, fans `0/1` | `LENOVO_FAN_METHOD` method 8, selectors `3` CPU / `4` GPU |
| V2 | `(fan 0, sensor 3)` CPU and `(fan 1, sensor 4)` GPU | method 8, selectors `3` CPU / `4` GPU |
| V3 | `(fan 1, sensor 4)` CPU and `(fan 2, sensor 5)` GPU | `LENOVO_OTHER_METHOD` method 17, attributes `0x05040000` CPU / `0x05050000` GPU |

Sources: LLT
[`SensorsControllerV1.cs`](https://github.com/BartoszCichecki/LenovoLegionToolkit/blob/63c173024495bae37283e247f11953a09f79ba11/LenovoLegionToolkit.Lib/Controllers/Sensors/SensorsControllerV1.cs),
[`SensorsControllerV2.cs`](https://github.com/BartoszCichecki/LenovoLegionToolkit/blob/63c173024495bae37283e247f11953a09f79ba11/LenovoLegionToolkit.Lib/Controllers/Sensors/SensorsControllerV2.cs),
[`SensorsControllerV3.cs`](https://github.com/BartoszCichecki/LenovoLegionToolkit/blob/63c173024495bae37283e247f11953a09f79ba11/LenovoLegionToolkit.Lib/Controllers/Sensors/SensorsControllerV3.cs),
and LLL
[`FEATURES_AND_TESTING.md`](https://github.com/johnfanv2/LenovoLegionLinux/blob/7c19579d13ce686cf1e237699b9a78e80d03c977/doc/FEATURES_AND_TESTING.md).

The 14APH8 runtime evidence matches V3: CapData00 declares both temperature
attributes with `support=0x3` (VALID+GET), and its Custom-mode fan-table
tuples include `(1,4)`, `(1,1)`, and `(2,5)`. Its booted AML handler for
`LENOVO_FAN_METHOD` implements only methods 5/6, not the legacy method 8.
Consequences:

- exact V3 fan-RPM IDs `0x04030001/02` may label hwmon channels CPU/GPU only
  when each ID occurs exactly once in complete CapData with VALID+GET and its
  RPM read succeeds. Incomplete, duplicate, legacy, or index-only evidence
  stays neutral;
- additional readable V3 RPM IDs retain their technical capability identity
  (`0x04030003/04`) and are auxiliary only when the same complete source has
  identified both CPU and GPU fan roles;
- method 8 with raw table sensor IDs `1/4/5` is forbidden; raw tuple IDs are
  not method-8 selectors;
- CPU/GPU controller temperatures are safe to expose only after complete
  CapData discovery, VALID+GET, one unambiguous Other-method instance, a
  successful read, and a plausible `1..125°C` result;
- raw sensor `1` has no documented live-read ABI. A table using it can be
  preserved and displayed, but cannot be assigned a live temperature by
  analogy;
- controller temperatures are not interchangeable with `k10temp`,
  `amdgpu`, ACPI thermal-zone, or dGPU-driver temperatures. Record both
  domains when validating firmware behavior.

## `LENOVO_FAN_METHOD` — the fan minefield

### Method 3 — Fan_Get_MaxSpeed (historical, not used)

Earlier builds called method 3 and guessed whether its result needed an
`×100` transform. That interpretation is not a portable ABI, so current
Legionix does not call method 3. RPM ceilings come from the explicit
`LENOVO_FAN_TABLE_DATA` speed arrays below.

### Method 5 — Fan_Get_Table

```
in:  u8 sensor_id, u8 fan_id     // {0x03, 0x01} for CPU-Vantage curve
out: struct WMIFanTableRead { u32 FSSL; u32 FSS[0..9]; u32 FSSA; }
```

`FSS0..FSS9` are the ten **fan levels** currently validated as 1..10 that Vantage would send
back. **They are NOT RPMs.** They are level numbers keyed to firmware's
internal RPM curve. This is what the "fan curve editor" in the UI
manipulates.

`FSSL` and `FSSA` — meanings unclear (LLL notes they exist but doesn't
document them precisely). We treat them as opaque.

**Selector limitation:** the validated legacy method-family query uses
`{0x03, 0x01}` and returns one 44-byte curve. Those bytes are not the raw
`(sensor_id, fan_id)` keys from `LENOVO_FAN_TABLE_DATA`, so do not derive or
guess alternate selectors from that data block. A future runtime capability
must describe selector semantics before Legionix can expose multiple editable
curves portably.

### Method 6 — Fan_Set_Table

The input is a separate 32-byte packed buffer, not method 5's 44-byte
response. **Byte offsets matter:** each level goes at a specific offset (see
`legionix_curve_offsets[]` in `legionix-wmi-bridge.c`). The kernel
module validates each level is in `[1, 10]` before writing and rejects
`EINVAL` for out-of-range or decreasing curves. Firmware would silently reject
or clamp invalid values otherwise. Before method 6 the bridge snapshots method
5; a failed/mismatched read-back restores and verifies that exact prior curve.

### Zero/off and per-stage minimums

LLT does not define one universal minimum vector: its V1 controller permits
zero on stages 1..7 and uses minima 1/3/5 on the last stages, while later
controllers use non-zero early minima. LLL's raw paths accept zero but do not
provide a portable controller-generation capability. This machine has also
read back a higher value after a lower requested stage, proving firmware-side
clamping exists.

Therefore `0 = off` must not be exposed merely because another model accepts
it. Until runtime firmware data declares the controller/minimum vector (or a
separately validated ABI does), Legionix retains the proven 1..10 transport
contract, verifies read-back and reports clamps. Kernel, HAL, daemon, saved
config and UI all enforce a non-decreasing curve; the editor maps pointer Y to
the nearest firmware RPM level.

A zero in a firmware **RPM table** is different from fan-curve level zero: it
can be a legitimate stopped-fan measurement for an otherwise valid ten-entry
table. Preserve it as RPM evidence; it does not authorize writing level `0`.

### `LENOVO_FAN_TABLE_DATA` — the temperature-threshold data block

**This is a WMI data block, not a method.** Read via `wmi_query_block()`
in kernel space. In Windows land it's:

```csharp
[WmiInstance(NamespacePath = @"root\WMI", ClassName = "LENOVO_FAN_TABLE_DATA")]
```

The fixed 72-byte WMI record is:

| Offset | Width | Field |
|--------|-------|-------|
| `0` | `u16 LE` | `Mode` |
| `2` | `u16 LE` | `Fan_Id` |
| `4` | `u32 LE` | `FanTableSize` |
| `8` | `u16 LE[10]` | `FanTable_Data` (RPM) |
| `28` | `u32 LE` | `Sensor_ID` |
| `32` | `u32 LE` | `SensorTableSize` |
| `36` | `u16 LE[10]` | `SensorTable_Data` (controller thresholds) |
| `56` | 16 bytes | remaining WMI metadata; preserve raw until each property offset is independently validated |

This layout is confirmed by the Windows WMI property types, LLT tuple queries,
and every record observed on the 14APH8. Reading byte 1 (the high byte of
`Mode`) as fan ID and byte 2 (the low byte of `Fan_Id`) as sensor ID produced
the false `F0/S1`, `F0/S2` labels; `Sensor_ID` is a 32-bit field at offset
28, not a byte at offset 2.

For the observed Custom records:

- `(fan 1, sensor 4)` is the V3 CPU table;
- `(fan 2, sensor 5)` is the V3 GPU table;
- `(fan 1, sensor 1)` is an additional CPU-fan demand table whose sensor name
  and live-read ABI remain unknown.

These are simultaneous controller inputs evaluated through strongest-demand
selection, not one literal single-sensor table. However, their threshold
layout is intentionally complementary and creates an effective low → middle →
high envelope:

- sensor 1 supplies the only distinct low-temperature steps `40 → 45 → 50`;
  its remaining `127` entries disable that input's higher stages;
- GPU sensor 5 repeats `53` across the first four stages, then supplies the
  middle steps `56 → 59 → 63 → 68 → 74`;
- CPU sensor 4 repeats `67` across the first four stages, then extends the high
  tail `72 → 76 → 80 → 83 → 88 → 92`.

For the active curve `[L1,L3,L4,L7,L8,L10,…]`, the repeated first-four
thresholds in the CPU/GPU tables mean those tables do not create separate
temperature steps for `L1/L3/L4`; sensor 1 does. This is why the three records
look and behave like consecutive low/middle/high sections even though the EC
still evaluates independent sensors in parallel and overlapping GPU/CPU
ranges use the strongest demand. `FanTable_Data` holds speeds and
`SensorTable_Data` holds thresholds in the firmware controller's sensor
domain. Do not relabel them as one CPU-package temperature axis.

### 14APH8 live fan-demand validation (2026-07-25)

The corrected V3 endpoints made a bounded live response test possible. The
starting state was Custom profile, curve
`[1,3,4,7,8,10,10,10,10,10]`, firmware CPU/GPU `50/50°C`, and fans
`2900/3000 RPM`. Every curve write went through daemon `SetFanCurve`, used
firmware read-back, had an independent timed rollback, and restored the exact
starting curve.

Results:

- **Sensor 1 is a real low-temperature demand table.** With temperatures held
  at `50/50°C`, changing only curve point 3 from `L4` to `L5` eventually moved
  the fans from `2900/3000` to `3300/3300 RPM`, exactly the fifth RPM entry.
  Restoring `L4` returned them to `2900/3000`. This proves that the
  `(fan 1, sensor 1)` record participates at the observed low temperature; it
  does not identify what physical sensor 1 measures.
- **Sensor 5 is the V3 GPU controller input.** One `vkcube` raised
  `amdgpu edge` to `55°C` while the firmware GPU value was only `51°C`, with
  no fan transition. Four iGPU `vkcube` workloads raised the firmware GPU
  value through its `53°C` threshold while firmware CPU remained below its
  `67°C` threshold. After about 14 seconds of controller dwell/ramp delay,
  fan 2 reached the table's `L7 = 4500 RPM`; fan 1 simultaneously reached its
  own `L7 = 4200 RPM`. The EC therefore synchronizes both physical fans to the
  strongest demand even though the triggering tuple is keyed to fan 2.
- **Sensor 4 remains dynamically inconclusive, not disproven.** A fast
  CPU-only crypto workload reached firmware CPU `67°C` while firmware GPU
  stayed `51°C`. Five workers later held CPU at `67–68°C` for 11 samples with
  GPU at `51–52°C`, but no fan ramp began before GPU heat-soak reached its own
  `53°C` threshold. The GPU experiment established an approximately
  14-second response delay, so this machine cannot safely provide a long
  enough CPU-only dwell before the GPU input becomes a confounder. Do not
  claim dynamic proof of the CPU table, and do not raise power limits or chase
  the `72–92°C` thresholds to obtain it.

Timing is part of the firmware contract observed here: upward fan response can
lag a crossed threshold by roughly 14 seconds, and downward deceleration can
retain the higher RPM for roughly two minutes after temperature and curve
return to baseline. A test must wait for both temperatures **and RPM** to
recover before starting the next scenario; temperature-only cooldown is not
enough.

This test also demonstrates why driver sensors are unsuitable as threshold
oracles. `amdgpu edge` and the V3 GPU controller differed by four degrees and
responded at different rates. Record the capability-gated controller value,
driver value, both RPMs, curve read-back, and profile once per second.

The bridge enumerates `wmi_instance_count()` and queries every instance,
validates the fixed 72-byte record and exposes exact tuples through
`fan_table`. `fan_max_rpm` is one cross-record ceiling. Do not map raw
`Fan_Id` directly to hwmon indices: generations use different ID schemes
(the reference firmware has `fan_id=0`, while newer LLT mappings use 1/2/3).

## Fan RPM and controller-temperature live values

Through standard hwmon after the bridge or an in-tree driver registers it.
The bridge probes up to four GET-capable RPM feature channels and registers
only successful reads; it does not assume two fans or assign CPU/GPU labels
from channel numbers. On V3 firmware it also registers labelled `CPU` and
`GPU` temperature channels only when the exact method-17 attributes are
declared VALID+GET and return a plausible value. No probe-by-guess fallback is
allowed.

## Sensors used from bare sysfs

- **CPU package temperature:** `/sys/class/hwmon/hwmonN/temp*_input` filtered
  by `name=k10temp` (Ryzen). This is not the firmware-controller CPU value.
- **Firmware-controller CPU/GPU:** bridge hwmon labels `CPU` / `GPU` when the
  V3 capability-gated WMI attributes exist.
- **GPU temperature (dGPU active):** `/sys/class/hwmon/hwmonN/name=nvidia`
  when the Nvidia driver is loaded; unavailable in iGPU-only mode.
- **AC online:** `/sys/class/power_supply/*/type == "Mains"` **AND**
  `/online == "1"`. Do NOT use `battery.state == "Charging"` — a charged
  battery on AC reports `"Full"` and reads as offline. See `sample_ac_online`.
- **NVMe / drive temps:** `/sys/class/hwmon/hwmonN/name=nvme` +
  `temp1_input`. Multiple NVMes → `nvme:1`, `nvme:2` i18n keys.

## Battery charge modes and instance discovery

Prefer a standard Battery `charge_types` endpoint discovered under
`/sys/class/power_supply/*` when it advertises `Standard` and `Long_Life`.
`Fast`, `Standard`, and `Long_Life` form one mutually exclusive state:
enabling rapid charge selects `Fast`, enabling conservation selects
`Long_Life`, and disabling a switch selects `Standard` only when that
switch's mode is currently active.

Only when no compatible standard endpoint exists may Legionix fall back to
`rapid_charge` / `conservation_mode` under a discovered `VPC2004:*` device.
Never hardcode `BAT0`, `VPC2004:00`, or `lenovo-wmi-other-0`; suffixes are
enumeration details, not ABI.

## Lighting on the reference 14APH8

Live Linux LED inventory exposes only `platform::kbd_backlight` (0..2) and
`platform::fnlock`; there is no power-button LED class device. The known
Lenovo lighting ABI used by LLT/LLL has IDs `0` (keyboard), `3` (panel/Y
logo), and `5` (I/O-port labels). Those controls are brightness/on-off, not an
arbitrary RGB power-button ring.

Lenovo's exact-model PSREF calls the ring **"RGB lighting on power button"**,
but documents no independent control for it. Current upstream Linux GameZone
code treats blue/white/red/purple as firmware-owned thermal-profile
indicators, not as a lighting endpoint. LLT likewise has no power-button
feature beyond changing the thermal profile.

The official `MACN38WW` changelog lists only security work and no lighting
feature. A read-only extraction of the official `WinMACN38WW.fd` HII strings
also found no `Power Button Light`, `Power LED`, or equivalent setup item.
Newer Legion generations may expose `Power Button Light -> Always Off` in
UEFI, but reports for those machines are not evidence that the 82Y5/14APH8
firmware has the same option.

The power-button colour is therefore currently firmware-owned and follows the
thermal/platform profile. Legionix may change it indirectly by applying the
corresponding profile, but must not invent an EC offset or unknown lighting ID
to override the colour independently. Revisit only if capability data or an
upstream driver exposes a documented power-button lighting endpoint.

## Platform profile (Balanced / Performance / Quiet)

Standard kernel interface, no WMI needed:

- Read: `/sys/firmware/acpi/platform_profile`
- Choices: `/sys/firmware/acpi/platform_profile_choices`
- Write: root-only (polkit-gated in `legionixd`).

Vantage's "Custom" mode maps to no kernel-visible profile — Vantage sets
custom fan levels via method 6 without changing platform_profile.

## `/sys/bus/pci` — dGPU fallback discovery

When `nvidia_drm`/`nvidia` modules are unloaded (either by our runtime
unload or firmware iGPU-only mode), the DRM device disappears from
`/dev/dri/card*`. Falling back:

```
for d in /sys/bus/pci/devices/*; do
    read vendor < "$d/vendor"        # 0x10de = Nvidia
    read class  < "$d/class"         # 0x030000 or 0x030200 = VGA / 3D
    [ -f "$d/driver" ] && continue   # skip bound devices
    # unbound Nvidia — this is a SuspendedNvidiaGpu case
done
```

`/proc/driver/nvidia/version` still exists as long as ANY nvidia kernel
module is resident, even without a bound DRM device. Use it for a stale
"model" string when the driver was recently unloaded.

`power_state` at `/sys/bus/pci/devices/<addr>/power_state` reports
`D0`..`D3cold`. `D3cold` = firmware-side power gate (physical rail off).
Runtime-unloaded Nvidia typically sits at `D3hot`; iGPU-only firmware
mode gets it to `D3cold` from cold boot.

## Upstream WMI capability work (7.2 series)

The upstream 7.2-series Lenovo WMI work is valuable chiefly because it
reads the firmware capability data and creates only attributes the
firmware declares readable/writable. It adds CPU/GPU tuning attributes,
battery charge-type limiting, per-device debugfs diagnostics and a
capability-data dump. Port that *discovery principle*, not a kernel-version
test.

Important terminology trap: upstream `gpu_mode` is **GPU power-limit
mode** (a tuning attribute). It is not the user-facing GPU working mode.
Working modes use the legacy Other-Method attributes below and must stay
separate in both UI and API.

Capability Data 01 also provides mode-specific stock defaults. Legionix stores
those as immutable `baselines.json` evidence, separate from user presets.

Capability Data 00 is one authority for GPU working-mode shape. The
`support` bitmask decodes as bit0=VALID, bit1=GET, bit2=SET. When the
complete table declares `GPU_MODE` GET+SET and `DYNAMIC_DISPLAY` is either
absent or declared with the VALID bit clear (16APH8/M3CN49WW reports
`support=0x6`), that is an authoritative "no usable dynamic-display route"
and the bridge exposes raw policy modes 0/1/2.

GameZone 63/64/65 is an independent, exact iGPU-policy provider:
method 63 must return non-zero, method 64 must return `0/1/2`, and method 65
takes one `u32`. It may expose those three modes even when OtherMethod
CapData is unavailable. When both policy providers are complete, Legionix
prefers GameZone for mutation but requires both reads to agree before and
during every transaction.

A coherent WMI display-route provider can supplement either policy provider
and expose the toolkit-style mode 3 abstraction. OtherMethod dynamic display
remains primary when complete CapData declares it VALID+GET+SET. Otherwise a
single GameZone instance may use 40/41/42 after support `>0` and a domain-valid
`0/1` read. Two usable WMI display routes must agree or WMI combined-mode
mutation is hidden as a capability conflict. This abstraction is not universal
proof of the machine's physical display route. On the audited 82Y5/MACN38WW,
official AML, live support/get results and agreement with the independent BIOS
`Graphics Device` value jointly prove the GameZone route. A failed or partial
CapData query is unknown OtherMethod capability, never evidence that dynamic
display is absent. There is
deliberately no WMI-Get probe fallback for `DYNAMIC_DISPLAY`: firmware
answers Get on unimplemented attributes with the CapData default (observed
`1` on 16APH8), which once produced a phantom read-only `DGpuOnly` on a
machine with no dGPU enumerated on PCI.
The generic firmware-attributes `default_value` is usually Custom/no-mode and
must never be relabelled Performance. Fan-table rows are attached to a stock
baseline only by a matching raw mode; missing evidence remains partial.

### GPU working-mode protocol

There is no model allow-list. Probe these endpoints on the current boot:

| Firmware endpoint | Meaning | Exposed working modes |
|---|---|---|
| `0x00010000` iGPU mode | OtherMethod default / iGPU-only / auto policy | Accepted only from complete GET+SET CapData; cross-checked when GameZone policy also exists. |
| GameZone methods 63/64/65 | GameZone default / iGPU-only / auto policy | Independent exact provider for `0/1/2`; preferred over a coherent OtherMethod provider. |
| `0x00040000` dynamic display switching | Primary route for the internal-display bit | GET is required for any combined read; GET+SET is required for any combined mutation. Missing/failed evidence is never treated as `off`. |
| GameZone methods 40/41/42 | Firmware-defined dynamic-display/G-Sync bit | Accepted only with one instance, support `>0`, and status in `0/1`; on 82Y5 it is also cross-checked against BIOS Setup. |
| BIOS `Setup` → `Graphics Device` | Exact next-boot Switchable/Discrete display route on 82Y5/MACN38WW | Read-only coherence evidence after exact platform/variable validation; GameZone remains the preferred writer. |

For the WMI combined-route abstraction, the state is: Hybrid = iGPU default + dynamic display off;
iGPU-only = iGPU-only + off; Auto = auto + off; dGPU-only = iGPU default
+ dynamic display on. The bridge snapshots and transacts the canonical
`(IGPUMode,GSync)` pair through one selected route; non-canonical pairs are
diagnosed, never normalized implicitly. BIOS Setup is an independent
configured-state read-back; neither it nor a successful GameZone write claims
the live DRM topology changed. Display-route changes require reboot; do not
restart a live compositor or kill session processes to try to force them.

## Do NOT run these commands on the reference laptop

- Any raw `wmi_evaluate_method` call to unknown method IDs — hard freezes
  happen on this firmware. Five hard power-offs, unsaved work loss.
- `dkms remove ... --all` without unmounting `/lib/modules/$(uname -r)/`
  — dkms can wedge itself into a state where a fresh build fails until
  a manual `rm -rf /var/lib/dkms/legionix-wmi-bridge/*/`.
- Writing arbitrary values to `/etc/modprobe.d/*legionix*.conf` — leave
  polkit-gated `legionixd` in charge (see `03-dgpu-lifecycle.md`).
