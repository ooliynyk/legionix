# 09 — Lenovo GameZone WMI interface and Linux coverage

## Scope and evidence

“GameZone” is used for two related but different things:

1. the firmware method class `LENOVO_GAMEZONE_DATA`, GUID
   `887B54E3-DDDC-4B2C-8B88-68A26A8835D0`;
2. the wider Lenovo gaming WMI family: GameZone methods, events, capability
   data, `LENOVO_OTHER_METHOD`, fan methods and data blocks.

This page lists the complete GameZone method schema currently published from
Lenovo's binary MOF, then separates it from what Linux actually implements.
A method being present in the MOF is **not** proof that every firmware
supports it. Capability methods, domain validation and an exact per-boot
interface count remain mandatory.

Version comparison was made on 2026-07-26 against:

- the installed `7.1.2-3-cachyos` kernel on the reference 14APH8;
- upstream Linux [`v7.1` GameZone
  source](https://github.com/torvalds/linux/blob/v7.1/drivers/platform/x86/lenovo/wmi-gamezone.c);
- upstream Linux [`v7.2-rc4` GameZone
  source](https://github.com/torvalds/linux/blob/v7.2-rc4/drivers/platform/x86/lenovo/wmi-gamezone.c),
  tag commit `1590cf0329716306e948a8fc29f1d3ee87d3989f`.

There was no final `v7.2` tag at the audit date. The GameZone driver source is
byte-for-byte unchanged between upstream `v7.1`, `v7.2-rc4` and the audited
upstream `master`. The large 7.2 expansion is in the companion
[`lenovo-wmi-other`
driver](https://github.com/torvalds/linux/blob/v7.2-rc4/drivers/platform/x86/lenovo/wmi-other.c),
not in `lenovo-wmi-gamezone`.

The out-of-tree `legionix-wmi-bridge` also completed a source/API build
against prepared upstream `v7.2-rc4` headers. That check validates kernel API
compatibility; hardware behavior still requires capability-gated read-back
on a machine actually booted into 7.2.

## Firmware method class

The authoritative published schema is in the kernel's
[`lenovo-wmi-gamezone` documentation](https://docs.kernel.org/7.1/wmi/devices/lenovo-wmi-gamezone.html).
Inputs and outputs below are the MOF types. Do not substitute the
eight-byte `LENOVO_OTHER_METHOD` argument for a GameZone argument.

| ID | Firmware method | Input | Output | Function family |
|---:|---|---|---|---|
| 4 | `IsSupportGpuOC` | — | `u32` | dGPU overclock capability |
| 11 | `GetVersion` | — | `u32` | ASL interface version |
| 12 | `IsSupportFanCooling` | — | `u32` | forced fan-cooling capability |
| 13 | `SetFanCooling` | `u32` | — | forced fan-cooling on/off |
| 14 | `IsSupportCpuOC` | — | `u32` | CPU overclock capability |
| 15 | `IsBIOSSupportOC` | — | `u32` | BIOS overclock capability |
| 16 | `SetBIOSOC` | `u32` | — | enable/disable BIOS overclock |
| 18 | `GetCPUTemp` | — | `u32` | legacy controller CPU temperature |
| 19 | `GetGPUTemp` | — | `u32` | legacy controller GPU temperature |
| 20 | `GetFanCoolingStatus` | — | `u32` | forced fan-cooling status |
| 21 | `IsSupportDisableWinKey` | — | `u32` | Windows-key lock capability |
| 22 | `SetWinKeyStatus` | `u32` | — | Windows-key lock state |
| 23 | `GetWinKeyStatus` | — | `u32` | Windows-key lock state |
| 24 | `IsSupportDisableTP` | — | `u32` | touchpad lock capability |
| 25 | `SetTPStatus` | `u32` | — | touchpad lock state |
| 26 | `GetTPStatus` | — | `u32` | touchpad lock state |
| 30 | `GetKeyboardfeaturelist` | — | `u32` | keyboard feature bitmap/list |
| 31 | `GetMemoryOCInfo` | — | `u32` | memory-overclock information |
| 32 | `IsSupportWaterCooling` | — | `u32` | water-cooling capability |
| 33 | `SetWaterCoolingStatus` | `u32` | — | water-cooling state |
| 34 | `GetWaterCoolingStatus` | — | `u32` | water-cooling state |
| 35 | `IsSupportLightingFeature` | — | `u32` | lighting capability |
| 36 | `SetKeyboardLight` | `u32` | — | keyboard light off / maximum |
| 37 | `GetKeyboardLight` | — | `u32` | keyboard-light state |
| 38 | `GetMacrokeyScancode` | `u32 index` | `u32` | macro-key scan code |
| 39 | `GetMacrokeyCount` | — | `u32` | macro-key count |
| 40 | `IsSupportGSync` | — | `u32` | dynamic-display/G-Sync route capability |
| 41 | `GetGSyncStatus` | — | `u32` | dynamic-display/G-Sync route state |
| 42 | `SetGSyncStatus` | `u32` in MOF | — | dynamic-display/G-Sync route state |
| 43 | `IsSupportSmartFan` | — | `u32` | thermal-profile interface version |
| 44 | `SetSmartFanMode` | `u32` | — | thermal/platform profile |
| 45 | `GetSmartFanMode` | — | `u32` | thermal/platform profile |
| 46 | `GetSmartFanSetting` | — | `u32` | smart-fan setting mode |
| 47 | `GetPowerChargeMode` | — | `u32` | power/charge mode |
| 48 | `GetProductInfo` | — | `u32` | gaming product information |
| 49 | `IsSupportOD` | — | `u32` | panel OverDrive capability |
| 50 | `GetODStatus` | — | `u32` | panel OverDrive state |
| 51 | `SetODStatus` | `u32` | — | panel OverDrive state |
| 52 | `SetLightControlOwner` | `u32` | — | lighting-control ownership |
| 53 | `SetDDSControlOwner` | `u32` | — | dynamic-display-switch control ownership |
| 54 | `IsRestoreOCValue` | `u32 index` | `u32` | query/clear restore-OC flag |
| 55 | `GetThermalMode` | — | `u32` | real thermal mode |
| 56 | `GetBIOSOCMode` | — | `u32` | BIOS OC-switch state |
| 59 | `GetHardwareInfoSupportVersion` | — | `u32` | hardware-info interface version |
| 60 | `GetCpuFrequency` | — | `u32` | CPU core-0 maximum frequency |
| 62 | `IsACFitForOC` | — | `u32` | adapter suitability for OC |
| 63 | `IsSupportIGPUMode` | — | `u32` | iGPU-mode capability/modes |
| 64 | `GetIGPUModeStatus` | — | `u32` | iGPU working mode |
| 65 | `SetIGPUModeStatus` | `u32 mode` | `u32 return code` | iGPU working mode |
| 66 | `NotifyDGPUStatus` | `u32 status` | `u32 return code` | notify firmware of dGPU state |
| 67 | `IsChangedYLog` | — | `u32` | Y-logo change flag |
| 68 | `GetDGPUHWId` | — | string | dGPU hardware identifier |

IDs absent from this table are absent from the published GameZone MOF. They
must not be probed by guessing. In particular, method numbers and input
layouts from `LENOVO_OTHER_METHOD` or `LENOVO_FAN_METHOD` are not
interchangeable with this class.

### Domain contracts Legionix has validated

Only a small subset has a sufficiently exact cross-model contract for current
Legionix use:

- methods 40/41/42 form one dynamic-display route. Method 40 must return
  non-zero, method 41 must return exactly `0` or `1`, and mutation accepts
  only `0` or `1`;
- methods 40/41 have no payload, but Linux `wmi_evaluate_method()` still
  requires a non-NULL descriptor for an empty input buffer. A NULL descriptor
  fails before the firmware AML runs;
- method 42 has two API layers: Windows MOF/LLT exposes integer `Data`, while
  Linux's raw `wmi_evaluate_method()` transport uses the one-byte buffer
  documented and implemented by LenovoLegionLinux. MACN38WW AML converts
  `Arg2` with `ToInteger()` and accepts `0/1`. A four-byte Linux buffer
  returned ACPI success but did not change method-41 state on the reference
  firmware; the bridge therefore uses the proven raw `u8` shape and never
  sends the OtherMethod two-word structure;
- method 41 is **not** method 42's completion read-back on MACN38WW. Method 41
  reads the settled current-boot EC field `MSMF`; method 42 sends mailbox
  selector `0x25`/`0x26` through command `0xCA` for the next boot. Three
  controlled Linux probes (four-byte/one-byte payloads and a twelve-second
  observation window) all left method 41 at the current boot value. The old
  transaction then sent the opposite method-42 value as a “rollback,” thereby
  cancelling the valid pending request;
- LLT confirms the lifecycle boundary: `GSyncFeature.SetStateAsync()` invokes
  the setter without getter verification, and the Hybrid-mode UI requires a
  restart when entering or leaving dGPU-only. Legionix therefore treats a
  successful method-42 transport result as accepted/reboot-pending. It never
  invents immediate method-41 or Setup confirmation and never sends an
  opposite rollback merely because those current-boot values remain stable;
- methods 43/44/45 are owned by the in-tree GameZone driver. Legionix uses
  the resulting standard `platform_profile` interface, not raw WMI calls;
- Lenovo Legion Toolkit commit
  [`63c17302`](https://github.com/BartoszCichecki/LenovoLegionToolkit/tree/63c173024495bae37283e247f11953a09f79ba11)
  establishes the methods-63/64/65 family: support must be non-zero; method
  64 returns `Default=0`, `IGPUOnly=1`, or `Auto=2`; method 65 consumes one
  `u32 mode`. Its returned integer has no portable success-code semantics, so
  Legionix requires exact bounded method-64 read-back;
- method 66 remains a separate dGPU lifecycle notification. Its status
  domain and equivalence to OtherMethod `0x02070000` are not established, so
  Legionix does not call it.

The bridge prefers the complete GameZone 63/64/65 policy family when present.
If capability-declared OtherMethod `0x00010000` is complete too, both reads
must agree at discovery and on every transaction read. A mismatch suppresses
all working-mode mutation. The selected dynamic-display provider remains an
independent capability: GameZone 40/41/42 plus policy 63/64/65 exposes the
four-mode LLT abstraction; policy 63/64/65 without G-Sync exposes only its
native three modes. That canonical pair is a toolkit/provider model, not
universal proof of a machine's physical display route.

## Thermal modes and public Linux profile API

The in-tree driver maps these firmware values:

| Raw mode | Firmware meaning | Linux profile |
|---:|---|---|
| `0x01` | Quiet | `low-power` |
| `0x02` | Balanced | `balanced` |
| `0x03` | Performance | `performance` |
| `0xe0` | Extreme, interface version 6+ | `max-power` |
| `0xff` | Custom | `custom` |

The driver's only user-space interface is the standard per-driver
platform-profile node:

```text
/sys/class/platform-profile/platform-profile-N/name
/sys/class/platform-profile/platform-profile-N/choices
/sys/class/platform-profile/platform-profile-N/profile
```

`name` must be `lenovo-wmi-gamezone`. Legionix deliberately prefers this
per-driver node over the legacy aggregate
`/sys/firmware/acpi/platform_profile`.

The driver calls only:

- 43 to determine support/interface version;
- 45 to read the active mode;
- 44 to set the active mode.

It also consumes the thermal-mode event and publishes a kernel notifier so
`lenovo-wmi-other` can resolve profile-dependent Capability Data 01 pages.
It does **not** expose arbitrary GameZone methods, G-Sync, iGPU working mode,
fan curves, lighting, macro keys, OC data or dGPU notification to user space.

Extreme mode is exposed only for interface version 6+ and is suppressed by a
DMI quirk on machines with a known incomplete BIOS implementation.

## Companion data blocks

### CPU OC data

GUID `B7F3CA0A-ACDC-42D2-9217-77C6C628FBD2`.

Each instance has `u32` fields: tune ID, default value, current OC value,
minimum, maximum, scale, OC order, non-OC order and interval in milliseconds.
Linux 7.1/7.2 documents this block but the GameZone driver does not expose it.

### GPU OC data

GUID `887B54E2-DDDC-4B2C-8B88-68A26A8835D0`.

Each instance has `u32` fields: P-state ID, clock ID, default value, current
offset, minimum offset, maximum offset, scale, OC order and non-OC order.
Linux 7.1/7.2 documents this block but the GameZone driver does not expose it.

The reference 14APH8 advertises two instances of this data block. That is
inventory evidence only, not authorization to write an OC method.

## Event interfaces

| GUID | Published event | Payload |
|---|---|---|
| `BC72A435-E8C1-4275-B3E2-D8B8074ABA59` | fan-cooling finished | `u32 EventId` |
| `D320289E-8FEA-41E0-86F9-611D83151B5F` | smart-fan mode changed | `u32 mode`, `u32 Fn+Q version` |
| `D320289E-8FEA-41E1-86F9-611D83151B5F` | smart-fan setting changed | `u32 mode` |
| `D320289E-8FEA-41E0-86F9-711D83151B5F` | power-charge mode changed | `u32 mode` |
| `D320289E-8FEA-41E0-86F9-911D83151B5F` | real thermal mode changed | `u32 mode` |

The reference firmware also advertises
`D320289E-8FEA-41E0-86F9-811D83151B5F`, but its schema is absent from the
published kernel GameZone MOF. Keep it as an unknown event; do not assign a
meaning from the numeric sequence.

Linux 7.1 and 7.2 implement only the `...911D...` thermal-mode event in
`lenovo-wmi-events`. It validates the raw mode before notifying GameZone and
the platform-profile class.

## Linux 7.1 versus 7.2

### `lenovo-wmi-gamezone`

There is no functional delta: v7.1 and v7.2-rc4 are identical. Both provide
the five potential platform profiles, event propagation and the internal
thermal-mode notifier. Neither provides the rest of the firmware method
surface.

### `lenovo-wmi-other` expansion in 7.2

Upstream 7.1 exposes three Capability Data 01 tunables:

- `ppt_pl1_spl`;
- `ppt_pl2_sppt`;
- `ppt_pl3_fppt`.

Upstream 7.2-rc4 expands the capability-gated firmware-attributes inventory
to:

- CPU: `cpu_temp`, `ppt_cpu_cl`, `ppt_pl1_apu_spl`, `ppt_pl1_spl`,
  `ppt_pl1_spl_cl`, `ppt_pl1_tau`, `ppt_pl2_sppt`, `ppt_pl2_sppt_cl`,
  `ppt_pl3_fppt`, `ppt_pl3_fppt_cl`, `ppt_pl4_ipl`,
  `ppt_pl4_ipl_cl`;
- GPU: `dgpu_boost_clk`, `dgpu_didvid`, `dgpu_enable`, `gpu_mode`,
  `gpu_nv_ac_offset`, `gpu_nv_bpl`, `gpu_nv_cpu_boost`, `gpu_nv_ctgp`,
  `gpu_nv_ppab`, `gpu_temp`.

Only records actually declared by Capability Data 01 appear. The 7.2
`gpu_mode` is a **GPU power-limit mode**, not Hybrid/iGPU-only/Auto/dGPU-only
working mode.

The same series also adds:

- standard battery power-supply extensions for `charge_types`
  (`Standard`/`Long_Life`) and `charge_behaviour`
  (`auto`/`force-discharge`) when Capability Data 00 declares them and
  `ideapad_laptop` does not already own an equivalent interface;
- read-only Capability Data dumps under
  `/sys/kernel/debug/lenovo_wmi/<WMI-device>/capdata`;
- broader CPU/GPU attribute identifiers.

Fan hwmon support already exists in upstream 7.1 and remains in 7.2:
`fanX_input`, `fanX_target`, `fanX_div`, and, with
`LENOVO_FAN_TEST_DATA`, `fanX_min`/`fanX_max`. `fanX_target` is one requested
RPM (with `0=auto`), not the ten-stage firmware fan curve.

Debugfs is diagnostic and is not a stable application UAPI. Legionix may
record it as evidence but must not make privileged product writes depend on
parsing debugfs.

## Reference 14APH8 on `7.1.2-3-cachyos`

The installed kernel has much of the upstream 7.2 Other-driver series
backported despite its 7.1 version number. Runtime capability, not
`uname -r`, is therefore authoritative.

The first bridge build reported this inventory incorrectly because it passed
NULL instead of an explicit empty ACPI input descriptor:

- one GameZone method instance;
- false support `0` for methods 40 and 63;
- false inventory `0 1 2`;
- a failed direct EFI Runtime write was then mistakenly explored as the main
  route.

After the empty-descriptor fix, live read-back on the same boot is:

- method 40 support `2`; method 41 status `1`; methods 40/41/42 usable;
- method 63 support `3`; method 64 policy `0`; methods 63/64/65 usable;
- combined mode `3` and advertised modes `0 1 2 3`;
- `gpu_route=gamezone`, with OtherMethod and GameZone policy reads coherent;
- BIOS `Setup` → `Graphics Device` independently reads Discrete
  (`SystemConfig`, GUID `A04A27F4-DF00-4D42-B552-39511302113D`, size
  `0x2bc`, offset `0x258`, raw `1`).

Official MACN38WW DSDT explains those values exactly: method 40 returns `2`;
41 reads EC field `MSMF`; 42 sends EC mailbox command `0xCA` with selector
`0x25` or `0x26`; method 63 returns `3`; 64 reads the iGPU policy; and 65
writes it then invokes the firmware transition helper. This is the same
four-state composition used by LLT:
`(GSync off, policy 0/1/2)` and `(GSync on, policy 0)`.

The different AML data sources are semantically important. A mailbox call
returning ACPI success proves delivery, not that `MSMF` or EFI `Setup` must
change in the running boot. Immediate method-41 mismatch is expected across a
dGPU-only boundary. Only a reboot followed by fresh method-41, method-64,
Setup and DRM topology evidence can verify the new physical route.

The Windows/Vantage roundtrip remains independent evidence:

- a Windows-native before/after WMI capture returned GameZone
  `(support40,status41,support63,policy64)=(2,0,3,0)` in Hybrid and
  `(2,1,3,0)` after dGPU-only, directly confirming the canonical pair
  transition `(0,0)→(1,0)`;
- the same capture enumerated all 23 Capability Data 00 rows:
  OtherMethod `GPU_MODE 0x00010000` is `VALID+GET+SET`, while
  `DYNAMIC_DISPLAY 0x00040000` is explicitly unsupported. This independently
  supports using OtherMethod only as the cross-checked policy provider and
  GameZone as the display-route provider. The normalized table, raw artifact
  hashes and PowerShell-capture limitations are recorded in
  [gpu-display-routing-82y5.md](10-gpu-display-routing-82y5.md#windows-native-wmi-capture);
- after the Discrete reboot NVIDIA was `boot_vga=1` and owned eDP plus HDMI,
  while AMD was bound with no connected display;
- native profiles: `low-power balanced performance max-power custom`;
- current profile: `custom`;
- `max-power` proves the driver's method-43 support result was at least
  version 6; the exact number is not exported;
- 23 Capability Data 00 and 70 Capability Data 01 instances;
- native firmware-attributes:
  `cpu_temp`, `gpu_nv_ac_offset`, `gpu_nv_ctgp`, `gpu_temp`, `ppt_cpu_cl`,
  `ppt_pl1_spl`, `ppt_pl2_sppt`, `ppt_pl3_fppt`;
- the standard battery `charge_types` file advertises
  `Fast Standard Long_Life`;
- no native `lenovo_wmi_other` hwmon device on this boot. This firmware does
  not advertise the `B642801B-...` fan-test data block required by the
  in-tree driver's fan registration path;
- the Legionix bridge still supplies `legionix` hwmon plus `fan_curve`,
  `fan_table`, GPU working-mode and profile-tunable endpoints.

The native `cpu_temp`/`gpu_temp` firmware attributes are thermal **limits**
(85–100°C and 75–87°C on this firmware), not live temperatures. Do not feed
them into dashboard telemetry. Live controller temperature uses the separate
Capability Data 00 attributes described in
[hardware-and-firmware.md](01-hardware-and-firmware.md).

## Can 7.2 replace `legionix-wmi-bridge`?

Not yet for the full current feature set.

| Legionix capability | Preferred native interface | 7.2 status | Bridge still needed on reference firmware? |
|---|---|---|---|
| platform profile | per-driver `platform-profile` | complete | no |
| Custom CPU/GPU limits | `firmware-attributes/lenovo-wmi-other-*` | capability-gated, broad 7.2 list | no for advertised attributes |
| rapid/conservation charge mode | battery `charge_types` | complete when advertised | no |
| force-discharge | battery `charge_behaviour` | new in 7.2 when advertised | no if Legionix exposes this later |
| live fan RPM | `lenovo_wmi_other` hwmon | native only with required fan capability data | yes on 14APH8 |
| one fan RPM target | `fanX_target` | native; not a curve | not equivalent |
| ten-stage fan curve | none | not implemented | yes |
| exact fan/sensor threshold table | none | not implemented | yes |
| live V3 controller CPU/GPU temperatures | none | thermal limits are not sensors | yes |
| GPU working modes 0/1/2/3 | none | 7.2 `gpu_mode` means power-limit mode; raw GameZone 63/64/65 is not exported | yes |
| GameZone dynamic-display 40/41/42 | none | not exposed | yes |
| BIOS Setup `Graphics Device` route | none | no equivalent stable display-route UAPI in v7.2-rc4 | yes on audited 82Y5/MACN38WW |
| dGPU deactivate/notify | none | not exposed | yes |
| standard-profile CapData01 editing | no stable native UAPI | active Custom attributes only; debugfs is read-only diagnostic | yes |

The install decision must therefore be capability-shaped:

1. prefer standard/native endpoints independently on every kernel;
2. use the bridge only for an endpoint with no semantically equivalent
   native provider on the current boot;
3. skip DKMS entirely only when every Legionix feature requested by the
   product has a native endpoint with the same units, validation and
   read-back semantics;
4. never use `kernel >= 7.2` as a proxy for firmware capability.

Current Legionix already follows this rule for platform profiles,
firmware-attributes, battery charge types and fan RPM source selection. The
remaining bridge-only rows above are why the installer must still build DKMS
on 7.2 for full functionality. If a later kernel closes those rows, add
per-endpoint discovery first, then make DKMS optional from the resulting
complete matrix.

## Safety boundary

- Do not raw-probe methods merely because the MOF marks them
  `Implemented`; known bad calls can hard-freeze Lenovo firmware.
- Never invoke an action method until its capability/read method, value
  domain, input buffer width and restoration path are established.
- Do not conflate GameZone `GSync` with variable-refresh-rate policy. On the
  audited 82Y5/MACN38WW, AML, live support/get read-back and BIOS-route
  coherence prove that it participates in display routing.
- Do not treat GameZone iGPU policy value `3` as dGPU-only. The documented
  policy domain ends at `2`; dGPU-only is the canonical pair
  `(IGPUMode=0,GSync=1)` only where both method families are proven.
- Do not use a current-state getter as rollback authority for a next-boot
  mailbox setter. First prove that setter and getter represent the same
  lifecycle phase; method 42 versus method 41 is the counterexample.
- Do not infer or write the correlated `AMD_PBS_SETUP` payload offset 5; its
  meaning remains unresolved.
- Do not conflate 7.2 `gpu_mode` with GPU working mode.
- Do not treat a thermal-limit attribute as live temperature.
- Prefer exact runtime providers and capabilities over DMI or kernel-version
  allow-lists.
