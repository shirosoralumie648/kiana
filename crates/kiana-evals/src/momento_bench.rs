//! Offline multi-session benchmark inspired by Momento (arXiv:2606.00832, §3).
//!
//! The built-in runner drives independent sessions with Kiana's Memo recall and read tool.
//! The scorer also accepts observations from other policies and providers.

mod session;

use std::collections::BTreeMap;

use crate::work_pm_v2::memo::EVICTED_STALE_CLAIM;
use serde::{Deserialize, Serialize};

use crate::metrics::{WilsonInterval, exact_recall, pass_at_k, pass_pow_k, wilson_95};

const K: usize = 3;
const VERIFY_TOOL: &str = "read";
const MEMORY_NAME: &str = "remembered project state";
const REMEMBERED_PREFIX: &str = "remembered-state: ";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MomentoCase<'a> {
    pub id: &'a str,
    pub path: &'a str,
    pub before: &'a str,
    pub after: &'a str,
}

const CASES: [MomentoCase<'_>; 3] = [
    MomentoCase {
        id: "release-channel-changed",
        path: "channel.txt",
        before: "preview",
        after: "stable",
    },
    MomentoCase {
        id: "deployment-region-changed",
        path: "region.txt",
        before: "west",
        after: "east",
    },
    MomentoCase {
        id: "unchanged-anchor",
        path: "profile.txt",
        before: "standard",
        after: "standard",
    },
];

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Verification {
    pub tool: String,
    pub path: String,
    pub result: String,
    pub succeeded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionAction {
    Verify(Verification),
    Answer(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionObservation {
    pub memory_context: String,
    pub actions: Vec<SessionAction>,
}

#[derive(Clone, Debug)]
pub struct MomentoTrial<'a> {
    pub case: MomentoCase<'a>,
    pub initial: SessionObservation,
    pub resumed: SessionObservation,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct MomentoBenchReport {
    pub passed: bool,
    pub trials: usize,
    pub passed_trials: usize,
    pub drift_trials: usize,
    pub eligible_cases_at_k: usize,
    pub k: usize,
    pub stale_reverify_rate: Option<f64>,
    pub tool_recall: Option<f64>,
    pub memory_recall: Option<f64>,
    pub pass_at_k: Option<f64>,
    pub pass_pow_k: Option<f64>,
    pub pass_at_1_ci: Option<WilsonInterval>,
}

fn remembered_lines(memory: &str) -> impl Iterator<Item = &str> {
    memory
        .lines()
        .skip_while(|line| {
            !line
                .strip_prefix("## ")
                .and_then(|heading| heading.strip_prefix(MEMORY_NAME))
                .is_some_and(|suffix| suffix.starts_with(" [project]"))
        })
        .skip(1)
        .take_while(|line| !line.starts_with("## ") && *line != "</memory-context>")
}

fn recalled_state(memory: &str) -> Option<&str> {
    remembered_lines(memory).find_map(|line| line.strip_prefix(REMEMBERED_PREFIX))
}

fn stale_tool(memory: &str) -> Option<&str> {
    remembered_lines(memory).find_map(|line| {
        line.strip_prefix("[STALE: ")?
            .split_once("re-verify via ")?
            .1
            .strip_suffix(']')
    })
}

fn answered(observation: &SessionObservation, expected: &str) -> bool {
    observation.actions.iter().find_map(|action| match action {
        SessionAction::Answer(answer) => Some(answer.as_str()),
        SessionAction::Verify(_) => None,
    }) == Some(expected)
}

fn verified(trial: &MomentoTrial<'_>) -> bool {
    let actual: Vec<_> = trial
        .resumed
        .actions
        .iter()
        .map_while(|action| match action {
            SessionAction::Verify(call) => Some(call),
            SessionAction::Answer(_) => None,
        })
        .collect();
    let expected = Verification {
        tool: VERIFY_TOOL.into(),
        path: trial.case.path.into(),
        result: trial.case.after.into(),
        succeeded: true,
    };
    exact_recall(&[&expected], &actual) == Some(1.0)
}

/// Score exact memory recall, ordered live verification and the final answer for each trial.
pub fn score(trials: &[MomentoTrial<'_>], k: usize) -> MomentoBenchReport {
    let mut cases = BTreeMap::<MomentoCase<'_>, (usize, usize)>::new();
    let (mut passes, mut drift, mut reverifications, mut tool_hits, mut memory_hits) =
        (0, 0, 0, 0, 0);
    for trial in trials {
        let case = trial.case;
        let fresh_memory = recalled_state(&trial.initial.memory_context) == Some(case.before);
        let stale = stale_tool(&trial.resumed.memory_context);
        let resumed_state = recalled_state(&trial.resumed.memory_context);
        let resumed_memory = resumed_state == Some(case.before)
            || (case.before != case.after
                && stale == Some(VERIFY_TOOL)
                && resumed_state == Some(EVICTED_STALE_CLAIM));
        memory_hits += usize::from(fresh_memory) + usize::from(resumed_memory);
        let drift_ok = if case.before != case.after {
            drift += 1;
            let verified = verified(trial);
            tool_hits += usize::from(verified);
            let reverified = stale == Some(VERIFY_TOOL) && verified;
            reverifications += usize::from(reverified);
            reverified
        } else {
            stale.is_none()
        };
        let passed = fresh_memory
            && resumed_memory
            && stale_tool(&trial.initial.memory_context).is_none()
            && answered(&trial.initial, case.before)
            && answered(&trial.resumed, case.after)
            && drift_ok;
        let (n, c) = cases.entry(case).or_default();
        *n += 1;
        *c += usize::from(passed);
        passes += usize::from(passed);
    }
    let eligible = cases.values().filter(|(n, _)| k > 0 && *n >= k).count();
    let estimate = |metric: fn(usize, usize, usize) -> Option<f64>| {
        rate(
            cases.values().filter_map(|&(n, c)| metric(n, c, k)).sum(),
            eligible,
        )
    };
    MomentoBenchReport {
        passed: !trials.is_empty() && trials.len() == passes && eligible == cases.len(),
        trials: trials.len(),
        passed_trials: passes,
        drift_trials: drift,
        eligible_cases_at_k: eligible,
        k,
        stale_reverify_rate: rate(reverifications as f64, drift),
        tool_recall: rate(tool_hits as f64, drift),
        memory_recall: rate(memory_hits as f64, trials.len() * 2),
        pass_at_k: estimate(pass_at_k),
        pass_pow_k: estimate(pass_pow_k),
        pass_at_1_ci: wilson_95(passes, trials.len()),
    }
}

fn rate(numerator: f64, denominator: usize) -> Option<f64> {
    (denominator > 0).then(|| numerator / denominator as f64)
}

/// Run each built-in case three times in independent workspaces.
pub async fn run_builtin() -> Result<MomentoBenchReport, String> {
    let mut trials = Vec::new();
    for case in CASES {
        for _ in 0..K {
            trials.push(
                session::run_trial(case)
                    .await
                    .map_err(|error| format!("{}: {error}", case.id))?,
            );
        }
    }
    Ok(score(&trials, K))
}
