//! Poison marker: a step that has failed in the same phase on two different
//! boots is assumed to be a crash-loop cause and is skipped for this boot.
//!
//! Rule (Phase 2 brief): "same phase failing at same step twice across boots ->
//! journal `skipped: repeated failure` and skip that step this boot."
//!
//! The evidence is the journal: a `step_result` with a non-zero exit_code names
//! (phase, step) and carries the boot_id of the boot it failed on. If we see the
//! same (phase, step) failing on two distinct boot_ids, it is poisoned.

use std::collections::BTreeMap;

use crate::journal::Entry;

/// A step that has been marked poisoned for the current boot.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Poisoned {
    pub phase: String,
    pub step: String,
}

/// Return the (phase, step) pairs that have failed on at least two distinct
/// boots, from the journal entries.
pub fn poisoned_steps(entries: &[Entry]) -> Vec<Poisoned> {
    // (phase, step) -> set of boot_ids it failed on
    let mut fails: BTreeMap<(String, String), std::collections::BTreeSet<u64>> = BTreeMap::new();
    for e in entries {
        if e.event == crate::journal::Event::StepResult {
            if e.exit_code != Some(0) {
                if let (Some(phase), Some(step)) = (&e.phase, &e.step) {
                    fails.entry((phase.clone(), step.clone())).or_default().insert(e.boot_id);
                }
            }
        }
    }
    fails
        .into_iter()
        .filter(|(_, boots)| boots.len() >= 2)
        .map(|((phase, step), _)| Poisoned { phase, step })
        .collect()
}

/// Whether a given (phase, step) is poisoned.
pub fn is_poisoned(entries: &[Entry], phase: &str, step: &str) -> bool {
    poisoned_steps(entries)
        .iter()
        .any(|p| p.phase == phase && p.step == step)
}

/// The step name the runner records for a phase's topgrade invocation. Used so
/// the journal's `step_result` for a phase is deterministic.
pub fn phase_step_name(phase: &str) -> String {
    format!("topgrade-{phase}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{Entry, Event};

    fn fail(run: &str, boot: u64, phase: &str, step: &str) -> Entry {
        Entry::new(run, boot, Event::StepResult).phase(crate::phases::Phase::parse(phase).unwrap()).step(step).exit_code(1)
    }

    #[test]
    fn one_boot_failure_is_not_poisoned() {
        let entries = vec![fail("r1", 10, "per_user", "topgrade-per_user")];
        assert!(poisoned_steps(&entries).is_empty());
    }

    #[test]
    fn same_phase_step_failing_on_two_boots_is_poisoned() {
        let entries = vec![
            fail("r1", 10, "per_user", "topgrade-per_user"),
            fail("r2", 20, "per_user", "topgrade-per_user"),
        ];
        let p = poisoned_steps(&entries);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].phase, "per_user");
        assert!(is_poisoned(&entries, "per_user", "topgrade-per_user"));
    }

    #[test]
    fn different_steps_are_not_merged() {
        let entries = vec![
            fail("r1", 10, "per_user", "topgrade-per_user"),
            fail("r2", 20, "privileged", "topgrade-per_user"),
        ];
        assert!(poisoned_steps(&entries).is_empty());
    }
}
