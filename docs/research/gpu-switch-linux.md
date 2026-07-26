# GPU-Mode Switching on Linux — Legion Slim 5 14APH8

> **Historical snapshot, superseded.** This note describes one VFIO-bound
> Switchable boot observed on 2026-07-20. Its NO-GO verdict, missing-interface
> inventory and claim that the internal panel was never connected to NVIDIA
> are not current capability conclusions. Official MACN38WW IFR plus a
> Windows/Vantage dGPU-only roundtrip later proved the exact next-boot BIOS
> `Graphics Device` route and an NVIDIA-owned eDP topology. Use
> [KB 10 — GPU display routing on 82Y5/MACN38WW](../knowledge/10-gpu-display-routing-82y5.md)
> as the current evidence and safety contract. The body below is retained to
> preserve the state-specific investigation history.

**Date:** 2026-07-20  
**Hardware:** Legion Slim 5 14APH8 — Ryzen 7 7840HS + AMD Radeon 780M (iGPU, `06:00.0`) + NVIDIA RTX 4060 Max-Q (`01:00.0`)  
**OS:** CachyOS, kernel 6.1+

---

## Machine state at time of investigation

```
01:00.0 VGA compatible controller: NVIDIA RTX 4060 Max-Q (rev a1)
        Kernel driver in use: vfio-pci
06:00.0 VGA compatible controller: AMD Phoenix1 (Radeon 780M)
        Kernel driver in use: amdgpu   [boot_vga = 1]
```

The dGPU is **already isolated** by an existing `vfio-pci` config
(`/etc/modprobe.d/vfio-nvidia.conf`).  The `nvidia` and `nouveau` kernel
drivers are **not loaded**.  The dGPU runtime power status is `suspended`.

---

## Mechanism 1 — Kernel sysfs

**What was found:**

| Path | Result |
|------|--------|
| `find /sys -maxdepth 5 -iname '*gpu*mode*'` | No results |
| `find /sys -maxdepth 5 -iname '*mux*'` | `/sys/class/mux` exists but is **empty** (no MUX devices enumerated); only perf-event `mux_interval_ms` pseudo-files |
| `/sys/firmware/acpi/tables/ \| grep -i mux` | No MUX ACPI table (DSNX/NBCI-style MUX ACPI table absent) |
| `/sys/devices/platform/lenovo-wmi-*/gpu_mode` | Not present |
| `/sys/class/drm/` | `card1` (AMD iGPU only); no NVIDIA DRM node |

**Conclusion:** The kernel exposes no runtime GPU-mode sysfs interface on this
machine.  The `lenovo-wmi-*` drivers do not publish a `gpu_mode` attribute
(that attribute exists only on older BIOS/WMI generations, not APH8 with
MACN38WW firmware).

**Effort:** N/A — nothing to build against.  
**Reboot requirement:** N/A.  
**Blocker:** No kernel interface available.

---

## Mechanism 2 — envycontrol approach

envycontrol (https://github.com/bayasdev/envycontrol) performs GPU-mode
switching by:

1. **`integrated` mode** — writes a modprobe blacklist for `nvidia`,
   `nvidia_drm`, `nvidia_modeset`, `nouveau`; removes X11/Wayland compositor
   configs that reference the dGPU; optionally removes udev rules that keep the
   dGPU awake.  Requires **reboot**.
2. **`hybrid` mode** — removes the blacklists; writes udev rules that invoke
   `nvidia-sleep` hooks and set PCI power management to `auto`; optionally
   installs `/etc/X11/xorg.conf.d/` snippet to enable PRIME offload.
   Requires **reboot**.
3. **`nvidia` mode** — blacklists the iGPU (`amdgpu`), writes X11 config to
   output exclusively through the dGPU.  Requires **reboot**.

The approach is purely a **modprobe blacklist + config file manipulation**;
all changes take effect only after a cold reboot.  It does not use any
in-kernel MUX API.

**On this machine:** The dGPU is already pinned to `vfio-pci` via
`/etc/modprobe.d/vfio-nvidia.conf` (ids=`10de:28a0,10de:22be`, softdep
pre-loads vfio-pci before nvidia/nouveau).  An envycontrol-style transition
would need to:
- Remove or override `vfio-nvidia.conf`.
- Add/remove the nvidia blacklist.
- Reboot.

legionix could replicate this: write/remove a file under `/etc/modprobe.d/`
(requires root / polkit), then prompt the user to reboot.

**Effort:** Medium — file I/O + polkit action + reboot UX.  
**Reboot requirement:** **Yes, always.**  
**Blocker:** No runtime switching.  Works only as a "set mode and reboot" flow.

---

## Mechanism 3 — BIOS MUX / Advanced Optimus

The Legion Slim 5 14APH8 ships with BIOS **MACN38WW** (confirmed via
`dmidecode -s bios-version`).  This is a recent Lenovo BIOS for the 2023
generation.

Key findings from hardware inspection and known Lenovo documentation:

- `/sys/class/mux` is empty — no Advanced Optimus MUX device is enumerated by
  the kernel (`drm_dp_mst` or `amdgpu`/`nvidia` MUX interfaces both absent).
- No MUX-related ACPI table is present (no NBCI `NVOP` / DSM method advertised).
- The BIOS does offer a "GPU Mode" option (Hybrid / Discrete / iGPU Only) in
  the BIOS Setup menu (confirmed on APH8 forum reports for MACN38WW), but this
  is a **BIOS-side MUX** that takes effect at next POST — there is no runtime
  handshake interface exposed to the OS.
- `boot_vga = 1` is set on the AMD iGPU, confirming the current BIOS mode is
  Hybrid (or iGPU-only), not Discrete.

A programmatic BIOS switch would require either:
- Writing to the firmware attribute via
  `/sys/class/firmware-attributes/lenovo-wmi-other-0/` — this interface is
  already used by legionix for other tunables, but the GPU-mode attribute has
  **not been observed** to exist on this BIOS/WMI combination.
- Using `WMI_METHOD_ID` calls directly — undocumented and risky.

**Effort:** Unknown/high (reverse engineering WMI).  
**Reboot requirement:** **Yes** (BIOS MUX applies at POST).  
**Blocker:** No firmware-attribute path for GPU mode observed in sysfs.

---

## Mechanism 4 — PCIe bind/unbind

The dGPU (`0000:01:00.0`) is currently bound to `vfio-pci`.  Its IOMMU group
type is `DMA-FQ`, containing only `01:00.0` (GPU) and `01:00.1` (HDMI audio).
Runtime power status: `suspended`.

**Unbind / rebind flow (dry-run description — not executed):**

```sh
# Step 1: unbind from vfio-pci (device goes into unbound/D3cold)
echo "0000:01:00.0" > /sys/bus/pci/drivers/vfio-pci/unbind

# Step 2: override driver and bind to nvidia
echo "nvidia" > /sys/bus/pci/devices/0000:01:00.0/driver_override
echo "0000:01:00.0" > /sys/bus/pci/drivers/nvidia/bind
# (nvidia kernel module must be loaded first: modprobe nvidia)
```

Reversibility (back to vfio-pci, no reboot needed in theory):
```sh
echo "0000:01:00.0" > /sys/bus/pci/drivers/nvidia/unbind
echo "vfio-pci" > /sys/bus/pci/devices/0000:01:00.0/driver_override
echo "0000:01:00.0" > /sys/bus/pci/drivers/vfio-pci/bind
```

**Critical constraint — display output path:**  
The dGPU's outputs are **not** connected to the eDP panel.  The internal
display (`card1-eDP-1`) is driven exclusively by the AMD iGPU.  Binding
the NVIDIA GPU at runtime under a running Wayland/X11 session using
`vfio-pci → nvidia` transition would:
- Make the dGPU available for PRIME offload (`DRI_PRIME=1`) or CUDA.
- **Not** switch the display output (still AMD iGPU).
- Carry a risk of compositor instability if the display server has already
  probed the DRM device list (most modern compositors handle late GPU hotplug
  poorly).

**Power savings when dGPU is in vfio-pci + suspended:** Already achieved —
the device is in D3 `suspended` with `power/control = auto`.  There is no
additional power gain from unbinding vs leaving in vfio-pci-suspended.

**Effort:** Medium — bind/unbind + modprobe + polkit.  Fragile at runtime.  
**Reboot requirement:** No, but compositor restart may be needed in practice.  
**Blocker:** Compositor stability risk; `nvidia` module must be loaded;
driver_override of a vfio-pci device in a live session is not well-tested
upstream.  legionix has no display-server restart capability.

---

## Summary table

| Mechanism | Exists on this machine | Runtime? | Effort | Verdict |
|---|---|---|---|---|
| Kernel sysfs (`gpu_mode`, MUX) | No | — | — | Blocked |
| envycontrol-style (modprobe blacklist) | Replicable | No (reboot) | Medium | Possible, reboot only |
| BIOS MUX via firmware-attributes | Not exposed | No (reboot) | High/unknown | Blocked |
| PCIe bind/unbind (vfio→nvidia) | Mechanically possible | Yes (fragile) | Medium | Risky, no display switch |

---

## Decision — NO-GO

**Verdict: NO-GO for building GPU-mode switching into legionix at this time.**

No kernel-level runtime MUX interface is present on the Legion Slim 5 14APH8.
The only practical software paths are (a) envycontrol-style modprobe blacklist
editing requiring a reboot, and (b) PCIe bind/unbind at runtime which is
fragile under a live compositor and provides no display-output switching.  The
BIOS does expose a GPU-mode toggle in firmware setup but does not surface it
through the `lenovo-wmi-*` firmware-attributes interface in the current BIOS
version (MACN38WW).

The machine is already in an optimal state: the dGPU is isolated under
`vfio-pci` and suspended (D3), delivering maximum power savings with the iGPU
driving the display.  Adding a reboot-required blacklist toggle would duplicate
what envycontrol already handles well, at non-trivial implementation cost and
with no runtime benefit.

**Recommended manual alternatives:** Use [envycontrol](https://github.com/bayasdev/envycontrol)
for switching between integrated/hybrid/discrete modes (requires reboot), or
toggle "GPU Mode" directly in the BIOS Setup (F2 at POST).
