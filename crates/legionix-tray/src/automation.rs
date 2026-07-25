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

use legionix_core::gui_config::{AppProfileRule, ProfileTarget};
use std::os::unix::fs::MetadataExt;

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
    let my_uid = std::fs::metadata("/proc/self").map(|m| m.uid()).ok();
    running_process_names_in(std::path::Path::new("/proc"), my_uid)
}

fn process_identity(path: &std::path::Path) -> Option<(u32, String)> {
    use std::os::unix::fs::MetadataExt;

    let uid = path.metadata().ok()?.uid();
    let stat = std::fs::read_to_string(path.join("stat")).ok()?;
    // `comm` is parenthesized and may itself contain spaces or `)`, so split
    // after the final close paren. Field 22 (starttime) is index 19 in the
    // remaining field list that begins with field 3 (`state`).
    let (_, tail) = stat.rsplit_once(") ")?;
    let starttime = tail.split_whitespace().nth(19)?.to_owned();
    Some((uid, starttime))
}

fn running_process_names_in(root: &std::path::Path, my_uid: Option<u32>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let Some(my_uid) = my_uid else {
        return names;
    };
    let Ok(entries) = std::fs::read_dir(root) else {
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
        let path = entry.path();
        let Some(identity_before) = process_identity(&path) else {
            continue;
        };
        if identity_before.0 != my_uid {
            continue;
        }
        let mut process_names = Vec::new();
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
            process_names.push(name);
        }
        if let Ok(comm) = std::fs::read_to_string(path.join("comm")) {
            let comm = comm.trim().to_lowercase();
            if !comm.is_empty() {
                process_names.push(comm);
            }
        }
        // A PID can be recycled between directory enumeration and the reads
        // above. Never attribute names to a different process that inherited
        // the same numeric path.
        if process_identity(&path).as_ref() == Some(&identity_before) {
            names.extend(process_names);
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
    Engage {
        request_id: u64,
        pattern: String,
        target: ProfileTarget,
    },
    /// Restoring the pre-automation (or deferred power-source) profile.
    Revert {
        request_id: u64,
        target: ProfileTarget,
        from_profile: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchOutcome {
    Applied,
    /// The platform profile landed, but its complete preset/curve state did
    /// not. Keep ownership and retry or revert; never call it successful.
    ProfileOnly,
    Failed,
    Cancelled,
}

/// State machine deciding when to switch and when to revert.
#[derive(Default)]
pub struct ProcessAutomation {
    /// Pattern + profile of the rule currently in force (switch confirmed).
    active: Option<(String, ProfileTarget)>,
    /// The profile landed but its strict Custom state did not. A still
    /// matching rule must retry even though the profile name already agrees.
    active_incomplete: bool,
    /// A revert reached its target profile but did not restore the complete
    /// Custom state. Retry before interpreting the profile change as manual.
    revert_incomplete: Option<ProfileTarget>,
    /// Switch handed to the executor but not yet confirmed. While set, the
    /// observed profile is stale and no decisions are taken from it.
    in_flight: Option<Flight>,
    /// Profile to restore when the matching process disappears.
    revert_to: Option<ProfileTarget>,
    /// True when `revert_to` carries a power-source target deferred behind
    /// an engaged rule — it must still be applied even if the rule's own
    /// switch fails, because the AC transition that produced it is gone.
    revert_pinned: bool,
    /// Profile observed before a failed idle pinned revert. If a later tick
    /// sees a third profile, an external manual action superseded the retry.
    pinned_retry_from: Option<String>,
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
    ) -> Option<ProfileTarget> {
        if self.in_flight.is_some() {
            // A switch is still executing; wait for `confirm` before
            // trusting `current_profile` again.
            return None;
        }
        if let Some(target) = self.revert_incomplete.clone() {
            if current_profile == target.profile && choices.contains(&target.profile) {
                self.in_flight = Some(Flight::Revert {
                    request_id: 0,
                    target: target.clone(),
                    from_profile: current_profile.to_owned(),
                });
                return Some(target);
            }
            // Rollback landed on the automation-owned profile: resume the
            // ordinary decision path. Any third profile is a newer external
            // manual choice and must win.
            if !self
                .active
                .as_ref()
                .is_some_and(|(_, expected)| expected.profile == current_profile)
            {
                self.manual_override(rules, running);
                return None;
            }
            self.revert_incomplete = None;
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
            && current_profile != expected.profile
        {
            for rule in rules {
                if rule_matches(rule, running) && !self.suppressed.contains(&rule.pattern) {
                    self.suppressed.push(rule.pattern.clone());
                }
            }
            self.active = None;
            self.active_incomplete = false;
            self.revert_to = None;
            self.revert_pinned = false;
            self.pinned_retry_from = None;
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
                if *pattern == rule.pattern && *expected == rule.target() =>
            {
                if self.active_incomplete {
                    let target = rule.target();
                    self.in_flight = Some(Flight::Engage {
                        request_id: 0,
                        pattern: rule.pattern.clone(),
                        target: target.clone(),
                    });
                    Some(target)
                } else {
                    None
                }
            }
            // A different rule now wins — a higher-priority app appeared,
            // or the rule's target profile was edited while it runs.
            (_, Some(rule)) => {
                // A pinned power-source target outranks the plain snapshot.
                if self.active.is_none() && !self.revert_pinned {
                    self.revert_to = Some(ProfileTarget::new(current_profile, ""));
                }
                if current_profile == rule.profile && rule.profile != "custom" {
                    // Nothing to switch; the rule is trivially in force.
                    self.active = Some((rule.pattern.clone(), rule.target()));
                    self.active_incomplete = false;
                    None
                } else {
                    // `active` keeps the previous rule until the executor
                    // confirms, so a failed handover keeps its revert state.
                    let target = rule.target();
                    self.in_flight = Some(Flight::Engage {
                        request_id: 0,
                        pattern: rule.pattern.clone(),
                        target: target.clone(),
                    });
                    Some(target)
                }
            }
            // The matching process disappeared — restore what was before.
            // This is also the path an emptied rule list takes.
            (Some(_), None) => {
                let worth = self.revert_to.as_ref().is_some_and(|target| {
                    choices.contains(&target.profile)
                        && (target.profile != current_profile
                            || self
                                .active
                                .as_ref()
                                .is_some_and(|(_, active)| !active.preset.is_empty()))
                });
                if worth {
                    // `active` and `revert_to` stay until the executor
                    // confirms: a failed revert retries next tick, and a
                    // manual switch in the meantime still hits the
                    // override guard above.
                    let target = self.revert_to.clone().unwrap();
                    self.in_flight = Some(Flight::Revert {
                        request_id: 0,
                        target: target.clone(),
                        from_profile: current_profile.to_owned(),
                    });
                    Some(target)
                } else {
                    self.active = None;
                    self.active_incomplete = false;
                    self.revert_to = None;
                    self.revert_pinned = false;
                    self.pinned_retry_from = None;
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
                    if self.pinned_retry_from.as_ref().is_some_and(|before| {
                        before != current_profile && target.profile != current_profile
                    }) {
                        self.revert_to = None;
                        self.revert_pinned = false;
                        self.pinned_retry_from = None;
                        return None;
                    }
                    if (target.profile == current_profile && target.preset.is_empty())
                        || !choices.contains(&target.profile)
                    {
                        self.revert_to = None;
                        self.revert_pinned = false;
                        self.pinned_retry_from = None;
                        None
                    } else {
                        self.in_flight = Some(Flight::Revert {
                            request_id: 0,
                            target: target.clone(),
                            from_profile: current_profile.to_owned(),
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
    pub fn bind_request(&mut self, request_id: u64) {
        match self.in_flight.as_mut() {
            Some(Flight::Engage {
                request_id: bound, ..
            })
            | Some(Flight::Revert {
                request_id: bound, ..
            }) => *bound = request_id,
            None => {}
        }
    }

    /// Ignore completions from an older flight. Manual intent can clear a
    /// long-running request and a fresh process launch can create another
    /// same-profile flight before the old executor result arrives.
    pub fn confirm(&mut self, request_id: u64, outcome: SwitchOutcome) {
        let awaited = match self.in_flight.as_ref() {
            Some(Flight::Engage {
                request_id: bound, ..
            })
            | Some(Flight::Revert {
                request_id: bound, ..
            }) => *bound,
            None => return,
        };
        if awaited != request_id {
            return;
        }
        match self.in_flight.take() {
            Some(Flight::Engage {
                pattern, target, ..
            }) if outcome == SwitchOutcome::Applied => {
                self.active = Some((pattern, target));
                self.active_incomplete = false;
            }
            Some(Flight::Engage {
                pattern, target, ..
            }) if outcome == SwitchOutcome::ProfileOnly => {
                self.active = Some((pattern, target));
                self.active_incomplete = true;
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
            Some(Flight::Revert { target, .. }) if outcome == SwitchOutcome::Applied => {
                self.active = None;
                self.active_incomplete = false;
                self.revert_incomplete = None;
                self.pinned_retry_from = None;
                // A power-source transition during the revert may have
                // pinned a newer target; only clear what was applied.
                if self.revert_to.as_ref() == Some(&target) {
                    self.revert_to = None;
                    self.revert_pinned = false;
                }
            }
            Some(Flight::Revert { target, .. }) if outcome == SwitchOutcome::ProfileOnly => {
                self.revert_incomplete = Some(target);
            }
            // With `active` still held the exit path retries normally. An
            // idle pinned revert also retries while the observed profile is
            // unchanged; a third profile is treated as external manual intent.
            Some(Flight::Revert { from_profile, .. }) if self.active.is_none() => {
                self.pinned_retry_from = Some(from_profile);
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
    pub fn set_revert(&mut self, target: ProfileTarget) {
        if self.engaged() {
            self.revert_to = Some(target);
            self.revert_pinned = true;
            self.pinned_retry_from = None;
        }
    }

    /// Explicit tray-menu intent outranks every queued automation request.
    /// Suppress currently matching rules until their process exits and drop
    /// any stale restore target; the executor independently cancels requests
    /// tagged with an older manual epoch.
    pub fn manual_override(&mut self, rules: &[AppProfileRule], running: &[String]) {
        for rule in rules {
            if rule_matches(rule, running) && !self.suppressed.contains(&rule.pattern) {
                self.suppressed.push(rule.pattern.clone());
            }
        }
        self.active = None;
        self.active_incomplete = false;
        self.in_flight = None;
        self.revert_to = None;
        self.revert_pinned = false;
        self.revert_incomplete = None;
        self.pinned_retry_from = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str, profile: &str) -> AppProfileRule {
        AppProfileRule {
            pattern: pattern.into(),
            profile: profile.into(),
            preset: String::new(),
        }
    }

    fn preset_rule(pattern: &str, preset: &str) -> AppProfileRule {
        AppProfileRule {
            pattern: pattern.into(),
            profile: "custom".into(),
            preset: preset.into(),
        }
    }

    #[test]
    fn named_custom_preset_is_exact_and_restores_prior_custom_state() {
        let rules = [preset_rule("steam", "Gaming")];
        let choices = ["balanced", "custom"].map(String::from).to_vec();
        let mut auto = ProcessAutomation::default();

        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "custom", &choices),
            Some(ProfileTarget::new("custom", "Gaming"))
        );
        auto.confirm(0, SwitchOutcome::Applied);
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "custom", &choices),
            Some(ProfileTarget::new("custom", ""))
        );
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
        auto.confirm(0, SwitchOutcome::Applied);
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
        auto.confirm(0, SwitchOutcome::Applied);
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
        auto.confirm(0, SwitchOutcome::Applied);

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
        auto.confirm(0, SwitchOutcome::Failed);
        // The daemon call failed — the rule fires again instead of
        // standing down until process exit.
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices()),
            Some("performance".into())
        );
        auto.confirm(0, SwitchOutcome::Failed);
        // Process exits with the switch never applied: nothing to revert.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            None
        );
    }

    #[test]
    fn partial_custom_engage_is_owned_and_retried() {
        let rules = [rule("steam", "custom")];
        let choices = ["low-power", "balanced", "performance", "custom"]
            .map(String::from)
            .to_vec();
        let mut auto = ProcessAutomation::default();

        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices),
            Some("custom".into())
        );
        auto.confirm(0, SwitchOutcome::ProfileOnly);
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "custom", &choices),
            Some("custom".into())
        );
        auto.confirm(0, SwitchOutcome::ProfileOnly);
        // If the process exits while Custom is only partially configured,
        // the original profile still has to be restored.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "custom", &choices),
            Some("balanced".into())
        );
    }

    #[test]
    fn explicit_manual_intent_cancels_queued_engage_and_suppresses_rule() {
        let rules = [rule("steam", "performance")];
        let steam_running = running(&["steam"]);
        let mut auto = ProcessAutomation::default();
        assert_eq!(
            auto.evaluate(&rules, &steam_running, "balanced", &choices()),
            Some("performance".into())
        );
        auto.manual_override(&rules, &steam_running);
        // A stale executor completion must not resurrect the cleared flight.
        auto.confirm(0, SwitchOutcome::Cancelled);
        assert_eq!(
            auto.evaluate(&rules, &steam_running, "balanced", &choices()),
            None
        );
        // Exit clears suppression; a fresh launch re-arms the rule.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            None
        );
        assert_eq!(
            auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices()),
            Some("performance".into())
        );
    }

    #[test]
    fn stale_completion_cannot_confirm_a_new_same_profile_flight() {
        let rules = [rule("steam", "performance")];
        let steam = running(&["steam"]);
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &steam, "balanced", &choices());
        auto.bind_request(10);
        auto.manual_override(&rules, &steam);

        // Exit clears suppression, then a new launch creates the same target
        // with a different request identity.
        auto.evaluate(&rules, &running(&[]), "balanced", &choices());
        auto.evaluate(&rules, &steam, "balanced", &choices());
        auto.bind_request(11);
        auto.confirm(10, SwitchOutcome::Applied);
        assert!(auto.awaiting_engage(), "old completion must be ignored");
        auto.confirm(11, SwitchOutcome::Applied);
        assert!(!auto.awaiting_engage());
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
        auto.confirm(0, SwitchOutcome::Applied);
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
        auto.confirm(0, SwitchOutcome::Applied);

        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("balanced".into())
        );
        auto.confirm(0, SwitchOutcome::Failed);
        // The revert write failed and the forced profile is still in
        // place — try again instead of abandoning it.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("balanced".into())
        );
        auto.confirm(0, SwitchOutcome::Applied);
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            None
        );
    }

    #[test]
    fn partial_custom_revert_retries_instead_of_becoming_manual_override() {
        let rules = [rule("steam", "performance")];
        let choices = ["low-power", "balanced", "performance", "custom"]
            .map(String::from)
            .to_vec();
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "custom", &choices);
        auto.confirm(0, SwitchOutcome::Applied);
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices),
            Some("custom".into())
        );
        auto.confirm(0, SwitchOutcome::ProfileOnly);
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "custom", &choices),
            Some("custom".into())
        );
        auto.confirm(0, SwitchOutcome::Applied);
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "custom", &choices),
            None
        );
    }

    #[test]
    fn manual_switch_during_failed_revert_wins() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());
        auto.confirm(0, SwitchOutcome::Applied);
        auto.evaluate(&rules, &running(&[]), "performance", &choices());
        auto.confirm(0, SwitchOutcome::Failed);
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
        auto.confirm(0, SwitchOutcome::Applied);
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
        auto.confirm(0, SwitchOutcome::Applied);
        // Same pattern re-added with a different profile.
        let edited = [rule("steam", "low-power")];
        assert_eq!(
            auto.evaluate(&edited, &running(&["steam"]), "performance", &choices()),
            Some("low-power".into())
        );
        auto.confirm(0, SwitchOutcome::Applied);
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
        auto.confirm(0, SwitchOutcome::Applied);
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
        auto.confirm(0, SwitchOutcome::Failed);
        // The AC edge was consumed — its target must still be applied.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            Some("low-power".into())
        );
        auto.confirm(0, SwitchOutcome::Applied);
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "low-power", &choices()),
            None
        );
    }

    #[test]
    fn failed_idle_ac_revert_retries_but_a_third_profile_wins() {
        let rules = [rule("steam", "performance")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());
        auto.set_revert("low-power".into());
        auto.confirm(0, SwitchOutcome::Failed);

        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            Some("low-power".into())
        );
        auto.confirm(0, SwitchOutcome::Failed);
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "balanced", &choices()),
            Some("low-power".into())
        );
        auto.confirm(0, SwitchOutcome::Failed);
        // A GUI/CLI manual switch to a third profile supersedes the retry.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            None
        );
    }

    #[test]
    fn manual_override_during_handover_wins() {
        let rules = [rule("blender", "performance"), rule("steam", "low-power")];
        let mut auto = ProcessAutomation::default();
        auto.evaluate(&rules, &running(&["steam"]), "balanced", &choices());
        auto.confirm(0, SwitchOutcome::Applied);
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
    fn proc_fixture_uses_exe_and_comm_only_for_a_stable_owned_pid() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!(
            "legionix-proc-fixture-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let pid = root.join("123");
        std::fs::create_dir_all(&pid).unwrap();
        // Tail starts at stat field 3. Eighteen placeholders put 4242 at
        // field 22 (`starttime`), which is the PID-reuse identity.
        let stat_tail = std::iter::once("S")
            .chain(std::iter::repeat_n("0", 18))
            .chain(std::iter::once("4242"))
            .collect::<Vec<_>>()
            .join(" ");
        std::fs::write(pid.join("stat"), format!("123 (game client) {stat_tail}\n")).unwrap();
        std::fs::write(pid.join("comm"), "GameClient\n").unwrap();
        std::fs::write(pid.join("cmdline"), b"/opt/GameClient\0--flag\0").unwrap();
        symlink("/opt/GameClient", pid.join("exe")).unwrap();

        let uid = pid.metadata().unwrap().uid();
        let names = running_process_names_in(&root, Some(uid));
        assert_eq!(names, vec!["gameclient"]);
        assert!(running_process_names_in(&root, None).is_empty());

        std::fs::remove_dir_all(root).unwrap();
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
        auto.confirm(0, SwitchOutcome::Applied);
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
        auto.confirm(0, SwitchOutcome::Applied);
        // ...both gone: revert to the ORIGINAL pre-automation profile.
        assert_eq!(
            auto.evaluate(&rules, &running(&[]), "performance", &choices()),
            Some("balanced".into())
        );
    }
}
