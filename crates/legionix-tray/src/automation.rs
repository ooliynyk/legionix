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
//! never mistaken for a manual override. Reverts go through the same
//! request/confirm cycle: a failed revert retries on the next tick for as
//! long as the automation's own profile is still in place.

use legionix_core::gui_config::AppProfileRule;

/// Running process names of the current user, lowercased and deduplicated.
/// Other users' processes and system services are excluded: they must not
/// trigger profile transitions in this session.
///
/// The primary name per process is the `/proc/PID/exe` basename (full
/// executable name — `comm` alone is truncated to 15 bytes and cannot
/// distinguish binaries sharing a long prefix), with the `argv[0]` basename
/// as fallback when `exe` is unreadable. `comm` is kept as an additional
/// alias: existing rules were written against it, and it is the only name
/// some processes expose.
pub fn running_process_names() -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let my_uid = std::fs::metadata("/proc/self").map(|m| m.uid()).ok();
    let mut names: Vec<String> = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return names;
    };
    for entry in entries.flatten() {
        let numeric = entry
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit());
        if !numeric {
            continue;
        }
        let owned = entry.metadata().map(|meta| Some(meta.uid()) == my_uid);
        if !owned.unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        let exe = std::fs::read_link(path.join("exe"))
            .ok()
            .and_then(|target| {
                target.file_name().map(|name| {
                    name.to_string_lossy()
                        .trim_end_matches(" (deleted)")
                        .to_lowercase()
                })
            })
            .or_else(|| {
                let raw = std::fs::read(path.join("cmdline")).ok()?;
                let argv0 = String::from_utf8_lossy(raw.split(|&b| b == 0).next()?);
                let base = argv0.rsplit('/').next()?.trim().to_lowercase();
                (!base.is_empty()).then_some(base)
            });
        if let Some(name) = exe {
            names.push(name);
        }
        if let Ok(comm) = std::fs::read_to_string(path.join("comm")) {
            let comm = comm.trim().to_lowercase();
            if !comm.is_empty() {
                names.push(comm);
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

fn rule_matches(rule: &AppProfileRule, running: &[String]) -> bool {
    let pattern = rule.pattern.trim().to_lowercase();
    !pattern.is_empty() && running.iter().any(|name| name.contains(&pattern))
}

/// A switch handed to the executor, awaiting its outcome.
enum Flight {
    /// Forward switch into a rule's profile.
    Engage { pattern: String, profile: String },
    /// Restoring the pre-automation (or deferred power-source) profile.
    Revert { profile: String },
}

/// State machine deciding when to switch and when to revert.
#[derive(Default)]
pub struct ProcessAutomation {
    /// Pattern + profile of the rule currently in force (switch confirmed).
    active: Option<(String, String)>,
    /// Switch handed to the executor but not yet confirmed. While set, the
    /// observed profile is stale and no decisions are taken from it.
    in_flight: Option<Flight>,
    /// Profile to restore when the matching process disappears.
    revert_to: Option<String>,
    /// True when `revert_to` carries a power-source target deferred behind
    /// an engaged rule — it must still be applied even if the rule's own
    /// switch fails, because the AC transition that produced it is gone.
    revert_pinned: bool,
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
        // exits, so the automation cannot fight the manual choice. This
        // also cancels a pending failed revert and a deferred AC target —
        // the manual pick is newer than both.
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
            self.revert_pinned = false;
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
                // A pinned power-source target outranks the plain snapshot.
                if self.active.is_none() && !self.revert_pinned {
                    self.revert_to = Some(current_profile.to_string());
                }
                if current_profile == rule.profile {
                    // Nothing to switch; the rule is trivially in force.
                    self.active = Some((rule.pattern.clone(), rule.profile.clone()));
                    None
                } else {
                    // `active` keeps the previous rule until the executor
                    // confirms, so a failed handover keeps its revert state.
                    self.in_flight = Some(Flight::Engage {
                        pattern: rule.pattern.clone(),
                        profile: rule.profile.clone(),
                    });
                    Some(rule.profile.clone())
                }
            }
            // The matching process disappeared — restore what was before.
            // This is also the path an emptied rule list takes.
            (Some(_), None) => {
                let worth = self
                    .revert_to
                    .as_ref()
                    .is_some_and(|profile| profile != current_profile && choices.contains(profile));
                if worth {
                    // `active` and `revert_to` stay until the executor
                    // confirms: a failed revert retries next tick, and a
                    // manual switch in the meantime still hits the
                    // override guard above.
                    let profile = self.revert_to.clone().unwrap();
                    self.in_flight = Some(Flight::Revert {
                        profile: profile.clone(),
                    });
                    Some(profile)
                } else {
                    self.active = None;
                    self.revert_to = None;
                    self.revert_pinned = false;
                    None
                }
            }
            (None, None) => {
                // A pinned power-source target left behind by a failed
                // engage still has to be applied once the automation is
                // idle — the AC transition that requested it already
                // consumed its edge.
                if self.revert_pinned
                    && let Some(target) = self.revert_to.clone()
                {
                    if target == current_profile || !choices.contains(&target) {
                        self.revert_to = None;
                        self.revert_pinned = false;
                        None
                    } else {
                        self.in_flight = Some(Flight::Revert {
                            profile: target.clone(),
                        });
                        Some(target)
                    }
                } else {
                    None
                }
            }
        }
    }

    /// Report the outcome of the switch last requested by `evaluate`.
    pub fn confirm(&mut self, ok: bool) {
        match self.in_flight.take() {
            Some(Flight::Engage { pattern, profile }) if ok => {
                self.active = Some((pattern, profile));
            }
            Some(Flight::Engage { .. }) => {
                // The switch never happened; the rule re-fires next tick
                // (retry, not suppression). A plain profile snapshot is
                // dropped, but a pinned power-source target survives so
                // the idle path can still apply it.
                if self.active.is_none() && !self.revert_pinned {
                    self.revert_to = None;
                }
            }
            Some(Flight::Revert { profile }) if ok => {
                self.active = None;
                // A power-source transition during the revert may have
                // pinned a newer target; only clear what was applied.
                if self.revert_to.as_deref() == Some(profile.as_str()) {
                    self.revert_to = None;
                    self.revert_pinned = false;
                }
            }
            // With `active` still held the exit path retries the revert
            // next tick. An idle pinned revert gets a single attempt —
            // retrying without an `active` anchor could fight a manual
            // switch it has no way to detect.
            Some(Flight::Revert { .. }) if self.active.is_none() => {
                self.revert_to = None;
                self.revert_pinned = false;
            }
            _ => {}
        }
    }

    /// True when the awaited switch is a forward engage (strict preset
    /// resolution applies) rather than a revert.
    pub fn awaiting_engage(&self) -> bool {
        matches!(self.in_flight, Some(Flight::Engage { .. }))
    }

    /// True when a rule is in force or a switch is executing — the
    /// power-source automation yields to this.
    pub fn engaged(&self) -> bool {
        self.active.is_some() || self.in_flight.is_some()
    }

    /// Redirect the eventual revert. Used when an AC transition happens
    /// while a rule holds the profile: on process exit the machine must
    /// land on the profile the power source calls for, not the stale
    /// pre-rule one. The pin also survives a failed engage, so the AC
    /// target is applied once the automation goes idle.
    pub fn set_revert(&mut self, profile: String) {
        if self.engaged() {
            self.revert_to = Some(profile);
            self.revert_pinned = true;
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
        auto.confirm(true);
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
    fn failed_revert_retries_until_it_lands() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());
        auto.confirm(true);

        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("balanced".into())
        );
        auto.confirm(false);
        // The revert write failed and the forced profile is still in
        // place — try again instead of abandoning it.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("balanced".into())
        );
        auto.confirm(true);
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            None
        );
    }

    #[test]
    fn manual_switch_during_failed_revert_wins() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());
        auto.confirm(true);
        auto.evaluate(&rules, &running(&[]), "performance", &choices());
        auto.confirm(false);
        // The user picked low-power while the revert was failing: the
        // retry must stop — their choice is newer.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "low-power", &choices()),
            None
        );
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "low-power", &choices()),
            None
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
    fn deferred_ac_target_survives_failed_engage() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices()),
            Some("performance".into())
        );
        // AC transition arrives while the engage is in flight...
        auto.set_revert("low-power".into());
        // ...and the engage then fails, with the process already gone.
        auto.confirm(false);
        // The AC edge was consumed — its target must still be applied.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            Some("low-power".into())
        );
        auto.confirm(true);
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "low-power", &choices()),
            None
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
    fn full_executable_names_distinguish_shared_comm_prefixes() {
        // Names come from the exe basename, so two binaries sharing the
        // same 15-byte `comm` prefix stay distinguishable and a full-name
        // rule matches exactly.
        let rules = [rule("libreoffice-calc-bin", "performance")];
        let mut auto = ProcessAutomation::default();
        assert_eq!(
            auto.evaluate(
                &rules,
                &running(&["libreoffice-writer-bin"]),
                "balanced",
                &choices()
            ),
            None
        );
        assert_eq!(
            auto.evaluate(
                &rules,
                &running(&["libreoffice-calc-bin"]),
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
