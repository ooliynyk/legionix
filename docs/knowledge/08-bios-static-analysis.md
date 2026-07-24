# 08 — BIOS static analysis and portable firmware boundaries

## Provenance

Official Lenovo packages audited for Legion Slim 5 14APH8 / R9000X APH8S:

- MACN24WW package SHA-256:
  `82ebfa7619303e63cf90ed6a065f3eebba3f42529a998b9c022959a29970f0c1`
- MACN35WW:
  `5e0146a254b3979e2736e7e15b89a97da621b2565d5c22bf33a3d51f1dcb55b6`
- MACN38WW:
  `ccbfd2e3b15905bfeaa4bc33cc37273ccc7e944845386838118943b1ab17b652`

MACN24 changed WMI-tool return behaviour and EC/battery support. MACN35 and
MACN38 are documented primarily as security/UI releases. The Lenovo support
catalog can lag the official CDN, so retain package hashes and README model
provenance.

## What the image proves

MACN38's `LfcWmiServiceSmm` contains a `LENOVO WmiTable` SSDT and an
ACPI-to-SMI/EC mailbox dispatcher. Its static `_WDG` does not contain the
modern Other/Fan/Capdata GUIDs used at runtime. Therefore:

- static GUIDs, strings, AML names and HII forms prove discoverability only;
- the flash image alone does not prove the boot-time WMI ABI;
- runtime `_WDG`, capdata and exact object shapes are authoritative;
- AML selectors and EC method names observed on this model are not portable
  offsets or method contracts.

## Capability-first rule

Gate every endpoint independently from exact runtime GUID/capdata evidence.
DMI/product name and BIOS version are provenance and staleness keys only, never
feature-enablement keys. Unknown object length, instance ambiguity, enum,
unit, getter or side effect keeps an interface diagnostics-only.

Known fan methods 5/6 are allowed: the obsolete rule against all fan WMI
writes has been removed. The remaining rule is narrower—never guess a method
ID or buffer; validate input domain, serialize, read back, and restore only a
fully pre-read state after an explicit write error.

## Base profiles

Stock profile memory is stored separately from mutable presets:

- Only with the `lenovo-wmi-gamezone` provider, Capdata01 raw modes
  `01/02/03/e0/ff` may map to matching advertised
  low-power/balanced/performance/max-power/custom profiles. A generic legacy
  platform-profile provider keeps those raw modes unmapped.
- Each attribute retains raw ID, support bits, default, min/max and step.
- A performance capture is marked complete only when every advertised record
  for that raw mode is valid, unique, and its default fits a non-zero-step
  min/max grid. Malformed/duplicate records are retained as partial evidence.
- Unknown IDs and modes are preserved.
- Fan table records retain raw mode/fan/sensor IDs and controller-domain
  thresholds; an RPM value of zero is valid data, not missing evidence.
- Missing data produces a partial baseline, never zeros or inferred values.

No profile switch or firmware write is needed to capture these declarations.
The GUI may offer validated known defaults from the exact
`provider|product|BIOS` capture as a source for new or existing user presets.
Partial captures remain usable only for their known attributes and must be
labelled as partial. Fan table RPM/threshold evidence is never translated into
editable method-5 curve levels.
