//! Platform profile control via the per-driver node of `lenovo-wmi-gamezone`,
//! with a fallback to the legacy aggregated `/sys/firmware/acpi/platform_profile`.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{read_trimmed, write_str, Error, Result};

const CLASS_DIR: &str = "/sys/class/platform-profile";
const LEGACY: &str = "/sys/firmware/acpi/platform_profile";
const GAMEZONE: &str = "lenovo-wmi-gamezone";

#[derive(Debug, Clone, Serialize)]
pub struct ProfileInterface {
    node: PathBuf,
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
                choices,
            });
        }
        Err(Error::NotFound("platform-profile (lenovo-wmi-gamezone)"))
    }

    pub fn current(&self) -> Result<String> {
        read_trimmed(&self.node)
    }

    /// Set the platform profile. Requires root. `custom` additionally requires
    /// AC power — the firmware silently falls back on battery.
    pub fn set(&self, profile: &str) -> Result<()> {
        if !self.choices.iter().any(|c| c == profile) {
            return Err(Error::UnknownProfile(profile.to_string()));
        }
        write_str(&self.node, profile)
    }
}
