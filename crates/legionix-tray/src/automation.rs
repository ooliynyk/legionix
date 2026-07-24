//! Process-triggered profile automation — the LLT "Actions" analog.
//!
//! The tray evaluates the user's `app_profile_rules` against the running
//! process names every refresh tick. First matching rule wins; when it
//! first matches, the current profile is remembered and restored once no
//! rule matches any more. A manual profile switch while a rule is in force
//! deactivates the automation silently — the user always outranks it.

use legionix_core::gui_config::AppProfileRule;

/// Running `comm` names, lowercased and deduplicated. `comm` is truncated
/// by the kernel to 15 bytes, which is why rules match by substring.
pub fn running_process_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir("/proc")
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .bytes()
                        .all(|b| b.is_ascii_digit())
                })
                .filter_map(|entry| std::fs::read_to_string(entry.path().join("comm")).ok())
                .map(|comm| comm.trim().to_lowercase())
                .filter(|comm| !comm.is_empty())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names.dedup();
    names
}

fn rule_matches(rule: &AppProfileRule, running: &[String]) -> bool {
    let pattern = rule.pattern.trim().to_lowercase();
    !pattern.is_empty() && running.iter().any(|name| name.contains(&pattern))
}

/// State machine deciding when to switch and when to revert.
#[derive(Default)]
pub struct ProcessAutomation {
    /// Pattern + profile of the rule currently in force.
    active: Option<(String, String)>,
    /// Profile to restore when the matching process disappears.
    revert_to: Option<String>,
    /// Rule the user overrode manually; it must not re-fire until its
    /// process has actually exited (otherwise the automation would flip
    /// the profile right back one tick after the manual choice).
    suppressed: Option<String>,
}

impl ProcessAutomation {
    /// Returns the profile to switch to, if any action is due this tick.
    pub fn evaluate(
        &mut self,
        rules: &[AppProfileRule],
        running: &[String],
        current_profile: &str,
        choices: &[String],
    ) -> Option<String> {
        if let Some(pattern) = &self.suppressed {
            let still_running = rules
                .iter()
                .any(|rule| rule.pattern == *pattern && rule_matches(rule, running));
            if !still_running {
                self.suppressed = None;
            }
        }
        let matched = rules.iter().find(|rule| {
            self.suppressed.as_ref() != Some(&rule.pattern)
                && choices.contains(&rule.profile)
                && rule_matches(rule, running)
        });

        match (&self.active, matched) {
            // A rule is in force and still matching.
            (Some((pattern, expected)), Some(rule)) if *pattern == rule.pattern => {
                if current_profile != expected {
                    // The user switched manually — stand down without
                    // fighting them, and don't revert on process exit.
                    self.suppressed = Some(pattern.clone());
                    self.active = None;
                    self.revert_to = None;
                }
                None
            }
            // A different rule now wins (higher-priority app appeared).
            (_, Some(rule)) => {
                if self.active.is_none() {
                    self.revert_to = Some(current_profile.to_string());
                }
                self.active = Some((rule.pattern.clone(), rule.profile.clone()));
                (current_profile != rule.profile).then(|| rule.profile.clone())
            }
            // The matching process disappeared — restore what was before.
            (Some((_, expected)), None) => {
                let revert = self.revert_to.take();
                let expected = expected.clone();
                self.active = None;
                revert.filter(|profile| {
                    // Only revert when the automation's own profile is still
                    // in force and the remembered one is still offered.
                    current_profile == expected
                        && profile != current_profile
                        && choices.contains(profile)
                })
            }
            (None, None) => None,
        }
    }

    /// Forget any in-force rule (used when the rule list becomes empty).
    pub fn reset(&mut self) {
        self.active = None;
        self.revert_to = None;
        self.suppressed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str, profile: &str) -> AppProfileRule {
        AppProfileRule {
            pattern: pattern.into(),
            profile: profile.into(),
        }
    }

    fn choices() -> Vec<String> {
        ["low-power", "balanced", "performance"]
            .map(String::from)
            .to_vec()
    }

    fn running(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn switches_on_match_and_reverts_on_exit() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();

        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices()),
            Some("performance".into())
        );
        // Still running: no repeated switching.
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "performance", &choices()),
            None
        );
        // Gone: revert to what was in force before.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("balanced".into())
        );
        // Stays quiet afterwards.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            None
        );
    }

    #[test]
    fn manual_override_stands_down_without_revert() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());

        // User picked low-power by hand while the game runs.
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "low-power", &choices()),
            None
        );
        // The rule must NOT flip the profile back while the game still runs.
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "low-power", &choices()),
            None
        );
        // Process exits — the manual choice must survive.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "low-power", &choices()),
            None
        );
        // A fresh launch re-arms the rule.
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "low-power", &choices()),
            Some("performance".into())
        );
    }

    #[test]
    fn first_rule_wins_and_matching_is_substring_case_insensitive() {
        let rules = [rule("Blender", "performance"), rule("steam", "balanced")];
        let mut auto = ProcessAutomation::default();
        assert_eq!(
            auto.evaluate(
                &rules,
                &running(&["blender-4.2", "steam"]),
                "low-power",
                &choices()
            ),
            Some("performance".into())
        );
    }

    #[test]
    fn unknown_profiles_and_empty_patterns_never_fire() {
        let rules = [rule("", "performance"), rule("steam", "turbo-nonsense")];
        let mut auto = ProcessAutomation::default();
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices()),
            None
        );
    }

    #[test]
    fn rule_handover_keeps_the_original_revert_profile() {
        let rules = [rule("blender", "performance"), rule("steam", "low-power")];
        let mut auto = ProcessAutomation::default();

        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices()),
            Some("low-power".into())
        );
        // Higher-priority app appears: switch again...
        assert_eq!(
            auto.evaluate(
                &rules,
                &running(&["blender", "steam"]),
                "low-power",
                &choices()
            ),
            Some("performance".into())
        );
        // ...both gone: revert to the ORIGINAL pre-automation profile.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("balanced".into())
        );
    }
}
