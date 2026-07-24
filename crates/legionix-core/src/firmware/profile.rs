//! Platform profile control via the per-driver node of `lenovo-wmi-gamezone`,
//! with a fallback to the legacy aggregated `/sys/firmware/acpi/platform_profile`.

use std::{
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use serde::Serialize;

use crate::error::{Error, Result, read_trimmed, write_str};

const CLASS_DIR: &str = "/sys/class/platform-profile";
const LEGACY: &str = "/sys/firmware/acpi/platform_profile";
const GAMEZONE: &str = "lenovo-wmi-gamezone";

#[derive(Debug, Clone, Serialize)]
pub struct ProfileInterface {
    node: PathBuf,
    provider: String,
    pub choices: Vec<String>,
}

impl ProfileInterface {
    /// Locate the gamezone per-driver node; fall back to the legacy node.
    pub fn discover() -> Result<Self> {
        if let Ok(entries) = std::fs::read_dir(CLASS_DIR) {
            for entry in entries.flatten() {
                let dir = entry.path();
                let name = read_trimmed(&dir.join("name")).unwrap_or_default();
                if name == GAMEZONE {
                    let choices = read_trimmed(&dir.join("choices"))?
                        .split_whitespace()
                        .map(str::to_string)
                        .collect();
                    return Ok(Self {
                        node: dir.join("profile"),
                        provider: name,
                        choices,
                    });
                }
            }
        }
        let legacy = Path::new(LEGACY);
        if legacy.exists() {
            let choices = read_trimmed(Path::new("/sys/firmware/acpi/platform_profile_choices"))?
                .split_whitespace()
                .map(str::to_string)
                .collect();
            return Ok(Self {
                node: legacy.to_path_buf(),
                provider: "legacy-acpi-platform-profile".into(),
                choices,
            });
        }
        Err(Error::NotFound("platform-profile (lenovo-wmi-gamezone)"))
    }

    pub fn current(&self) -> Result<String> {
        read_trimmed(&self.node)
    }

    pub fn node(&self) -> &Path {
        &self.node
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// Set the platform profile. Requires root. `custom` additionally requires
    /// AC power — the firmware silently falls back on battery.
    pub fn set(&self, profile: &str) -> Result<()> {
        if !self.choices.iter().any(|c| c == profile) {
            log::warn!(
                "platform profile rejected before write: requested={profile}; choices={}",
                self.choices.join(",")
            );
            return Err(Error::UnknownProfile(profile.to_string()));
        }
        let before = self.current();
        log::info!(
            "platform profile request={profile}; before={before:?}; node={}",
            self.node.display()
        );
        write_str(&self.node, profile)?;
        const READBACK_ATTEMPTS: u8 = 8;
        const READBACK_DELAY: Duration = Duration::from_millis(125);
        let mut after = self.current();
        for attempt in 1..=READBACK_ATTEMPTS {
            if matches!(after.as_deref(), Ok(got) if got == profile) {
                log::info!(
                    "platform profile verified={profile}; attempt={attempt}/{READBACK_ATTEMPTS}"
                );
                // Best-effort companion: bias the CPU governor's EPP the way
                // the firmware profile biases the platform. One chokepoint —
                // daemon and root-CLI writes both land here. No-op on
                // machines without EPP; `custom` leaves user tuning alone.
                legionix_hal::cpufreq::follow_profile(profile);
                return Ok(());
            }
            if attempt < READBACK_ATTEMPTS {
                log::debug!(
                    "platform profile read-back pending; requested={profile}; attempt={attempt}/{READBACK_ATTEMPTS}; observed={after:?}"
                );
                thread::sleep(READBACK_DELAY);
                after = self.current();
            }
        }
        let detail = format!(
            "requested={profile}; before={before:?}; read_back={after:?}; attempts={READBACK_ATTEMPTS}"
        );
        log::warn!("platform profile write did not verify; {detail}");
        Err(Error::NotApplied(detail))
    }
}

/// Profile *family* used for presentation grouping (tray accent, fan-curve
/// bookkeeping). Kept in one place so GUI, tray and daemon cannot diverge.
pub fn is_custom_family(profile: &str) -> bool {
    matches!(profile, "custom" | "max-power")
}

/// Profiles in which firmware-attribute writes actually apply. Verified live
/// on 16APH8 (M3CN49WW, kernel 7.0 lenovo-wmi-other): writing
/// `ppt_pl1_spl` in `max-power` returns EBUSY with an unchanged read-back,
/// while the same write in `custom` applies and reads back. Every
/// slider/apply/reapply path must gate on this, not on `is_custom_family`.
pub fn allows_attribute_writes(profile: &str) -> bool {
    profile == "custom"
}
