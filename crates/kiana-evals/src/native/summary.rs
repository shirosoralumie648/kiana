use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::metrics::{WilsonInterval, pass_at_k, pass_pow_k, wilson_95};

use super::{NativeSuiteResults, NativeSummary, TrialResult, TrialStatus};

/// Statistical coverage for one native task.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeTaskMetrics {
    /// Number of trials that produced a score.
    pub scored_trials: usize,
    /// Number of successful trials.
    pub passed_trials: usize,
    /// Unbiased probability of at least one success in k attempts.
    pub pass_at_k: Option<f64>,
    /// Unbiased probability of success across all k attempts.
    pub pass_pow_k: Option<f64>,
    /// Wilson 95% interval for the per-trial pass rate.
    pub pass_at_1_ci: Option<WilsonInterval>,
}

impl NativeSuiteResults {
    /// Recalculate statistics from persisted trial records.
    pub fn recompute_summary(&mut self) {
        let k = self.trials as usize;
        let mut coverage: BTreeMap<String, NativeTaskMetrics> = BTreeMap::new();
        let mut infra_errors = 0usize;
        let mut scored_trials = 0usize;
        let mut passed_trials = 0usize;
        let mut assistant_turns = 0u64;
        let mut malformed = 0u64;
        let mut total_cost = 0.0;
        let mut cost_unknown = false;
        for record in self
            .records
            .iter()
            .filter(|trial| trial.trial <= self.trials)
        {
            let task = coverage.entry(record.task.clone()).or_default();
            if trial_is_scored(record) {
                let passed = record.status == TrialStatus::Passed && record.pass;
                task.scored_trials += 1;
                task.passed_trials += usize::from(passed);
                scored_trials += 1;
                passed_trials += usize::from(passed);
            }
            if matches!(record.status, TrialStatus::Error | TrialStatus::InfraError) {
                infra_errors += 1;
            }
            if record.status == TrialStatus::Running {
                continue;
            }
            assistant_turns += record
                .attempts
                .iter()
                .map(|attempt| u64::from(attempt.assistant_turns))
                .sum::<u64>();
            malformed += u64::from(record.malformed);
            total_cost += record.cost;
            cost_unknown |= record.cost_unknown;
        }
        for stats in coverage.values_mut() {
            let n = stats.scored_trials;
            let c = stats.passed_trials;
            stats.pass_at_k = pass_at_k(n, c, k);
            stats.pass_pow_k = pass_pow_k(n, c, k);
            stats.pass_at_1_ci = wilson_95(c, n);
        }
        let eligible_tasks_at_k = coverage
            .values()
            .filter(|task| task.pass_at_k.is_some())
            .count();
        let average = |metric: fn(&NativeTaskMetrics) -> Option<f64>| {
            (eligible_tasks_at_k > 0).then(|| {
                coverage.values().filter_map(metric).sum::<f64>() / eligible_tasks_at_k as f64
            })
        };
        let planned_tasks = self.summary.planned_tasks;
        let expected_tasks = planned_tasks.max(coverage.len());
        self.summary = NativeSummary {
            tasks: coverage.len(),
            planned_tasks,
            trials: self.trials,
            pass_at_1: passed_trials as f64 / scored_trials.max(1) as f64,
            pass_at_k: average(|task| task.pass_at_k).unwrap_or(0.0),
            pass_pow_k: average(|task| task.pass_pow_k),
            pass_at_1_ci: wilson_95(passed_trials, scored_trials),
            k: self.trials,
            eligible_tasks_at_k,
            scored_trials,
            infra_errors,
            total_model_calls: self.summary.total_model_calls.max(self.model_calls),
            well_formed_percent: if assistant_turns == 0 {
                100.0
            } else {
                assistant_turns.saturating_sub(malformed) as f64 / assistant_turns as f64 * 100.0
            },
            total_cost,
            cost_unknown,
            all_passed: expected_tasks > 0
                && eligible_tasks_at_k == expected_tasks
                && coverage.values().all(|task| task.passed_trials > 0),
            per_task: coverage,
        };
    }
}

fn trial_is_scored(record: &TrialResult) -> bool {
    matches!(
        record.status,
        TrialStatus::Passed
            | TrialStatus::Failed
            | TrialStatus::LoopDetected
            | TrialStatus::Tampered
    )
}
