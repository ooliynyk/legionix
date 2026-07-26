# 02 — `legionix-wmi-bridge` kernel module

## Why this exists

Mainline `lenovo-wmi-other` increasingly covers these interfaces, but support
must be checked per endpoint and per boot. The bridge supplies only firmware
capabilities that are actually declared or validated on the current machine:

1. Fan RPM and capability-gated V3 controller temperatures through `hwmon`.
2. GPU policy read/write (Hybrid / iGPU-only / Auto), plus dGPU-only only
   when dynamic display routing is independently advertised.
3. Fan curve read/write (Fan_Get_Table / Fan_Set_Table).
4. Read-only `LENOVO_FAN_TABLE_DATA` inventory and RPM ceiling.
5. Deactivate-dGPU trigger (a specific WMI method).

Everything else in legionix reads pure sysfs (thermal_zone, hwmon,
platform_profile) — the bridge is only the WMI-touching subset.

## Packaging: DKMS

- Source lives at `dist/legionix-wmi-bridge/` in the repo.
- `install.sh` hashes the bridge C source, shared GPU transaction header,
  installer lifecycle helper, Makefile, and normalized DKMS configuration,
  then copies a changed payload to
  `/usr/src/legionix-wmi-bridge-${VERSION}+${PAYLOAD_HASH}/`.
- An already-installed payload is reused only when those five build inputs,
  exact DKMS status, active-version link, built artifact, and kernel resolver
  all agree. A release-only version change does not rewrite an identical
  module.
- A changed payload is completely built before `dkms install --force`
  replaces the on-disk module for the next boot. The prior registration stays
  available and is explicitly restored if install or read-back fails.
- Every build exports its source-hashed DKMS identity through
  `MODULE_VERSION`; legacy builds fall back to kernel `srcversion`.
  Reusing an on-disk payload also requires positive loaded-vs-disk provenance.
- When the resident bridge is stale, the updater performs a normal, never
  forced `modprobe -r`/`modprobe` transaction. Synchronous sysfs removal drains
  in-flight callbacks, platform unregister removes the devm hwmon child, and
  the bridge has no worker/timer/notifier lifetime to outlive module exit.
  The loaded identity is read back afterward. A busy or failed reload leaves
  reboot as the explicit fallback instead of silently claiming the disk
  module is live.

Machines without `dkms` or without kernel headers get a graceful skip
with a message pointing at the two packages to install. Everything else
in legionix keeps working — no fan RPM, but all attributes/dGPU/etc.

## sysfs endpoints

All under `/sys/devices/platform/legionix-wmi-bridge/`:

| Endpoint | Mode | Meaning |
|----------|------|---------|
| `gpu_mode` | RO | Raw iGPU policy value for diagnostics. Writes use the capability-shaped `gpu_working_mode` transaction. |
| `gpu_mode_status` | RO | Legacy diagnostic bit only. It can remain false after a confirmed mode read-back, so it is never the apply verdict. |
| `gpu_working_modes` | RO | `0 1 2` when either complete CapData proves OtherMethod GPU policy writable or GameZone 63/64/65 proves its exact policy family, but no coherent writable display route exists. `0 1 2 3` requires that policy plus a coherent OtherMethod dynamic-display or GameZone 40/41/42 route. Partial discovery, ambiguous instances, zero/error support, invalid status, or cross-provider disagreement fail closed. |
| `gpu_working_mode` | RW | Raw-policy-only machines transact on the selected policy provider; GameZone 63/64/65 is preferred and continuously cross-checked against a complete OtherMethod provider. Full combined machines transact on the canonical `(IGPUMode,GSync)` pair. Every non-no-op step gets exact bounded read-back. Explicit setter errors trigger exact snapshot restoration; a successful setter with delayed mismatch returns `EUCLEAN` without blind rollback. |
| `deactivate_dgpu` | WO | Write exactly `1` to send the known dGPU notification feature. It remains unavailable without an authoritative readable dynamic route and dGPU-notify capability; HAL additionally requires a positively identified iGPU. |
| `fan_curve` | RW | 10-byte u8 vector, validated as non-decreasing levels 1..10 for ten firmware stages. The stages are not labelled as CPU-package temperatures. Read: method 5. Write: method 6 with byte-offset packing, read-back, and rollback to the verified prior curve on failure. |
| `fan_max_rpm` | RO | One global ceiling: maximum validated speed across every `LENOVO_FAN_TABLE_DATA` WMI instance. It is not duplicated into fictional per-channel maxima. |
| `fan_table` | RO | Exact `(mode, fan_id, sensor_id, speeds, temps)` records from every instance. The 72-byte decoder uses `Mode=u16@0`, `Fan_Id=u16@2`, and `Sensor_ID=u32@28`; raw IDs are not assumed to match hwmon channels. |
| `capdata00` / `capdata01` | RO | Exact firmware capability records used for endpoint gating and immutable base-profile evidence. |
| `profile_tunables` | RW | Compact inventory/write endpoint for known standard-profile CapData01 records only. It is exposed only after a complete table scan and requires an exact allowlisted ID, standard mode, coherent range/step, and VALID+GET+SET. Each write snapshots method-17, uses method-18, requires bounded exact read-back, and restores the prior value after every unverified result. |
| `capabilities` | RO | One-line discovery verdict including `gamezone_instance`, `gamezone_igpu_support/get/set`, `gamezone_gsync_support/get/set`, selected `gpu_policy`, conflict bit, selected `gpu_route`, and every other bridge endpoint. |

The module discovers up to four protocol fan channels and registers only
channels that are GET-capable and successfully readable. It does not assign
CPU/GPU meaning from the channel number. It additionally exposes labelled
hwmon temperature inputs `CPU` and `GPU` for the V3 attributes `0x05040000`
and `0x05050000`, respectively. Those channels require one unambiguous Other
WMI instance, complete CapData00, VALID+GET for the exact attribute, and a
successful `1..125°C` discovery read. There is no guessed method-8 fallback.

The V3 temperature IDs intentionally match the V3 fan-table sensor IDs 4/5,
but the additional observed sensor ID 1 has no validated live-read endpoint.
Never synthesize one by changing the method-8 selector or the method-17
attribute ID.

On the reference 14APH8, fan-control timing is slow enough to affect test
design: an upward threshold response took about 14 seconds and downward
deceleration retained high RPM for about two minutes. Treat the response as
asynchronous. A successful method-17 read or curve write does not imply that
the fans have already settled; sample controller temperatures and RPM until
the target or the bounded timeout is reached, then require full RPM recovery
before another causal scenario.

All bridge WMI evaluations are serialized by one kernel mutex. A raw-policy
transition snapshots one value; a full working-mode transition snapshots the
canonical pair. Non-dGPU targets disable GSync before changing iGPU policy;
dGPU-only selects iGPU default before enabling GSync. No-op setters are
skipped. Explicit setter errors are reread and restored in the corresponding
dependency-safe order. A delayed read-back mismatch after setter success is
reported without rollback because firmware may have queued a valid transition.

Fan writes have the stricter opposite rule: the prior curve is read before
mutation, the requested curve is accepted only if it is non-decreasing, and
every method-6 attempt is followed by read-back — including ACPI/WMI calls
that returned an error, because firmware may already have consumed the
buffer. Any observed mutation or mismatched read-back triggers a restore plus
a second verification.
The same invariant is repeated in HAL, daemon and saved-GUI-config validation
so direct sysfs/D-Bus users cannot bypass the editor.

Standard-profile tuning follows the same fail-closed shape. User space never
uses the page-sized diagnostic `capdata01` text as write authority: the bridge
scans every WMI instance internally and suppresses `profile_tunables` if that
inventory is incomplete. The daemon validates a whole requested batch before
the first write, requires the `lenovo-wmi-gamezone` provider plus an advertised
matching profile choice, serializes it with other hardware mutations, and
restores earlier records if a later record fails. The bridge also refuses a
write when the snapshot value itself is outside the declared range/step grid.
Applying these values does not switch the active platform profile.

## `union acpi_object` handling — the type-coercion issue

Every `wmi_evaluate_method()` output is a heap-allocated
`union acpi_object *` that the module MUST `kfree()`. Two shapes appear
in the wild:

```c
if (obj->type == ACPI_TYPE_INTEGER)
    val = (u32)obj->integer.value;
else if (obj->type == ACPI_TYPE_BUFFER && obj->buffer.length >= 4)
    val = get_unaligned_le32(obj->buffer.pointer);
else
    ret = -EPROTO;
kfree(obj);
```

Some Legion firmwares return an INTEGER for the same method that returns
a BUFFER on other firmwares. Always handle both — the module logs
`-EPROTO` to dmesg for anything unexpected, which is a great debug
breadcrumb when a new firmware is introduced.

`ACPI_BUFFER` output buffers use `ACPI_ALLOCATE_BUFFER` — the ACPI
subsystem allocates for us; we free.

## Fan_Set_Table byte-offset packing

The method-6 input is a 32-byte packed buffer, not the 44-byte method-5
response and not a plain `struct { u32 levels[10]; }`.
Each level goes at a specific byte offset:

```c
static const int legionix_curve_offsets[LEGIONIX_FAN_CURVE_POINTS] = {
    // Extracted from LLL reverse engineering — DO NOT reorder.
    // ...
};
```

Verify against `legionix-wmi-bridge.c` — the array is the source of
truth. Writing to the wrong offsets silently succeeds and gives you a
fan curve where "level for 80°C" is actually applied to "level for
50°C". Don't guess.

## Deactivate-dGPU method

There is a dedicated firmware method (LLL calls it "DGPUD" or similar —
check the C source for the exact ID). Writing anything to the
`deactivate_dgpu` sysfs endpoint triggers it. Firmware refuses when:

- Any process holds `/dev/nvidia*` open (see `03-dgpu-lifecycle.md`).
- GPU mode is already iGPU-only.
- Nvidia driver has an active pending GPU workload (rare).

The method exposes no authoritative synchronous completion result. A
successful sysfs write means only that the notification request was
delivered; Legionix must not claim firmware refusal became `-EBUSY`.

## Loading the module

- Auto-load: the installer creates
  `/etc/modules-load.d/legionix-wmi-bridge.conf`
  with a single line `legionix-wmi-bridge`.
- On update: DKMS registers and verifies the changed version, and its implicit
  `depmod -a` makes the new module authoritative. The installer compares
  `MODULE_VERSION`/`srcversion`, normally reloads a stale resident module, and
  confirms the loaded identity. It emits `kernel_bridge` reboot-required only
  when a non-forced unload, load, or provenance read-back fails.

For firmware-response experiments, do not hot-reload the bridge merely to
start a test. Install the DKMS build and use a planned reboot so daemon,
hwmon, and sysfs consumers start against one coherent module instance. Record
the pre-reboot curve/profile first; a module reload is not a rollback
mechanism for persistent firmware state. This experimental rule does not ban
the installer's bounded provenance reload: module discovery is read-only and
the lifecycle helper neither invokes a firmware mutation nor forces removal.

## Why NOT extend upstream `lenovo-legion-hwmon` or `lenovo-wmi-other`?

- Turnaround time: mainline kernel patches take months. This is a rolling
  personal tool, we need same-day iteration.
- We touch write paths the mainline maintainers are conservative about
  (setting fan curves, triggering deactivate).
- We ARE upstreaming ideas as they solidify — the kernel 7.2 fan hwmon
  patch was inspired by this kind of work.

Delete an endpoint only after the in-tree driver exposes the same capability
and semantics. A minimum kernel version cannot replace runtime capability
discovery.

## Debugging tips

- `dmesg | grep legionix` — module emits `pr_info()` on load with GUIDs
  it registered and any `-EPROTO` failures during operation.
- `cat /sys/devices/platform/legionix-wmi-bridge/*` — one-shot dump of
  every endpoint. Keep raw fan tuple IDs as reported; do not infer a hwmon
  channel from their numeric shape.
- `strace -f -e ioctl /usr/local/bin/legionix-gui` when GPU-mode writes
  seem to no-op — helps distinguish "polkit denied" from "firmware
  refused".
- If DKMS build or install fails, inspect `dkms status` plus the newest
  `/var/lib/dkms/legionix-wmi-bridge/*/*/*/log/make.log`. Missing headers are
  detected before build; an `Installation aborted` message with a prior
  version installed indicates an unsafe replacement path that must use the
  installer's verified force-and-rollback transaction.

## Kernel API compatibility

Written against kernel 6.1+. Uses:

- `wmi_evaluate_method` — stable since forever.
- `hwmon_device_register_with_info` — stable since 4.x.
- `sysfs_emit` — new in 5.10, we depend on it. Do not backport below 5.10
  without swapping to `snprintf(buf, PAGE_SIZE, ...)`.
- `get_unaligned_le32` from `<asm/unaligned.h>` (or
  `<linux/unaligned.h>` on newer kernels — check the header include in
  the C source, we handle both via preprocessor).
