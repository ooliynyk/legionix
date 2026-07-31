# 10 — GPU display routing on 82Y5/MACN38WW

## Scope and conclusion

This is the evidence record for Lenovo Legion Slim 5 14APH8, product `82Y5`,
BIOS `MACN38WW`. It distinguishes three evidence layers:

1. the legacy WMI iGPU policy (`0=Default`, `1=iGPU-only`, `2=Auto`);
2. GameZone dynamic-display/G-Sync methods 40/41/42;
3. the BIOS Setup `Graphics Device` value and post-boot DRM topology used as
   independent coherence/read-back evidence.

Windows/Vantage changed the audited `Setup` byte from raw `4` (Switchable) to
raw `1` (Discrete), while the canonical GameZone state became
`(IGPUMode=0,GSync=1)`. The first Linux bridge falsely reported support
methods 40 and 63 as zero: it passed a NULL input descriptor for no-payload
WMI methods, so evaluation failed before firmware AML ran. With an explicit
empty descriptor, the same boot reports support `2`/`3`, mode `3`, all four
modes and a coherent Discrete Setup value.

This page records observations and the experimental implementation boundary.
It does not declare the write path production-ready. Promotion requires the
controlled both-way reboot roundtrip below.

## Evidence provenance

| Artifact or observation | Exact evidence |
|---|---|
| Reference hardware | Legion Slim 5 14APH8, product `82Y5` |
| Running firmware | BIOS `MACN38WW`, EC `1.31` |
| Official Lenovo package | `macn38ww.exe` |
| Package SHA-256 | `ccbfd2e3b15905bfeaa4bc33cc37273ccc7e944845386838118943b1ab17b652` |
| IFR source | `SetupUtility` extracted from the official package with UEFIExtract and decoded with IFRExtractor-RS |
| Pre-Windows variable snapshot | `/var/tmp/legionix-gpu-probe-before/` |
| Windows-native WMI capture | `data-findings-troubleshootings-and-inputs/output.txt`, SHA-256 `b0f6318b098e3094370c9b43635232682efa027ef59c7b1bbd4f3664929af15b` |
| Windows Capability Data/class capture | `data-findings-troubleshootings-and-inputs/два read-only заміри.txt`, SHA-256 `c92cbd889ba6e5e08c635bd41ac690c6ca3d77479cd469dccd32475fbe50cb40` |
| Installed kernel during live probe | `7.1.2-3-cachyos` |
| Audited upstream 7.2 source | tag `v7.2-rc4`, commit `1590cf0329716306e948a8fc29f1d3ee87d3989f` |
| Repository state at provenance check | HEAD `cbb6ba6`, workspace version `0.3.67` |

The firmware package checksum can be reproduced with `sha256sum` before any
extraction. EFI evidence was collected by read-only copies from efivarfs,
then compared offline with `stat`, `od`/`xxd`, `cmp -l` and hashes. Raw WMI
action methods were not guessed or invoked.

## Timeline

| Stage | Action | Result |
|---|---|---|
| Baseline Linux boot | Snapshot relevant EFI variables and WMI/DRM state | `Setup[0x258]=4`; Switchable topology |
| Windows measurement | Select dGPU-only through Lenovo Vantage, then boot Linux | `Setup[0x258]=1`; NVIDIA became boot VGA and owned the displays |
| Windows-native WMI comparison | Read four `LENOVO_GAMEZONE_DATA` methods before and after the Windows transition | Exact pair changed from `(GSync=0, IGPUMode=0)` to `(1,0)` while support stayed `2`/`3` |
| Variable diff | Compare full pre/post efivarfs files | One `Setup` payload byte changed; one unresolved `AMD_PBS_SETUP` byte also changed; `HybridGraphicsVariable` was identical |
| Broken WMI comparison | Read the old bridge inventory | Policy stayed raw `0`; false modes `0 1 2`; false GameZone support 40/63=`0` |
| KDE login failure | Inspect DRM numbering, session pins and journal from console | Stale pin named nonexistent `/dev/dri/card2`; KWin could not open a DRM device |
| Recovery | Disable the stale user pin and remove the root Xorg pin through Legionix D-Bus | Persistent bad configuration removed without restarting the display manager or compositor |
| Firmware analysis | Decode official MACN38WW IFR | `SystemConfig`/`Setup`, offset `0x258`, raw `4=Switchable` default and `1=Discrete` |
| DSDT + LLT audit | Disassemble official MACN38WW DSDT and compare LLT `63c1730` | AML proves methods 40–42 and 63–65 plus the four canonical pairs |
| Bridge root cause | Compare Linux in-tree/LLL WMI calls with Legionix | NULL no-arg input descriptor prevented AML execution; Linux method 42 requires LLL's raw one-byte buffer despite the Windows MOF integer surface |
| Corrected live probe | Install fixed bridge and read capability/sysfs/D-Bus state | support40=`2`, status41=`1`, support63=`3`, policy64=`0`, route=`gamezone`, modes=`0 1 2 3`, current mode=`3` |
| Route ownership fix | Audit HAL and EFI fallback | Complete GameZone route wins; EFI Setup provider remains read-only coherence evidence |

## Exact IFR and EFI-variable contract

The official IFR declares:

| Field | Value |
|---|---|
| VarStore name | `SystemConfig` |
| EFI variable name | `Setup` |
| GUID | `A04A27F4-DF00-4D42-B552-39511302113D` |
| Payload size | `0x2bc` (700 bytes) |
| Question | `Graphics Device` |
| VarOffset | `0x258` |
| Switchable choice | raw `4`, default |
| Discrete choice | raw `1` |

The efivarfs file is 704 bytes: four little-endian attribute bytes followed by
the 700-byte payload. Its observed attributes are `0x7`
(`NON_VOLATILE | BOOTSERVICE_ACCESS | RUNTIME_ACCESS`), and the file carries
efivarfs' immutable flag. Therefore file position `604` zero-based, or byte
`605` in `cmp -l`'s one-based output, is payload offset `0x258`.

The product-facing translation is intentionally smaller than the raw IFR
domain:

| Product value | Meaning | Raw Setup byte |
|---:|---|---:|
| `0` | Switchable | `4` |
| `1` | Discrete | `1` |

Any other raw value, size, GUID, attribute mask, product or BIOS version is a
protocol rejection, not a new mode to infer.

### Why direct efivarfs mutation is rejected

A userspace write would have to clear efivarfs' immutable inode flag, replace
the complete 704-byte file in one system call and reliably restore the flag.
That is not an acceptable product transaction:

- a crash between the two inode operations can leave the variable writable;
- userspace cannot hold the kernel's EFI-variable lock across
  read/modify/write/read-back;
- a stale full-image snapshot can overwrite an unrelated BIOS setting changed
  concurrently;
- a successful file write alone does not prove firmware retained the exact
  image or attributes;
- process failure makes full rollback and a persistent write lockout
  unreliable.

The narrow kernel provider avoids the efivarfs inode path entirely and holds
`efivar_lock()` across the exact-image transaction. This is why “the file is
root-writable after `chattr -i`” is not capability or safety evidence.

## Pre/post Windows variable diff

| Variable | Before | After Vantage dGPU-only | Interpretation |
|---|---:|---:|---|
| `Setup`, payload `0x258` | `4` | `1` | Exact IFR-backed `Graphics Device` route |
| Rest of `Setup` payload | — | byte-for-byte identical | No second Setup field participated |
| `HybridGraphicsVariable` | identical | identical | Not the measured route selector |
| `AMD_PBS_SETUP`, file position 10 / payload offset 5 | `1` | `2` | Correlated but unresolved; never write |

Full-file checksums and sizes:

| Variable | Size | Before SHA-256 | After SHA-256 |
|---|---:|---|---|
| `Setup` | 704 | `e55e01dd65b60ebca3a67fcedac5580aed8bdf6fb5a2ef48e29549c105fd929e` | `e8bb8406c510f5478ad3f2406b8f314f99f4db653664db70905e293be8bc7102` |
| `AMD_PBS_SETUP` | 1284 | `c77559ea353c0c1631bf56f5d5ce8d6aa5431393b4211842456f57bb63e92a37` | `5106d87096b6ddddc4f9e63d3f56c19fecbcdb6530f3f1c33ce3d41964e8d9ae` |
| `HybridGraphicsVariable` | 7 | `0dc58ab9a74073cd538f6df04886c04caad70b0debdcd05ef0d08379e592736a` | unchanged |
| `AmdSetupPHX` | 1667 | `abcf4fde7601268c06a15ff5e5fa25b54f3fad91f087ba30347f2402f2e0e87d` | unchanged |
| `AodSetupPhx` | 804 | `ed159a3ac5bb45774d8e3f7aba5e8af238ce86f9e9e32d3a5fddd636fa3d3232` | unchanged |
| `Custom` | 704 | `1cbd5a23f249914dfefb811091c34207034081e8035fd2776038694a412dbb14` | unchanged |

For `Setup`, `cmp -l` reported only one-based whole-file position `605`,
octal `4→1`: file offset `0x25c`, hence payload offset `0x258` after the
four-byte attributes. For `AMD_PBS_SETUP`, it reported only position `10`,
`1→2`: file offset `9`, hence payload offset `5`.

`AMD_PBS_SETUP` is an IFR VarStore of size `0x500`, GUID
`A339D746-F678-49B3-9FC7-54CE0F9DF226`. The extracted visible IFR questions
do not reference VarStoreId `1`, so there is no validated question, value
domain or independent recovery contract for payload offset 5. Its change is
recorded only to prevent it being rediscovered and guessed later.

Conceptual read-only reproduction:

```sh
stat -c '%s' /sys/firmware/efi/efivars/Setup-<guid>
od -An -tx4 -N4 /sys/firmware/efi/efivars/Setup-<guid>
cmp -l <saved-before>/Setup-<guid> \
  /sys/firmware/efi/efivars/Setup-<guid>
```

Do not use shell redirection, `dd`, `chattr`, `efivar`, or direct efivarfs
writes to change these files.

## Windows-native WMI capture

The repository contains two user-collected, read-only PowerShell captures
from the same Windows/Vantage investigation. Preserve the original files:
they contain extremely long console lines and spacing, so documentation
normalizes the records but does not rewrite the evidence.

### Direct GameZone before/after values

`output.txt` invokes these methods on the active
`LENOVO_GAMEZONE_DATA` instance `ACPI\PNP0C14\GMZN_0`, in this exact order:

1. `IsSupportGSync`;
2. `GetGSyncStatus`;
3. `IsSupportIGPUMode`;
4. `GetIGPUModeStatus`.

The returned `Data` values and WMI `ReturnValue` flags were:

| Capture | G-Sync support | G-Sync status | iGPU-mode support | iGPU-mode status | WMI return flags |
|---|---:|---:|---:|---:|---|
| Before | `2` | `0` | `3` | `0` | `True` for all four calls |
| After Vantage dGPU-only | `2` | `1` | `3` | `0` | `True` for all four calls |

Only method 41's settled G-Sync/display-route status changed. Both capability
values and method 64's iGPU policy remained stable. This is independent,
Windows-native confirmation of the LLT four-state mapping:

```text
Hybrid       = (GSync=0, IGPUMode=0)
dGPU-only    = (GSync=1, IGPUMode=0)
```

The capture proves the settled states on the two sides of the Windows
transition. It does not by itself prove which Windows setter Vantage used or
that method 41 must update before reboot. The setter/lifecycle conclusion
instead comes from MACN38WW AML, LLT's implementation and the controlled Linux
method-42 probes.

### Exact Capability Data 00 inventory

`два read-only заміри.txt` contains all 23 active
`LENOVO_CAPABILITY_DATA_00` instances exposed by this firmware. `Capability`
is a bit mask defined by the upstream Lenovo WMI driver:

- `0x1` = VALID;
- `0x2` = GET;
- `0x4` = SET.

Therefore `0x3` is read-only, `0x7` is read/write, `0x1` is only a valid
metadata row without a declared accessor, and `0x0` is not supported.
`DefaultValue` is capability metadata, not a live state read.

| Instance | Attribute ID | Capability | Default | Known meaning / treatment |
|---:|---:|---:|---:|---|
| 0 | `0x00010000` | `0x7` | `0` | LLT `IGPUMode`; OtherMethod policy 0/1/2 is RW |
| 1 | `0x00020000` | `0x1` | `1` | unresolved valid-only legacy feature; do not call |
| 2 | `0x00030000` | `0x7` | `0` | LLT `FlipToStart`; RW |
| 3 | `0x00040000` | `0x0` | `0` | LLT NVIDIA dynamic-display attribute is explicitly unsupported |
| 4 | `0x00050001` | `0x0` | `0` | LLT AMD SmartShift mode row, unsupported |
| 5 | `0x00050002` | `0x0` | `0` | LLT AMD skin-temperature tracking row, unsupported |
| 6 | `0x00060000` | `0x0` | `0` | unresolved, unsupported |
| 7 | `0x03010001` | `0x7` | `0` | LLT Instant Boot on AC; RW |
| 8 | `0x03010002` | `0x7` | `0` | LLT Instant Boot through USB-PD; RW |
| 9 | `0x03020000` | `0x0` | `0` | unresolved PSU-family row, unsupported |
| 10 | `0x03030000` | `0x3` | `1` | unresolved firmware/adapter value; read-only |
| 11 | `0x04010000` | `0x1` | `1` | unresolved fan-family metadata; no declared GET/SET |
| 12 | `0x04020000` | `0x7` | `0` | LLT full-speed fan control; RW |
| 13 | `0x04030001` | `0x7` | `1` | fan channel 1 RPM; RW capability |
| 14 | `0x04030002` | `0x7` | `1` | fan channel 2 RPM; RW capability |
| 15 | `0x05010000` | `0x3` | `1` | unresolved controller/sensor value; read-only |
| 16 | `0x05040000` | `0x3` | `1` | current controller CPU temperature; read-only |
| 17 | `0x05050000` | `0x3` | `1` | current controller GPU temperature; read-only |
| 18 | `0x000B0000` | `0x1` | `0` | unresolved valid-only legacy feature; do not call |
| 19 | `0x000E0000` | `0x0` | `0` | LLT AI-chip row, unsupported |
| 20 | `0x01080000` | `0x0` | `0` | unresolved CPU-family base row, unsupported |
| 21 | `0x02050000` | `0x7` | `1` | unresolved GPU-family feature; capability says RW, but no product contract exists |
| 22 | `0x00140000` | `0x0` | `0` | unresolved, unsupported |

The unresolved labels are intentional. Numeric packing or an AML branch is
not enough to invent a product semantic, unit, value domain or safe setter.

This inventory independently validates the bridge's current provider
selection:

- `0x00010000=0x7` authorizes the OtherMethod 0/1/2 policy provider;
- `0x00040000=0x0` rejects OtherMethod as the display-route provider;
- GameZone methods 40–42 independently report support `2`, a domain-valid
  status and a usable setter, so GameZone owns the display-route bit;
- the combined GameZone pair is what makes mode 3 available;
- `0x05040000/0x05050000=0x3` authorize non-mutating live controller
  temperature reads;
- `0x04030001/02=0x7` alone does not make native Linux fan-target writes
  safe: upstream also requires the separate fan min/max constraint data,
  which this boot does not advertise.

The same facts are visible after boot in the corrected bridge:
`gpu_policy=gamezone+other`, `gpu_route=gamezone`,
`dynamic_display_unsupported=1`, GameZone support `0x2/0x3`,
`cpu_temperature_get=1`, `gpu_temperature_get=1`, and modes `0 1 2 3`.

### Class inventory and failed guessed methods

The additional PowerShell command enumerated 41 Lenovo WMI classes, including
`LENOVO_GAMEZONE_DATA`, `LENOVO_OTHER_METHOD`,
`LENOVO_CAPABILITY_DATA_00`, `LENOVO_CAPABILITY_DATA_01`, fan, lighting,
overclocking, panel, event and discrete-data classes. Its formatted
`CimClassMethods.Keys` field was empty for every class. That is a limitation
of this capture and must not be recorded as “all classes have no methods”:
the four GameZone methods above succeeded on the same system.

Calls to the LLT-known names
`Get_Legion_Device_Support_Feature` and
`Get_Device_Current_Support_Feature` on `LENOVO_OTHER_METHOD` returned
`HRESULT 0x80041002` (`method not found`) on this firmware/schema. This means
those optional legacy method names are absent here. It does not invalidate
`GetFeatureValue`/`SetFeatureValue`, Capability Data, or the separate
GameZone class, and it must never trigger guessed raw method IDs.

## Live PCI and DRM topology after Discrete reboot

| Device | PCI | DRM | Driver | `boot_vga` | Connected outputs |
|---|---|---|---|---:|---|
| AMD Radeon 780M | `06:00.0` | `card0` | `amdgpu` | `0` | none |
| NVIDIA RTX 4060 | `01:00.0` | `card1` | `nvidia` | `1` | `eDP-1`, `HDMI-A-1`, both enabled |

Useful non-waking probes are `lspci -nnk`, the PCI `driver` symlink,
`boot_vga`, DRM connector `status`/`enabled`, and `/dev/dri/by-path`.
`nvidia-smi` is intentionally not the primary probe because it can wake an
Optimus dGPU and distort the state being measured.

This topology proves that the Discrete choice took effect after reboot. It
does not imply that writing `Setup` rearranges a live compositor or DRM graph.

Telemetry follows the live topology, not merely the stored selector. In a
true Discrete boot, NVIDIA `D0`/active state and available metrics are
expected because it drives the panel. In Switchable or iGPU-only state,
Legionix must not launch an intrusive vendor query merely to populate the
dashboard: existing telemetry tests require pre-existing runtime use or an
active NVIDIA display before querying `nvidia-smi`.

## WMI and GameZone observations: false unsupported result

The old loaded bridge reported:

| Signal | Observed value |
|---|---|
| `gpu_working_modes` | `0 1 2` |
| current WMI working policy | `0` |
| raw WMI policy | `0` |
| GameZone method 40, `IsSupportGSync` | `0` |
| GameZone method 63, `IsSupportIGPUMode` | `0` |
| EFI BIOS graphics route | Discrete |

The old bridge's detailed capability verdict was
`gpu_policy=other`, `gpu_route=raw`, `gpu_raw_policy_rw=1`,
`gpu_combined_rw=0`, `dynamic_display_unsupported=1`; every GameZone
G-Sync/iGPU support, getter and setter bit was zero. Its module reference
count was zero and no holders were found, but it was out-of-tree/unsigned
tainted (`OE`).

Those zeros were a Legionix bug, not firmware capability evidence.
`legionix_wmi_evaluate_u32()` forwarded `input=NULL` to
`wmi_evaluate_method()` for every no-payload GameZone support/get method.
Linux's in-tree Lenovo helper and LenovoLegionLinux both pass
`struct acpi_buffer { 0, NULL }`. The WMI dispatcher requires that descriptor;
without it, the call fails before `WMAA` evaluates the requested method ID.

Method 42 exposed a cross-OS ABI trap. LLT's Windows WMI wrapper and the
published MOF describe an `int`/`UINT32 Data` property, but Linux calls the
raw ACPI WMI transport. LenovoLegionLinux documents “Buffer of u8” and sends
one byte. A four-byte Linux buffer returned ACPI success on MACN38WW but left
method-41 state unchanged; the exact raw Linux contract is therefore one
byte. AML's `ToInteger(Arg2)` accepts that buffer.

### Official MACN38WW AML

The GameZone class dispatches through `WMAA`. Relevant branches are:

| Method | AML behavior | Product meaning |
|---:|---|---|
| 40 (`0x28`) | returns `0x02` | G-Sync/dynamic-display supported |
| 41 (`0x29`) | reads EC `MSMF`, returns `0/1` | current route bit |
| 42 (`0x2a`) | `ToInteger(Arg2)`; `1→SMBB=0x26`, `0→SMBB=0x25`; then `SMBA=0xca` | set route bit through firmware EC mailbox |
| 63 (`0x3f`) | returns `0x03` | iGPU policy family supports 0/1/2 |
| 64 (`0x40`) | returns `REJF(1)` | current iGPU policy |
| 65 (`0x41`) | `WEJF(1, ToInteger(Arg2))`, then `HTPL()` | set policy and apply firmware transition |
| 66 (`0x42`) | stores `DGDO`, calls `HTPL()` | separate dGPU notification |

This matches LLT commit `63c173024495bae37283e247f11953a09f79ba11`:

| Legionix mode | LLT state | GameZone pair `(GSync, IGPUMode)` |
|---:|---|---|
| `0` | Hybrid mode On | `(0,0)` |
| `1` | Hybrid mode On, iGPU only | `(0,1)` |
| `2` | Hybrid mode On, Auto | `(0,2)` |
| `3` | Hybrid mode Off / dGPU-only | `(1,0)` |

### Corrected live read-back

After installing the empty-input/u32 fix on the same Discrete boot:

```text
gpu_working_mode=3
gpu_working_modes=0 1 2 3
gpu_policy=gamezone+other
gpu_policy_conflict=0
gpu_route=gamezone
gpu_combined_rw=1
gamezone_gsync_support=0x2
gamezone_gsync_probe_readable=1
gamezone_gsync_probe_status=1
gamezone_gsync_get=1
gamezone_gsync_set=1
gamezone_igpu_support=0x3
gamezone_igpu_get=1
gamezone_igpu_set=1
```

D-Bus then reported current mode `3` and inventory `[0,1,2,3]`. The exact
BIOS Setup provider independently read Discrete, so WMI and Setup agreed.

### Over-strict current-boot read-back

The corrected route was probed with four-byte and one-byte Linux inputs and
with one- and twelve-second observation windows. Every method-42 call returned
ACPI success, while method 41 and Setup correctly retained the Discrete
current-boot state. The bridge interpreted that stable getter as `EUCLEAN` and
sent the opposite method-42 command as an “exact rollback.” Full Setup hashes
remained unchanged and lockout stayed zero, but the rollback itself cancelled
the valid next-boot request.

This exposed a lifecycle error in the validation design. AML proves method 41
and 42 do not share one state slot: 41 reads settled `MSMF`; 42 sends mailbox
selector `0x25/0x26`. LLT's `HybridModeFeature.SetStateAsync()` does only:

1. set GSync through method 42;
2. set policy through method 65 only if that component changed;
3. accept successful setter delivery without a GSync getter check;
4. ask for restart whenever entering or leaving dGPU-only.

It does not call dGPU-notify in the dGPU-only↔Hybrid branch and does not
require immediate method-41 or Setup mutation. Therefore those coherence
checks belong at module discovery/post-POST and post-reboot acceptance.
Method-64 remains valid read-back for method-65 policy changes. Mixing those
lifecycle boundaries makes a working restart-required protocol look broken
and, worse, makes rollback cancel pending intent.

### Troubleshooting rule for future false negatives

If static AML says a no-argument WMI method returns a constant/domain value
but runtime reports `EIO`, support `0`, or “unsupported,” inspect the call
shape before interpreting firmware behavior:

1. confirm one unambiguous WMI instance and exact GUID/method ID;
2. pass an explicit zero-length `acpi_buffer`, never a NULL descriptor;
3. accept only the documented output object types and value domain;
4. compare input widths against MOF, upstream clients and AML `ToInteger`;
5. prove the fix with support + getter + independent state coherence;
6. do not pivot to a lower-level EFI/EC writer merely because the broken
   wrapper produced a false negative.

Linux 7.1 and upstream `v7.2-rc4` expose GameZone platform profiles but do not
export methods 40/41/42 or 63/64/65 as a display-route UAPI. The 7.2
`lenovo-wmi-other` firmware attribute named `gpu_mode` is a GPU power-limit
mode, not Hybrid/iGPU-only/Auto/dGPU-only routing. There is no equivalent
stable 7.2 display-route UAPI for this GameZone route.

## Configured next boot versus live route

`gpu_working_mode` reports the settled current-boot GameZone pair and
`bios_graphics_mode` independently reports the settled current-boot Setup
choice:

- method-65 policy changes retain exact method-64 read-back;
- method-42 display-route requests return accepted/reboot-pending without
  pretending that method 41 already changed;
- LLT asks for restart and does not require method 41 or Setup to change before
  reboot;
- GameZone and Setup must agree at module discovery after POST and again in
  post-reboot acceptance;
- it does not mean PCI ownership, `boot_vga`, connectors, KWin or Xorg changed
  in the current session;
- UI success must therefore say that reboot is required;
- post-reboot acceptance needs fresh PCI/DRM evidence, not only the stored
  byte.

The same distinction applies in reverse. A stale live session can retain
providers or OutputClass decisions made before a configuration file was
removed.

## KDE failure: stale card-number pin

After the Discrete reboot, the user reached SDDM but KDE could not start.
The persistent Wayland pin
`~/.config/environment.d/50-legionix-igpu-primary.conf` still named
`/dev/dri/card2`, while the new boot had only AMD `card0` and NVIDIA `card1`.
The journal contained:

```text
Failed to open drm device /dev/dri/card2
No suitable DRM devices
```

`kwin_wayland` then segfaulted. The root Xorg file
`/etc/X11/xorg.conf.d/20-legionix-igpu-primary.conf` simultaneously forced AMD
and ignored NVIDIA, contradicting a boot where NVIDIA owned the internal
panel.

During the concurrent TTY/X11 attempts, the user systemd manager also carried
`DISPLAY=:0` and the correct `XAUTHORITY` but stale
`XDG_SESSION_TYPE=tty`. PowerDevil repeatedly timed out or failed to create a
`wl_display`. This is secondary evidence that session environment had drifted;
it is not the root cause of the firmware route or a reason to restart the
display manager.

Recovery was deliberately persistent and reversible:

- move the user file to
  `50-legionix-igpu-primary.conf.disabled-dgpu-only-20260726`;
- reload the user's environment generator and remove the stale variables from
  the user manager;
- call the product D-Bus `SetXorgIgpuPrimary(false)` path, which removed the
  root Xorg file through Legionix's privileged boundary.

An already running X11 attempt had loaded the now-deleted OutputClasses
`legionix-igpu-primary` for AMD `card0` and `legionix-dgpu-ignore` for NVIDIA
`card1`. It consequently had only an AMD provider and a 1024×768 screen with
no real output. Removing files could not rewrite that live X server. Session
termination/relogin was left to the user; the agent never restarted SDDM,
KWin, Xorg or the user session.

The product bug was broader than one stale path: DRM card numbers are
boot-dependent and must never be persisted as identity. The 2026-07-30 rewrite
resolved it by deleting the feature — no pin, no Xorg policy, no environment
generator, and `gpu/hygiene.rs` removes the files earlier versions installed.
The section above is kept as the reason that decision is not up for
re-litigation.

## Hybrid HDMI hotplug leaves the external display frozen

Observed 2026-07-30 22:41 on this chassis, Hybrid mode, KDE Wayland, kernel
7.1.2-3, NVIDIA open 610.43.02. The user connected a dock carrying the 1440p
HDMI monitor while NVIDIA sat in D3. The card woke and the mode was set, but
the external display held a frozen frame and the internal panel lost
everything except the Plasma panels.

Both layers below the compositor agree that this should work:

```text
card1-HDMI-A-1  status=connected  enabled=enabled  mode=2560x1440   (NVIDIA)
card2-eDP-2     status=connected  enabled=enabled  mode=2880x1800   (AMD)
kscreen-doctor: both outputs enabled, HDMI 2560x1440@143.97 at +1859+0
nvidia 0000:01:00.0: [drm] fb1: nvidia-drmdrmfb frame buffer device
0000:01:00.0  power_state=D0  runtime_status=active  driver=nvidia
```

So the kernel programmed the CRTC and KScreen holds a valid configuration. The
failure is above both, in the render path:

```text
22:41:04  amdgpu 0000:06:00.0: [drm] REG_WAIT timeout 1us * 100 tries -
          dcn31_program_compbuf_size line:141
22:41:04  plasmashell: requesting unexisting screen available rect -1
22:41:10  plasmashell: No QSGTexture provided from updateSampledImage().   (×13)
22:43:11  kwin_wayland: Could not delete render time query because no context
          is current
```

Two independent faults land in the same second. `dcn31_program_compbuf_size`
is a DCN 3.1.4 hubbub WARN — `DCHUBBUB_COMPBUF_CTRL` never reports the
compression-buffer size back, so AMD's display core finishes the commit with an
inconsistent plane configuration. It is chronic on this silicon: the same trace
appears at fbcon takeover and at framebuffer teardown in every boot, with the
call site alternating between `fbcon_register_existing_fbs`,
`drm_mode_rmfb_work_fn` and `amdgpu_dm_atomic_commit_tail`. Meanwhile
plasmashell's `No QSGTexture` burst is its scene graph failing to obtain
textures at all, which is what leaves a desktop of panels over a black
background.

Presenting on this HDMI port in Hybrid means kwin renders on AMD and hands the
result to the *proprietary* NVIDIA driver every frame. There is no shared
allocator between them, so that path is the fragile one, and a dock
re-enumeration during the transition (the same second logged a VIA Labs hub, a
USB Billboard device and a Razer keyboard appearing) is enough to leave it
half-built.

### The actual cause: KWin's session-active flag desynced from logind

The render errors above are symptoms. The cause was found by asking KWin to
apply a configuration it already had — setting `eDP-2` scale to its current
`1.55`, a pure no-op on the *internal* panel:

```text
$ kscreen-doctor output.eDP-2.scale.1.55
applying config failed! The session is not active
```

Every apply was refused, so the refusal had nothing to do with HDMI or with the
second GPU. Meanwhile logind disagreed:

```text
session 2  seat0  tty2  Type=wayland  Class=user  Active=yes  State=active
seat0: ActiveSession=2          /sys/class/tty/tty0/active = tty2
KWin 6.7.2 supportInformation: Compositing is active; OpenGL; radeonsi
  Atomic Mode Setting on GPU 0: true   on GPU 1: true
  Screen 0: eDP-2     0,0,1858x1161    scale 1.55  120001 mHz  Enabled: 1
  Screen 1: HDMI-A-1  1859,0,2560x1440 scale 1     143972 mHz  Enabled: 1
```

KWin's model of both outputs was correct and its compositor was running; only
its belief about session activity was stale. A compositor in that state keeps
presenting on outputs it already programmed but refuses every modeset, which
explains all of it at once: the external kept the last frame it was given,
`Win+P` did nothing because it routes through the same rejected apply, and
restarting `plasmashell` could not help — the shell cannot program outputs.

Recovery is a VT round-trip, which makes logind re-run the full
Activate/PauseDevice/ResumeDevice sequence so KWin recomputes the flag and does
a fresh modeset. It needs no root: `org.freedesktop.login1.chvt` is granted to
an active local session, so the seat interface can be called directly.

```sh
SEAT=/org/freedesktop/login1/seat/seat0
gdbus call --system --dest org.freedesktop.login1 --object-path $SEAT \
      --method org.freedesktop.login1.Seat.SwitchTo 3
sleep 3
gdbus call --system --dest org.freedesktop.login1 --object-path $SEAT \
      --method org.freedesktop.login1.Seat.SwitchTo 2
```

Verified 2026-07-30 23:12: both displays came back, the no-op apply then exited
`0` silently, and `No QSGTexture` stopped entirely. KWin logged
`Applying output configuration failed!` twice during the return and nothing
after — transient re-establishment, not residual damage. `Ctrl+Alt+F3` followed
by `Ctrl+Alt+F2` does the same thing from the keyboard.

### Unplugging leaves the output programmed, and only a new compositor clears it

A second, unrelated defect, reproduced deterministically on 2026-07-31: unplug
the HDMI display and the connector reports `status=disconnected` while
`enabled=enabled` stays. The discrete GPU then never reaches runtime D3 —
`runtime_suspended_time` freezes to the millisecond — until the compositor
process is replaced. KWin has already forgotten the output by then
(`kscreen-doctor`: `Output with name or uuid HDMI-A-1 not found`), so nothing can
ask it to disable what it no longer knows about.

Everything below was measured here, in this state, with the cable out:

| Attempt | Result |
|---|---|
| logind `Seat.SwitchTo` round-trip | connector unchanged, no suspend |
| detach `fbcon` via `/sys/class/vtconsole/vtcon1/bind` | unchanged after 40s |
| `org.kde.KWin.reconfigure` | unchanged |
| `kscreen-doctor --dpms off` then `on` | unchanged |
| `kscreen-doctor output.HDMI-A-1.disable` | impossible — output unknown to KWin |
| `udevadm trigger --action=remove` on render node `renderD128` | unchanged |
| ... and on the KMS node `card1` | unchanged |
| `org.kde.KWin.replace()` (undocumented D-Bus method) | cleared in 5s — but it swaps the process, so it is a restart, not a refresh |
| `kscreen-doctor output.HDMI-A-1.disable` *after* the unplug | impossible: `Output with name or uuid HDMI-A-1 not found` within 2s of pulling the cable |
| **`SIGTERM` to the `kwin_wayland` child** | **cleared in 5s; `D3cold` 16s later** |
| **the same output disabled *before* the unplug** | **cleared, `D3cold` in 4s, and zero processes restarted** |

The last row is the only free remedy and the only one that is prevention rather
than repair. Measured 2026-07-31 02:5x, with the cable still in:

```text
kscreen-doctor output.HDMI-A-1.disable   →  "Disabling output 1"
kernel:      HDMI=connected/DISABLED     compositor: enabled=False
… then the cable comes out …
+4s   HDMI=disconnected/disabled  rt=suspended  D3cold  susp=293786
+40s  susp=317806   (growing 1:1 with wall clock)
survivors: plasmashell 26:57  Xwayland 26:57  konsole 26:52  legionix-gui 07:59
```

It works because KWin tears an output down correctly while it still knows about
it, and forgets it *before* tearing down the modeset. Nothing the product may do
on the user's behalf — disabling outputs is display routing, which the root
contract forbids, and it has to happen before a physical event.

Other holders ruled out along the way, each by direct measurement:

- **the framebuffer console** — `fb1` (`nvidia-drmdrmfb`) can exist while the
  card later reaches `D3cold`, so its existence alone is not proof that it is
  holding the card. The decisive A/B test came later: with
  `options nvidia_drm fbdev=0`, no `fb1` was registered and the card returned to
  runtime suspend after HDMI unplug. `fbcon` is a separate surface.
- **the framebuffer console** — 40s with `vtcon1/bind` at `0` changed neither the
  connector nor the power state. `fbcon` is not `fbdev`.
- **`nvidia-powerd`** — holds `/dev/nvidia0` and `/dev/nvidiactl` for the whole
  boot, and the card still accumulated 4m28s of suspend in that same boot.
- **the compositor's own VRAM / EGL / Vulkan context** — the card reaches
  `D3cold` while `nvidia-smi` attributes 7 MiB to a live `kwin_wayland`, and
  before the first HDMI plug of a boot it slept 5m05s out of 5m36s with the
  compositor running. Presence on the card is not a power verdict.

What is left, and what every successful remedy has in common, is the modeset the
compositor leaves behind.

Two notes on the negative results. `fbcon` is not `fbdev`: unbinding the console
leaves the framebuffer *device* registered, so that test rules out the console
and not the framebuffer.

The udev route deserves more than "it did not work", because it is the one the
KWin maintainer recommends in
[bug 521814](https://bugs.kde.org/show_bug.cgi?id=521814) — "send a `remove` udev
event for the GPU, then KWin will release all resources related to it". It was
verified to have been *delivered*, not merely attempted:

```text
$ udevadm trigger --dry-run --verbose --action=remove --subsystem-match=drm \
      --sysname-match=renderD128 --sysname-match=card1
/sys/devices/pci0000:00/0000:00:01.1/0000:01:00.0/drm/card1
/sys/devices/pci0000:00/0000:00:01.1/0000:01:00.0/drm/renderD128

# udevadm monitor --udev --subsystem-match=drm, during the real trigger:
UDEV [11269.235433] remove /…/0000:01:00.0/drm/renderD128 (drm)
  ACTION=remove  SUBSYSTEM=drm  DEVNAME=/dev/dri/renderD128
UDEV [11269.235630] remove /…/0000:01:00.0/drm/card1 (drm)
  ACTION=remove  SUBSYSTEM=drm  DEVNAME=/dev/dri/card1
```

The events landed on the same netlink socket the compositor reads, with the
right action and device name, and KWin logged nothing and changed nothing. So
this is "arrived and had no effect", not "was never sent" — which is worth
recording, because the reporter in that bug could not reproduce the maintainer's
result either. Note also that `udevadm trigger` synthesises an event without
removing the device: `/dev/dri/card1` and `/dev/dri/renderD128` stayed present
the whole time, so nothing here tests what a genuine device removal would do.

The earlier conclusion that the framebuffer was irrelevant was incomplete. A
fresh reboot A/B test on the same machine installed
`options nvidia_drm fbdev=0`: post-boot only `fb0=amdgpudrmfb` existed, the
NVIDIA framebuffer log line was absent, and after the HDMI connect/disconnect
cycle the dGPU reached `runtime_status=suspended` with HDMI disconnected. The
setting removes the stale NVIDIA fbdev client before KWin can leave it behind.
The standalone `fbcon` unbind test remains negative; `fbcon` is not `fbdev`.

### `KWIN_DISABLE_VULKAN=1` works here; the EGL variant destroys the session

Two workarounds circulate for the compositor's presence on the discrete GPU.
Only one of them is usable on this chassis, and the measurements are worth
keeping because both the bug thread and plain reasoning point the wrong way.

Both must go in a **unit** drop-in, and only a fresh session picks them up:

```ini
# ~/.config/systemd/user/plasma-kwin_wayland.service.d/override.conf
[Service]
Environment=KWIN_DISABLE_VULKAN=1
```

`Environment=` reaches the process systemd starts — the *wrapper*. The wrapper
survives replacing its compositor child, so the cheap in-place restart cannot
pick up a new variable; it takes a session start. And check the binary first:
`strings /usr/lib/libkwin.so.6.7.2 | grep -x KWIN_DISABLE_VULKAN` confirms this
build honours it, while `KWIN_RENDER_NODES` is absent because it lands in 6.7.4.

Measured with it set, on 2026-07-31:

- `nvidia-smi --query-compute-apps` returns a header and no rows. The
  `kwin_wayland  7 MiB` entry is gone.
- The discrete GPU suspends: `D3cold` within seconds of an idle session.
- **The HDMI output wired to the discrete GPU still shows a live picture.** This
  is the case nobody in bug 521814 could test, and the caution that disabling
  Vulkan would break it — Vulkan carries the multi-GPU copies in 6.7 — did not
  hold here.
- The cost is cosmetic but real: 81 `plasmashell: No QSGTexture provided from
  updateSampledImage()` warnings in the two minutes after a plug, against **zero**
  in each of the five plug/fix events logged before the flag was set. The copy
  path is degraded, not broken.

The other variant, from bug 521914 comment 8, is unusable here:

```ini
Environment=__EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json
```

It restricts GLVND to `50_mesa.json` so the NVIDIA EGL library never loads. On
this machine that kills the compositor outright:

```text
kwin_wayland[202858]: eglInitialize failed
kwin_wayland[202858]: Error during eglInitialize  "EGL_NOT_INITIALIZED"
```

The Wayland session cannot log in at all; recovery is an X11 session, and the
logind session list fills with `closing` Wayland attempts. Do not use it, and do
not substitute it for the Vulkan flag — they are not interchangeable, which the
same bug already reported for a different user in the opposite direction.

Finally, the distribution's own attempt at this is dead twice over.
`/etc/profile.d/nvidia-rtd3-workaround.sh`, generated by `chwd` and owned by no
package, exports the same EGL variable — but `profile.d` is read only by login
shells, never by a `systemd --user` unit, and its `lspci -d '10de:*:0302'` guard
matches nothing here because this NVIDIA function is a VGA controller. Verified
absent from both `kwin_wayland` and `plasmashell` environments.

### The compositor's VRAM is not evidence, and asking for it changes the answer

`nvidia-smi` attributes ~7 MiB to `kwin_wayland` as a `C+G` client. That is
[bug 521814](https://bugs.kde.org/show_bug.cgi?id=521814) (dupes 521914, 522032),
a Plasma 6.7 regression where `GpuManager::scanForRenderDevices()` opens every
render node and enumerates Vulkan devices; KDE resolved it UPSTREAM against the
vendor driver. The KWin maintainer states that the descriptors, `EGLDisplay` and
`VkDevice` do **not** hold the GPU awake — and that `nvidia-smi` itself wakes it,
so the tool falsifies the measurement it is used for.

Confirmed here from both directions: the card reaches `D3cold` and accumulates
suspend time *while* that 7 MiB is attributed to a live compositor. So the
holder list is not a power verdict. Read `power/runtime_status`,
`power_state` and `power/runtime_suspended_time`; they cost nothing and cannot
wake the device.

`KWIN_RENDER_NODES` lands upstream in Plasma 6.7.4 to bound which render nodes
KWin opens, and its own commit message says Vulkan may still open others
internally. Neither that nor anything else in that bug chain mentions the stale
connector above.

Rules this establishes:

- Do not read a lit CRTC as a working display. `enabled`, a mode and a
  registered `fb1` prove that the kernel accepted the commit, nothing more —
  the same distinction the product already makes between a successful write and
  a verified state.
- Never let a vendor query be the instrument for a power question. `nvidia-smi`
  wakes the device, so a reading taken through it can only ever say "awake".
- Before blaming the multi-GPU present path, ask the compositor to apply a
  no-op on the *integrated* output. A refusal there proves the fault is a
  session/seat state problem, not cross-GPU buffer sharing. Diagnosing from the
  render errors alone pointed at the wrong layer.

- **That no-op apply is the only detector, and it is safe to use as one.**
  Nothing else in the system reports the state. KWin's entire D-Bus surface was
  enumerated while wedged: `/KWin` exposes only window and desktop methods,
  `/Session` is session save/restore, and `/Compositor` reported
  `active=true  compositingPossible=true  openGLIsBroken=false
  compositingNotPossibleReason=""`. `kscreen-doctor` has no read-only
  diagnostic mode and its `-o` printed a perfectly healthy configuration.
  logind reported `Active=yes`. The flag lives in the compositor's memory only.

  Measured on a *healthy* KWin 6.7.2: three consecutive
  `kscreen-doctor output.eDP-2.scale.1.55` probes (the value it already had)
  each exited `0`, left the reported configuration byte-identical, and produced
  no kernel, DRM or compositor log activity — no modeset, no flicker. So the
  probe costs nothing when things work and is decisive when they do not:

  ```text
  probe accepted → compositor healthy, do nothing
  probe refused  → session state wedged, a VT round-trip clears it
  ```

  Keep it protocol-capability-shaped rather than desktop-named: KWin answers
  through `kde-output-management-v2`, wlroots through
  `zwlr_output_management_v1`, and Mutter has a genuinely read-only equivalent
  in `ApplyMonitorsConfig` with the VERIFY method. Detecting which protocol a
  compositor advertises is capability detection, which the cross-DE rule
  permits; branching on `XDG_CURRENT_DESKTOP` is not.
- The product observes this and must not act on it. There is no display-routing
  repair to offer and no compositor to restart. `HdmiOnDiscrete` already says
  the port belongs to the discrete GPU, which is the fact the user needs.
- A VT round-trip is not a restart of the compositor, display manager or
  session, so it does not fall under the root prohibition. It does make the
  vendor driver drop and re-acquire DRM master, which on a driver with the
  `nvidia_modeset` fault above is not risk-free — say so before running it.

## Kernel endpoint design and route ownership

The preferred product route is `gpu_working_mode`, backed by the complete
GameZone 40–42 + 63–65 families. `bios_graphics_mode` is an independent
read-only coherence signal on this exact platform:

| Endpoint | Contract |
|---|---|
| `gpu_working_modes` | `0 1 2 3` only after support/get/domain and cross-provider coherence gates |
| `gpu_working_mode` | canonical GameZone model: verified method-65 policy steps plus queued/reboot-pending method-42 boundary |
| `bios_graphics_mode` | read-only `0=Switchable`, `1=Discrete`; exact DMI/BIOS/EFI gated |
| `bios_graphics_modes` | hidden while the coherent GameZone route owns writes |

Exact discovery gates are:

1. system vendor exactly `LENOVO`;
2. product name exactly `82Y5`;
3. product version exactly `Legion Slim 5 14APH8`;
4. BIOS version exactly `MACN38WW`;
5. EFI variable services available;
6. exact `Setup` GUID;
7. payload size exactly `0x2bc`;
8. attributes exactly `0x7`;
9. current raw byte exactly `4` or `1`.

The experimental full-image EFI transaction remains implemented for bounded
diagnosis/fallback research, but the live Runtime Services call returned
`-EACCES` and the firmware restored the prior image. More importantly, a
direct Setup byte write does not reproduce method 42's firmware EC-mailbox
side effects. Therefore, whenever GameZone is complete and coherent, module
initialization forcibly keeps the EFI provider read-only even if the
experimental parameter was requested.

Boot-time GameZone/Setup coherence is:

- pair `(GSync=1, IGPUMode=0)` must match BIOS Discrete;
- pairs `(GSync=0, IGPUMode=0/1/2)` must match BIOS Switchable;
- mismatch or Setup read error at module discovery suppresses both
  display-route writers and
  retains only the policy modes `0 1 2`;
- EFI is never an automatic fallback after a failed GameZone transaction.

Do not enforce that coherence immediately after method 42. LLT treats
GSync-route changes as restart-required and does not read method 41 after the
setter. On MACN38WW, method 41 and Setup stayed at the current-boot Discrete
values in every controlled probe. Requiring either to change immediately
rejects the official protocol at the wrong lifecycle boundary.

After moving Setup coherence to module discovery, a second bounded probe still
returned `EUCLEAN`: the four-byte Linux input call reported ACPI success, but
method 41 never reached the requested value. Rollback again restored mode 3.
Comparing the raw Linux call with LenovoLegionLinux then exposed the
Windows-MOF-versus-Linux-transport width distinction described above.

The first one-byte Linux probe reached the old value at one second; the
twelve-second probe did too. LLT's note about up to ten seconds concerns dGPU
reconnection, not method-41 acknowledgement. Waiting longer does not turn a
current-boot getter into a pending-command getter.

A GameZone transaction now:

1. snapshots the initial canonical pair;
2. for a non-dGPU target, queues method-42 GSync-off before changing policy;
3. for dGPU-only, verifies policy Default before queueing method-42 GSync-on;
4. read-backs method-65 policy steps through method 64;
5. reports accepted method-42 delivery as reboot-pending and never cancels it
   because method 41/Setup remain current-boot values;
6. retains exact rollback for lifecycle-compatible setter/read-back failures;
7. on unverified strict rollback, returns `EREMOTEIO`, hides writable
   inventory and locks GPU writes for the module lifetime.

The first live probe with these semantics succeeded on 2026-07-26 at
22:13:31 CEST. Product D-Bus `SetGpuMode(0)` returned in about 20 ms; daemon
logged `applied=true`; the kernel logged
`accepted as next-boot request; requested=0 current_boot=(0,1)`. As expected,
current-boot `gpu_working_mode` remained `3`, `bios_graphics_mode` remained
Discrete and the full Setup efivar hash remained
`e8bb8406c510f5478ad3f2406b8f314f99f4db653664db70905e293be8bc7102`.
There was no rollback and no write lockout. This proves correct request
delivery/lifecycle handling; only the following manual reboot can prove
firmware persistence and the physical Switchable route.

Reloading the module to evade a rollback lockout is forbidden. Neither route
ever writes the unresolved `AMD_PBS_SETUP` byte.

HAL route selection follows kernel capability ownership:

- Discrete mode requires a bound NVIDIA VGA/3D function, the NVIDIA base,
  modeset and DRM modules, and no boot blacklist;
- returning to Switchable requires a bound normal AMD/Intel display driver;
- a WMI inventory containing mode 3 is authoritative even when the read-only
  BIOS diagnostic node exists;
- the BIOS writer can supplement a policy-only WMI inventory only when the
  kernel explicitly advertises `bios_graphics_modes`;
- there is no cross-provider fallback after a failed write.

One transition is intentionally not safe as a single live action:
Discrete→iGPU-only cannot first deactivate the NVIDIA path while the internal
panel is physically owned by NVIDIA. Product UX must stage it as
Discrete→Switchable/Hybrid, reboot and verify AMD panel ownership, then
request iGPU-only and reboot again. The selector must show configured EFI
next-boot state separately from current live DRM state throughout that flow.

## Kernel 7.2 evidence

The new bridge source compiled successfully against:

- Linux `7.0.14`;
- installed `7.1.2-3-cachyos`;
- upstream `v7.2-rc4`, commit
  `1590cf0329716306e948a8fc29f1d3ee87d3989f`.

This is source/API compatibility evidence only. It does not prove firmware
behavior on a machine booted into 7.2, and 7.2 does not replace this
display-route endpoint. Runtime capability discovery remains authoritative.

The final source also passed:

- both host transaction suites, including setter-error, full-image mismatch,
  rollback-success, rollback-failure/lockout and no-op cases;
- the bridge installer-lifecycle suite;
- HAL 21 tests, core 35 tests, daemon 4 tests, GUI 33 tests, CLI 1 test and
  tray 45 tests with one developer-only render test intentionally ignored;
- `cargo fmt`, `sh -n dist/install.sh` and `git diff --check`.

The GUI suite needed the existing X socket exported explicitly because the
controlling shell was a TTY without `DISPLAY`; it then passed. These results
validate code and transaction mechanics, not the pending firmware reboot
roundtrip.

## Updater and loaded-module provenance finding

After the GUI updater had been used, all three observable identities still
resolved to the old bridge:

```text
0.3.65-local.gamezone-igpu.g094d24aa.dirty+61b5457dcdfa
```

This covered the installed/resolved module, the loaded module and its
reported version, while the repository was at HEAD `cbb6ba6`, version
`0.3.67`. Therefore the update did not activate a bridge containing the new
route; the old `0 1 2` inventory was expected from the binary actually
running. This observation alone does not distinguish a stale published
artifact from updater selection/install failure, so both provenance layers
must be checked before assigning the cause.

The audit also found a stale repository rule. Commit `5e570b0`
(`fix(installer): stage safe local updates`) introduced a reboot-only policy
and the sentence “never hot-unload an already resident bridge” in
`CLAUDE.md`. Later commit `094d24a`
(`fix(installer): reload stale DKMS bridge`) deliberately replaced that
policy with the current tested lifecycle but did not update the sentence.
The contract was corrected after `git blame`/history confirmed the
supersession.

The current lifecycle permits only a normal, never-forced
`modprobe -r`/`modprobe` when the resident identity is stale. Kernel reference
tracking can refuse removal; a busy or failed reload falls back to the
`kernel_bridge` reboot marker. Successful update activation still requires
positive loaded-versus-disk version or source-version equality.

The new transaction helper is a DKMS build input. `dist/install.sh` now
includes `bios-graphics-transaction.h` in local-package validation, the
composite payload hash, staged source copying and registered-source
byte-for-byte comparison. Without all four integrations, an updater could
mistake a changed bridge transaction for an already installed payload or
stage a source tree that cannot compile.

### Installer bootstrap pitfall

A local package can contain a newer installer contract than the currently
installed `/usr/local/bin/legionix-installer`. The first bridge update failed
because the old installed installer did not know that the new transaction
header was a required DKMS source input. Running the prepared package's own
`dist/install.sh` succeeded and loaded the expected source hash.

Treat this symptom as installer provenance drift, not a DKMS or kernel
capability failure:

1. compare source, prepared-package, installed-binary and live-module
   identities separately;
2. validate the package with the package's manifest/installer contract;
3. never let an older installed bootstrap silently omit newly required source
   files;
4. after installation, verify loaded-versus-disk module version and
   `srcversion` before interpreting firmware results.

Conceptual provenance probes:

```sh
modinfo -n legionix_wmi_bridge
modinfo -F version legionix_wmi_bridge
cat /sys/module/legionix_wmi_bridge/version
dkms status
readlink -f /lib/modules/"$(uname -r)"/updates/dkms/legionix-wmi-bridge.ko*
```

### Concurrent local-build pitfall

A second partial-update mechanism was reproduced while several development
sessions shared the worktree. `target/release/legionixd` was timestamped
21:55:11, while the source branch that makes `--gpu-reconcile-boot` exit after the
one-shot guard was written at 21:55:42. The local packager subsequently copied
the older executable together with the newer systemd unit. At boot-guard
pre-start the old executable ignored the argument, logged the complete hardware
inventory, acquired `dev.legionix`, and entered the normal daemon loop until
systemd's 15-second start timeout killed it. The installer stopped before DKMS,
leaving newer userspace files and the previous loaded/on-disk bridge.

This is not evidence that GameZone, DKMS, or module unload is broken. It is a
mixed-build provenance failure. `scripts/install-local-build.sh` now hashes all
workspace build/package inputs before and after Cargo and refuses to package if
they changed. A legitimate boot guard must complete as a bounded one-shot; a
guard process serving D-Bus is an immediately actionable invariant violation.
The service additionally bounds the complete guard process tree to 12 seconds,
then continues daemon/display-manager startup even if recovery failed. The
15-second service timeout must not turn optional recovery into a login loop.

LenovoLegionLinux is useful here as a lifecycle cross-check, not as authority
for our exact ABI. Its development `Makefile` performs ordinary
`rmmod`/`insmod`, and its module supplies a full remove/exit path. Legionix's
bridge likewise removes its sysfs group and unregisters its platform device.
The supported updater operation is therefore a normal, never-forced
`modprobe -r` followed by `modprobe` and positive identity verification. A busy
unload falls back to reboot; “resident” means loaded in the current kernel, not
intrinsically unload-prohibited.

## Acceptance and recovery plan

Static AML, live support/get capability discovery and current Discrete
coherence authorize the bounded GameZone recovery leg. Reboot validation is
still required before calling the full roundtrip complete.

### Preconditions

- record exact DMI, BIOS, Setup payload/attributes and current DRM topology;
- verify BIOS Setup visibly offers **Graphics Device → Switchable Graphics**;
- keep AC power connected and avoid firmware/kernel/package updates between
  legs;
- ensure the corrected bridge loaded from the expected on-disk artifact;
- verify GameZone mode and `bios_graphics_mode` agree with the physical boot;
- do not persist `/dev/dri/cardN` session pins;
- do not touch `AMD_PBS_SETUP`.

### Both-way reboot roundtrip

The current measured state was established by Windows/Vantage and is already
Discrete. The first experimental product write must therefore exercise the
recovery direction, not skip directly to a convenient baseline:

1. Begin from the verified Discrete boot with `Setup[0x258]=1`, NVIDIA
   `boot_vga=1`, NVIDIA owning eDP, and the stale session pins removed.
2. Request Hybrid/Switchable through the product D-Bus path.
3. Require an accepted/reboot-pending method-42 result and no rollback or
   lockout. Record the current-boot pair and Setup without requiring either
   to change before POST.
4. Reboot manually.
5. Verify GameZone pair `(0,0)`, `gpu_working_mode=0`,
   `Setup[0x258]=4`, AMD owning the internal panel, coherent expected GPUs and
   drivers, and a working desktop login.
6. Request dGPU-only through the product path.
7. Require accepted/reboot-pending delivery and no rollback/lockout. Method 41
   and Setup are still current-boot evidence.
8. Reboot manually.
9. Verify GameZone pair `(1,0)`, `gpu_working_mode=3`,
   `Setup[0x258]=1`, NVIDIA again owning eDP, and a desktop login without stale
   pins.
10. Request Hybrid/Switchable once more through the same path, require the
    accepted pending result, reboot, then require exact GameZone/Setup
    read-back and the AMD-owned panel.
11. Recompare `HybridGraphicsVariable` and `AMD_PBS_SETUP` after every leg;
    record firmware-managed changes but never mirror or write them.
12. Leave the machine in the known-good Switchable state.

No agent or automated test restarts the display manager, compositor or user
session. Reboots and session termination are user-owned actions.

### Recovery

If the requested route does not produce a usable graphical boot:

1. enter BIOS Setup;
2. select **Graphics Device → Switchable Graphics**;
3. save and reboot;
4. from a console, disable stale Legionix iGPU-primary environment/Xorg pins;
5. verify current DRM nodes and connector ownership before logging in again.

If a kernel transaction reports rollback failure, do not reload the module to
reenable writes. Treat firmware state as unverified, use BIOS Setup recovery,
and capture the full read-only variable and kernel log evidence.

## Non-negotiable safety conclusions

- Never interpret a WMI “unsupported” result until the empty-input descriptor,
  instance, method ID and output domain have been verified.
- Never enable setters unless support is non-zero and the paired getter is
  domain-valid on the current boot.
- Never interpret GameZone iGPU policy value `3`; its validated domain ends
  at `2`.
- Never write efivarfs directly from userspace.
- Never write the unresolved `AMD_PBS_SETUP` byte.
- Never report a stored next-boot value as live DRM state.
- Never persist `/dev/dri/cardN` as a stable GPU identity.
- Never claim an updater activated new kernel behavior without
  loaded-versus-disk provenance.
