//! Embedded-controller bridge via `acpi_call`.
//!
//! Only source of true low-speed fan RPM on Legion generations where the
//! `yogafan` hwmon driver floors readings below ~50 RPM. Requires root and the
//! `acpi_call` kernel module loaded; every call is best-effort and returns
//! `None` when either is missing so callers can fall back to hwmon.

const ACPI_CALL: &str = "/proc/acpi/call";
const FAN_LEVEL_TO_RPM: i64 = 100;

/// True if `/proc/acpi/call` exists — i.e. the `acpi_call` kernel module is
/// loaded. Doesn't say anything about whether we have write access; callers
/// still need root.
pub fn available() -> bool {
    std::path::Path::new(ACPI_CALL).exists()
}

/// Invoke a single ACPI method and parse the hex result. Example:
/// `ec_read("\\_SB.PCI0.LPC0.EC0.FANS")`.
pub fn ec_read(method: &str) -> Option<i64> {
    std::fs::write(ACPI_CALL, method).ok()?;
    let out = std::fs::read_to_string(ACPI_CALL).ok()?;
    let s = out.trim_end_matches('\0').trim();
    let hex = s.strip_prefix("0x")?;
    i64::from_str_radix(hex, 16).ok()
}

/// True fan RPM read straight from the EC (level × 100). None when the EC is
/// unreachable (not root / acpi_call missing / method-not-found).
pub fn fan_rpm() -> Option<(i64, i64)> {
    let f1 = ec_read("\\_SB.PCI0.LPC0.EC0.FANS")?;
    let f2 = ec_read("\\_SB.PCI0.LPC0.EC0.FA2S").unwrap_or(0);
    Some((f1 * FAN_LEVEL_TO_RPM, f2 * FAN_LEVEL_TO_RPM))
}
