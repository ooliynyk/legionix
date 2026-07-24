# 01 — Hardware and Firmware

## Reference machine

- **Model:** Lenovo Legion Slim 5 14APH8
- **CPU:** AMD Ryzen 7 7840HS (Phoenix, `family=25 model=116`)
- **iGPU:** AMD Radeon 780M (`06:00.0`, `amdgpu`, `boot_vga=1`)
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

The known Lenovo firmware surface is split across a handful of WMI GUIDs.
Never assume WMI instance zero: enumerate the method/data instances at runtime.
The bridge accepts a method GUID only when exactly one instance exists and
refuses ambiguous counts; data blocks are decoded per instance.

| Class name                | GUID (upper-case)                        | Purpose |
|---------------------------|------------------------------------------|---------|
| `LENOVO_OTHER_METHOD`     | `DC2A8805-3A8C-41BA-A6F7-092E0089CD3B`   | Feature reads/writes (attributes). Methods **17 = Get_Feature**, **18 = Set_Feature**. |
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
0x <feature_id:16> <mode:8> <extension:8>
   e.g. 0x02010005 = feature=RPM, mode=NONE, extension=fan_id (1=CPU, 2=GPU)
```

Feature IDs (only the ones we use):

| Feature | ID | Notes |
|---------|----|-------|
| `RPM`   | `0x0201` | Current fan RPM. Extension = fan_id. |
| `GPU_MODE` | `0x00010000` | Raw iGPU policy: 0=Hybrid, 1=iGPU-only, 2=Auto. CapData must declare GET+SET before mutation is exposed. |
| `DYNAMIC_DISPLAY` | `0x00040000` | Optional display-route bit used only to assemble dGPU-only mode. Its absence must not hide raw policy 0/1/2. |
| `POWER_MODE` (platform profile) | Read from sysfs `/sys/firmware/acpi/platform_profile`, not WMI. |

**Write shape:** `input = u32 attribute_id | u32 value = 8 bytes LE`.

**Read shape:** `input = u32 attribute_id`, output = `u32 value`.

Return object type on Linux is `union acpi_object`:

- `ACPI_TYPE_INTEGER` — value is `obj->integer.value`.
- `ACPI_TYPE_BUFFER` — parse `obj->buffer.pointer[0..3]` via
  `get_unaligned_le32()`. Firmware sometimes returns int, sometimes
  buffer — the module handles both.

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

Shape: records preserve raw `(mode, fan_id, sensor_id)` bytes and return
`FanTable_Data[10]` (speeds) + `SensorTable_Data[10]` (temperature
thresholds in the firmware controller's sensor domain). Do not label those
thresholds as CPU-package °C: `k10temp` and the controller sensor can diverge.

The bridge enumerates `wmi_instance_count()` and queries every instance,
validates the fixed 72-byte record and exposes exact tuples through
`fan_table`. `fan_max_rpm` is one cross-record ceiling. Do not map raw
`Fan_Id` directly to hwmon indices: generations use different ID schemes
(the reference firmware has `fan_id=0`, while newer LLT mappings use 1/2/3).

## Fan RPM live values

Through standard hwmon after the bridge or an in-tree driver registers it.
The bridge probes up to four GET-capable RPM feature channels and registers
only successful reads; it does not assume two fans or assign CPU/GPU labels
from channel numbers.

## Sensors used from bare sysfs

- **CPU temperature:** `/sys/class/hwmon/hwmonN/temp*_input` filtered by
  `name=k10temp` (Ryzen) or `name=amdgpu` for iGPU temp. Legion doesn't
  publish CPU temp via WMI — we go direct.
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

Capability Data 00 is also the authority for GPU working-mode shape. The
`support` bitmask decodes as bit0=VALID, bit1=GET, bit2=SET. When the
complete table declares `GPU_MODE` GET+SET and `DYNAMIC_DISPLAY` is either
absent or declared with the VALID bit clear (16APH8/M3CN49WW reports
`support=0x6`), that is an authoritative "no usable dynamic-display route"
and the bridge exposes raw policy modes 0/1/2. Mode 3 exists only when both
attributes declare VALID+GET+SET. A failed or partial CapData query is
unknown capability, never evidence that dynamic display is absent. There is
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
| `0x00010000` iGPU mode | default / iGPU-only / auto policy | Required and domain-validated. |
| `0x00040000` dynamic display switching | route internal display to dGPU | GET is required for any combined read; GET+SET is required for any combined mutation. Missing/failed evidence is never treated as `off`. |

The combined state is: Hybrid = iGPU default + dynamic display off;
iGPU-only = iGPU-only + off; Auto = auto + off; dGPU-only = iGPU default
+ dynamic display on. A display route can require reboot; do not restart a
live compositor or kill session processes to try to force it.

## Do NOT run these commands on the reference laptop

- Any raw `wmi_evaluate_method` call to unknown method IDs — hard freezes
  happen on this firmware. Five hard power-offs, unsaved work loss.
- `dkms remove ... --all` without unmounting `/lib/modules/$(uname -r)/`
  — dkms can wedge itself into a state where a fresh build fails until
  a manual `rm -rf /var/lib/dkms/legionix-wmi-bridge/*/`.
- Writing arbitrary values to `/etc/modprobe.d/*legionix*.conf` — leave
  polkit-gated `legionixd` in charge (see `03-dgpu-lifecycle.md`).
