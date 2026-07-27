//! Stable machine-readable error codes shared by the daemon and GUI.

/// Custom firmware attributes are only writable while the charger is online.
pub const CUSTOM_PROFILE_REQUIRES_AC: &str = "LEGIONIX_CUSTOM_PROFILE_REQUIRES_AC";

/// The power-source probe could not establish whether the charger is online.
pub const AC_STATE_UNKNOWN: &str = "LEGIONIX_AC_STATE_UNKNOWN";
