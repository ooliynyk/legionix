# 07 — No runtime heuristics on firmware / kernel values

**Rule.** Never introduce runtime "if value looks like X, transform it into Y"
magic when decoding firmware, kernel, or sysfs data. Decode by
**documented firmware/family convention** — a per-family gate, per-model
gate, or unconditional transform based on spec. If the convention isn't
documented, expose the raw value up and refuse to interpret.

## The specific incident (retired implementation)

Fan_Get_MaxSpeed on Legion AMD firmware returns RPM/100 (Slim 5 reports
64 for a 6400 RPM ceiling). First attempt at handling this:

```c
if (max && max < 1000)   // "if it looks scaled, scale it back up"
    max *= 100;
```

**Why this is wrong:**

1. It's not the spec — it's a value-shape guess. Nothing guarantees
   another Legion model won't report 900 raw RPM at its ceiling (some
   ultra-quiet designs do). We'd then multiply it to 90 000 — arc
   would never fill.
2. Same in reverse: a firmware returning 1200 raw RPM would skip the
   ×100 by our rule, even if it was actually 120 000 RPM in units-of-100
   (implausible for fans but the point stands — we're guessing).
3. Every heuristic threshold is a landmine on hardware we haven't
   personally tested. Legion AMD family alone spans Gen 8, 9, 10 with
   different EC generations.

**The fix:** stop using method 3 for this purpose. Current code reads the
explicit `ushort` RPM arrays in every declared `LENOVO_FAN_TABLE_DATA`
instance and takes a validated cross-record ceiling. Raw tuple IDs remain
raw; they are not mapped to hwmon channels by product-name or value shape.

## Also-heuristic patterns to avoid

- **Compositor detection by env-string containment** — never
  `if de.contains("KDE")` etc. Match `XDG_CURRENT_DESKTOP.split(':')[0]`
  against explicit whitelisted values.
- **Driver detection by /sys probe of "does the file exist"** — for
  optional features, sure, but for behavior branches, match by kernel
  module name (`/sys/module/<name>` presence) or DRM driver string
  (`/sys/class/drm/card*/device/driver/module`), not by inferring
  "there's a hwmon here so it must be X driver".
- **"If value is 0, treat as missing"** for values where 0 is a legit
  reading — e.g. a fan actually off is 0 RPM. Distinguish None (no read)
  from Some(0) (real zero) explicitly. `Option<u32>` at the boundary,
  clear semantics.
- **Product-year heuristics like `if year >= 2023` to enable a feature**
  — hardware capability is not a linear function of manufacturing year.
  Match by product model or a capability query (`CAPABILITY_DATA_00`).

## When the "heuristic" IS acceptable

- **Visual clamps at the render boundary.** `fraction.clamp(0.0, 1.0)`
  for an arc paint call — a fan overshoots its firmware-declared max by
  1% on a stress test → clamp is fine, it's a display artefact not a
  logic branch.
- **Explicit absence at the UI boundary.** If a trustworthy ceiling is
  unavailable, omit the percentage/arc rather than using a model constant.

## How to audit

Grep periodically:

```
grep -rn 'if .* < [0-9]\+.*\*=\|if .* > [0-9]\+.*\*=' crates/ dist/
grep -rn 'contains("KDE\|contains("GNOME\|contains("wayland' crates/
grep -rn '_input.*is_some\|value.*== 0\|filter(.*> 0)' crates/legionix-core/
```

Every hit is a candidate for either explicit convention or an audit
comment explaining why the heuristic is safe.
