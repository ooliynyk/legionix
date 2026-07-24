//! CPU energy-performance preference (EPP) and boost via the standard
//! cpufreq sysfs. On AMD Legions `amd_pstate=active` exposes per-policy
//! `energy_performance_preference`; Intel's `intel_pstate` publishes the
//! same interface, so nothing here is vendor-gated. All probes degrade to
//! `None`/`NotFound` on kernels without the nodes.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result, read_trimmed, write_str};

const CPUFREQ: &str = "/sys/devices/system/cpu/cpufreq";
const EPP: &str = "energy_performance_preference";

fn policies_in(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut policies: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("policy"))
                && path.join(EPP).exists()
        })
        .collect();
    policies.sort();
    policies
}

/// Preferences advertised by policy0, in kernel order. Empty when the
/// platform has no EPP support (passive/guided pstate, old kernels).
pub fn available_preferences() -> Vec<String> {
    available_preferences_in(Path::new(CPUFREQ))
}

fn available_preferences_in(root: &Path) -> Vec<String> {
    let Some(policy) = policies_in(root).into_iter().next() else {
        return Vec::new();
    };
    read_trimmed(&policy.join("energy_performance_available_preferences"))
        .map(|raw| raw.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

/// The EPP shared by every policy, or `None` when unsupported or when
/// per-core values disagree (a transient state worth surfacing as "mixed"
/// rather than guessing).
pub fn preference() -> Result<Option<String>> {
    preference_in(Path::new(CPUFREQ))
}

fn preference_in(root: &Path) -> Result<Option<String>> {
    let policies = policies_in(root);
    if policies.is_empty() {
        return Ok(None);
    }
    let mut current: Option<String> = None;
    for policy in &policies {
        let value = read_trimmed(&policy.join(EPP))?;
        match &current {
            None => current = Some(value),
            Some(seen) if *seen != value => return Ok(Some("mixed".into())),
            Some(_) => {}
        }
    }
    Ok(current)
}

/// Write `preference` to every policy and verify each by read-back.
pub fn set_preference(preference: &str) -> Result<()> {
    set_preference_in(Path::new(CPUFREQ), preference)
}

fn set_preference_in(root: &Path, preference: &str) -> Result<()> {
    let allowed = available_preferences_in(root);
    if !allowed.iter().any(|p| p == preference) {
        return Err(Error::NotSupported(format!(
            "EPP {preference:?} not in advertised set {allowed:?}"
        )));
    }
    let policies = policies_in(root);
    if policies.is_empty() {
        return Err(Error::NotFound("cpufreq energy_performance_preference"));
    }
    for policy in &policies {
        let path = policy.join(EPP);
        write_str(&path, preference)?;
        let read_back = read_trimmed(&path)?;
        if read_back != preference {
            return Err(Error::NotSupported(format!(
                "EPP read-back mismatch on {}: wanted {preference:?}, got {read_back:?}",
                policy.display()
            )));
        }
    }
    log::info!(
        "cpufreq: EPP={preference} across {} policies",
        policies.len()
    );
    Ok(())
}

/// Per-profile EPP mapping. Follows what the firmware profiles mean rather
/// than inventing new semantics: quiet biases residency, performance biases
/// latency, everything else stays balanced.
pub fn preference_for_profile(profile: &str) -> Option<&'static str> {
    match profile {
        "low-power" | "quiet" => Some("power"),
        "balanced" => Some("balance_performance"),
        "performance" | "max-power" => Some("performance"),
        // custom = the user's hand-tuned limits; don't fight them with EPP.
        _ => None,
    }
}

/// Apply the mapped EPP for a freshly-switched platform profile.
/// Best-effort by design: machines without EPP just log and move on.
pub fn follow_profile(profile: &str) {
    let Some(preference) = preference_for_profile(profile) else {
        return;
    };
    if available_preferences().is_empty() {
        return;
    }
    match set_preference(preference) {
        Ok(()) => {}
        Err(error) => log::warn!("cpufreq: EPP follow-profile {profile}: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("legionix-cpufreq-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn policy(root: &Path, name: &str, epp: &str) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(EPP), format!("{epp}\n")).unwrap();
        std::fs::write(
            dir.join("energy_performance_available_preferences"),
            "default performance balance_performance balance_power power \n",
        )
        .unwrap();
        dir
    }

    #[test]
    fn reads_consensus_and_flags_mixed_preferences() {
        let root = fixture();
        policy(&root, "policy0", "balance_performance");
        policy(&root, "policy1", "balance_performance");
        assert_eq!(
            preference_in(&root).unwrap().as_deref(),
            Some("balance_performance")
        );

        std::fs::write(root.join("policy1").join(EPP), "power\n").unwrap();
        assert_eq!(preference_in(&root).unwrap().as_deref(), Some("mixed"));
        assert_eq!(preference_in(&fixture()).unwrap(), None);
    }

    #[test]
    fn set_preference_writes_every_policy_and_validates_the_value() {
        let root = fixture();
        policy(&root, "policy0", "default");
        policy(&root, "policy1", "default");

        set_preference_in(&root, "power").unwrap();
        for name in ["policy0", "policy1"] {
            assert_eq!(
                std::fs::read_to_string(root.join(name).join(EPP)).unwrap(),
                "power"
            );
        }

        assert!(set_preference_in(&root, "turbo-nonsense").is_err());
    }

    #[test]
    fn profile_mapping_covers_firmware_profiles_and_skips_custom() {
        assert_eq!(preference_for_profile("quiet"), Some("power"));
        assert_eq!(preference_for_profile("low-power"), Some("power"));
        assert_eq!(
            preference_for_profile("balanced"),
            Some("balance_performance")
        );
        assert_eq!(preference_for_profile("performance"), Some("performance"));
        assert_eq!(preference_for_profile("max-power"), Some("performance"));
        assert_eq!(preference_for_profile("custom"), None);
    }
}
