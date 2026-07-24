//! Process-triggered profile automation — the LLT "Actions" analog.
//!
//! The tray evaluates the user's `app_profile_rules` against the running
//! process names every refresh tick. First matching rule wins; when it
//! first matches, the current profile is remembered and restored once no
//! rule matches any more. A manual profile switch while a rule is in force
//! deactivates the automation silently — the user always outranks it.
//!
//! Switching is asynchronous: `evaluate` returns a request and the caller
//! reports the outcome back through `confirm`. A rule counts as "in force"
//! only after its switch is confirmed, so a failed or slow D-Bus call is
//! never mistaken for a manual override.

use legionix_core::gui_config::AppProfileRule;

/// The kernel truncates `/proc/*/comm` to this many bytes.
const COMM_MAX: usize = 15;

/// Running `comm` names of the current user's processes, lowercased and
/// deduplicated. Other users' processes and system services are excluded:
/// they must not trigger profile transitions in this session.
pub fn running_process_names() -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let my_uid = std::fs::metadata("/proc/self").map(|m| m.uid()).ok();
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
                .filter(|entry| {
                    entry
                        .metadata()
                        .map(|meta| Some(meta.uid()) == my_uid)
                        .unwrap_or(false)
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
    // Truncate the pattern the way the kernel truncates `comm`, so a rule
    // naming the full executable still matches its shortened process name.
    let mut end = pattern.len().min(COMM_MAX);
    while !pattern.is_char_boundary(end) {
        end -= 1;
    }
    let pattern = &pattern[..end];
    !pattern.is_empty() && running.iter().any(|name| name.contains(pattern))
}

/// State machine deciding when to switch and when to revert.
#[derive(Default)]
pub struct ProcessAutomation {
    /// Pattern + profile of the rule currently in force (switch confirmed).
    active: Option<(String, String)>,
    /// Switch handed to the executor but not yet confirmed. While set, the
    /// observed profile is stale and no decisions are taken from it.
    in_flight: Option<(String, String)>,
    /// Profile to restore when the matching process disappears.
    revert_to: Option<String>,
    /// Rules the user overrode manually; they must not re-fire until their
    /// processes have actually exited (otherwise the automation would flip
    /// the profile right back one tick after the manual choice).
    suppressed: Vec<String>,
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
        if self.in_flight.is_some() {
            // A switch is still executing; wait for `confirm` before
            // trusting `current_profile` again.
            return None;
        }
        self.suppressed.retain(|pattern| {
            rules
                .iter()
                .any(|rule| rule.pattern == *pattern && rule_matches(rule, running))
        });

        // The user switched manually while a rule was in force: stand down
        // and keep every currently matching rule quiet until its process
        // exits, so the automation cannot fight the manual choice.
        if let Some((_, expected)) = &self.active
            && current_profile != expected
        {
            for rule in rules {
                if rule_matches(rule, running) && !self.suppressed.contains(&rule.pattern) {
                    self.suppressed.push(rule.pattern.clone());
                }
            }
            self.active = None;
            self.revert_to = None;
            return None;
        }

        let matched = rules.iter().find(|rule| {
            !self.suppressed.contains(&rule.pattern)
                && choices.contains(&rule.profile)
                && rule_matches(rule, running)
        });

        match (&self.active, matched) {
            // The confirmed rule is unchanged and still matching.
            (Some((pattern, expected)), Some(rule))
                if *pattern == rule.pattern && *expected == rule.profile =>
            {
                None
            }
            // A different rule now wins — a higher-priority app appeared,
            // or the rule's target profile was edited while it runs.
            (_, Some(rule)) => {
                if self.active.is_none() {
                    self.revert_to = Some(current_profile.to_string());
                }
                if current_profile == rule.profile {
                    // Nothing to switch; the rule is trivially in force.
                    self.active = Some((rule.pattern.clone(), rule.profile.clone()));
                    None
                } else {
                    // `active` keeps the previous rule until the executor
                    // confirms, so a failed handover keeps its revert state.
                    self.in_flight = Some((rule.pattern.clone(), rule.profile.clone()));
                    Some(rule.profile.clone())
                }
            }
            // The matching process disappeared — restore what was before.
            // This is also the path an emptied rule list takes.
            (Some(_), None) => {
                let revert = self.revert_to.take();
                self.active = None;
                revert.filter(|profile| profile != current_profile && choices.contains(profile))
            }
            (None, None) => None,
        }
    }

    /// Report the outcome of the switch last requested by `evaluate`.
    pub fn confirm(&mut self, ok: bool) {
        match self.in_flight.take() {
            Some(rule) if ok => self.active = Some(rule),
            // The switch never happened. Without an earlier rule still in
            // force there is nothing to revert to; the rule itself re-fires
            // on the next tick (retry, not suppression).
            Some(_) if self.active.is_none() => self.revert_to = None,
            _ => {}
        }
    }

    /// True while a requested switch awaits its `confirm`.
    pub fn awaiting_confirm(&self) -> bool {
        self.in_flight.is_some()
    }

    /// True when a rule is in force or a switch is executing — the
    /// power-source automation yields to this.
    pub fn engaged(&self) -> bool {
        self.active.is_some() || self.in_flight.is_some()
    }

    /// Redirect the eventual revert. Used when an AC transition happens
    /// while a rule holds the profile: on process exit the machine must
    /// land on the profile the power source calls for, not the stale
    /// pre-rule one.
    pub fn set_revert(&mut self, profile: String) {
        if self.engaged() {
            self.revert_to = Some(profile);
        }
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
        auto.confirm(true);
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
        auto.confirm(true);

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
    fn failed_switch_is_retried_not_suppressed() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();

        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices()),
            Some("performance".into())
        );
        // In flight: the unchanged profile is NOT a manual override.
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices()),
            None
        );
        auto.confirm(false);
        // The daemon call failed — the rule fires again instead of
        // standing down until process exit.
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices()),
            Some("performance".into())
        );
        auto.confirm(false);
        // Process exits with the switch never applied: nothing to revert.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            None
        );
    }

    #[test]
    fn late_success_still_reverts_on_exit() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());
        // The process exits while the switch is still executing.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            None
        );
        auto.confirm(true);
        // The late success left the forced profile behind — revert it.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("balanced".into())
        );
    }

    #[test]
    fn emptied_rule_list_reverts_active_rule() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());
        auto.confirm(true);
        // The user removed every rule while one was in force.
        assert_eq!(
            auto.evaluate(&[], &running(&["steam"]), "performance", &choices()),
            Some("balanced".into())
        );
    }

    #[test]
    fn editing_the_target_profile_of_a_running_rule_takes_effect() {
        let mut auto = ProcessAutomation::default();
        auto.evaluate(
            &[rule("steam", "performance")],
            &running(&["steam"]),
            "balanced",
            &choices(),
        );
        auto.confirm(true);
        // Same pattern re-added with a different profile.
        let edited = [rule("steam", "low-power")];
        assert_eq!(
            auto.evaluate(&edited, &running(&["steam"]), "performance", &choices()),
            Some("low-power".into())
        );
        auto.confirm(true);
        // Exit still reverts to the original pre-automation profile.
        assert_eq!(
            auto.evaluate(&edited, &running(&[]), "low-power", &choices()),
            Some("balanced".into())
        );
    }

    #[test]
    fn ac_transition_during_active_rule_redirects_the_revert() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());
        auto.confirm(true);
        // Unplugged mid-game: the rule keeps the profile for now, but the
        // exit must land on the battery profile, not the pre-rule one.
        auto.set_revert("low-power".into());
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("low-power".into())
        );
    }

    #[test]
    fn manual_override_during_handover_wins() {
        let rules = [rule("blender", "performance"), rule("steam", "low-power")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());
        auto.confirm(true);
        // Blender appears in the same tick the user manually picks
        // balanced — every matching rule stands down.
        assert_eq!(
            auto.evaluate(
                &rules,
                &running(&["blender", "steam"]),
                "balanced",
                &choices()
            ),
            None
        );
        assert_eq!(
            auto.evaluate(
                &rules,
                &running(&["blender", "steam"]),
                "balanced",
                &choices()
            ),
            None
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
    fn pattern_longer_than_kernel_comm_matches_truncated_name() {
        // `comm` is 15 bytes; a rule naming the full binary still matches.
        let rules = [rule("libreoffice-writer", "performance")];
        let mut auto = ProcessAutomation::default();
        assert_eq!(
            auto.evaluate(
                &rules,
                &running(&["libreoffice-wri"]),
                "balanced",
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
        auto.confirm(true);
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
        auto.confirm(true);
        // ...both gone: revert to the ORIGINAL pre-automation profile.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("balanced".into())
        );
    }
}
