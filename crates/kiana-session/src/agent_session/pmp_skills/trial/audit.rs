//! Durable, independently replayable pair outcomes. The audit contains
//! host receipts and digests only. Neither response text nor credentials
//! are needed to reproduce a score. A digest is not a user signature.
use super::*;
use crate::work_d0::{canonical_json_digest, verification::VerificationOutcome};
use crate::work_d3::types::VerificationReceipt;
use std::collections::BTreeMap;
use store::Journal;

const INVALID: &str = "技能复测记录不完整或与原验证凭证不符。";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub id: u64,
    pub revision: String,
    pub rule: String,
    pub binding: Binding,
    pub baseline: String,
    pub candidate: String,
    pub harness: String,
    pub cases: Vec<(String, String)>,
    pub effort: String,
    pub activated: Vec<(u64, String)>,
}

impl Manifest {
    pub(super) fn new(v: &Version, plan: &Plan, effort: String) -> Self {
        Self {
            id: v.id,
            revision: v.revision(),
            rule: digest(&json!(v.rule())),
            binding: v.binding.clone(),
            baseline: digest(&json!(plan.baseline)),
            candidate: digest(&json!(plan.revised)),
            harness: digest(&json!([
                include_str!("frozen.rs"),
                OUTPUT_FORMAT,
                MAX_TOKENS
            ])),
            cases: plan
                .tasks
                .iter()
                .map(|case| {
                    (
                        case.id.clone(),
                        digest(&json!([case.prompt, case.expected])),
                    )
                })
                .collect(),
            effort,
            activated: plan.activated.clone(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckedPair {
    pub task: String,
    pub baseline: VerificationReceipt,
    pub candidate: VerificationReceipt,
    pub tokens: [u64; 2],
    pub billed: [Option<f64>; 2],
    #[serde(default)]
    pub deviations: [Option<String>; 2],
}

impl CheckedPair {
    pub(super) fn result(&self) -> Result<board::PairResult, String> {
        Ok(board::PairResult {
            task: self.task.clone(),
            baseline: outcome(&self.baseline)?,
            candidate: outcome(&self.candidate)?,
            receipt: format!(
                "{} · {} / {}",
                self.task, self.baseline.id, self.candidate.id
            ),
        })
    }
}

fn outcome(r: &VerificationReceipt) -> Result<bool, String> {
    // Same identity as IndependentHostVerifier::issue. No verifier or plan
    // execution on replay. Authenticated provenance was checked at admission.
    let key = canonical_json_digest(
        &json!({"request":r.request,"suiteRan":r.suite_ran,"outcome":r.outcome,"evidence":r.evidence}),
    );
    if r.id.to_string() != format!("verification:{key}") {
        return Err(INVALID.into());
    }
    match r.outcome {
        VerificationOutcome::Passed { .. } => Ok(true),
        VerificationOutcome::Failed { .. } => Ok(false),
        _ => Err(INVALID.into()),
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
enum Event {
    Start { spec: Box<Manifest> },
    Pair { value: Box<CheckedPair> },
    Finish { fixed: usize, broken: usize },
    Stop { reason: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: u8,
    attempt: String,
    sequence: usize,
    previous: Option<String>,
    at: i64,
    event: Event,
}

pub(super) struct Attempt {
    journal: Journal,
    sequence: usize,
    previous: Option<String>,
}

impl Attempt {
    pub(super) fn start(repo: &Repository, spec: Manifest) -> Result<Self, String> {
        let mut result = Self {
            journal: repo.begin_journal()?,
            sequence: 0,
            previous: None,
        };
        result.push(Event::Start {
            spec: Box::new(spec),
        })?;
        Ok(result)
    }
    fn push(&mut self, event: Event) -> Result<(), String> {
        let value = json!(Record {
            schema: 1,
            attempt: self.journal.id.clone(),
            sequence: self.sequence,
            previous: self.previous.clone(),
            at: now_ms(),
            event
        });
        self.journal.append(self.sequence, &value)?;
        self.previous = Some(digest(&value));
        self.sequence += 1;
        Ok(())
    }
    pub(super) fn pair(&mut self, value: CheckedPair) -> Result<(), String> {
        self.push(Event::Pair {
            value: Box::new(value),
        })
    }
    pub(super) fn stop(mut self, reason: &'static str) -> Result<(), String> {
        self.push(Event::Stop {
            reason: reason.into(),
        })
    }
    pub(super) fn finish(mut self, score: &Score) -> Result<Vec<String>, String> {
        let replay = Replay::read(&self.journal)?;
        if replay.score != *score
            || replay.spec.cases.len() != score.tasks
            || replay.status.is_some()
        {
            self.push(Event::Stop {
                reason: "配对结果与计分不一致".into(),
            })?;
            return Err(INVALID.into());
        }
        self.push(Event::Finish {
            fixed: score.fixed,
            broken: score.broken,
        })?;
        Ok(replay.results)
    }
}

struct Replay {
    spec: Manifest,
    score: Score,
    at: i64,
    id: String,
    status: Option<String>,
    results: Vec<String>,
    tokens: u64,
    billed: Option<f64>,
}
impl Replay {
    fn read(journal: &Journal) -> Result<Self, String> {
        let mut value: Option<Self> = None;
        let mut prev = None;
        for (index, raw) in journal.records()?.into_iter().enumerate() {
            let hash = digest(&raw);
            let record: Record = serde_json::from_value(raw).map_err(|_| INVALID)?;
            if record.schema != 1
                || record.attempt != journal.id
                || record.sequence != index
                || record.previous != prev
            {
                return Err(INVALID.into());
            }
            prev = Some(hash);
            if let Some(current) = &mut value {
                current.apply(record.event)?;
            } else if let Event::Start { spec } = record.event {
                let tasks = spec
                    .cases
                    .iter()
                    .map(|(id, _)| id)
                    .collect::<std::collections::BTreeSet<_>>();
                if tasks.is_empty() || tasks.len() != spec.cases.len() {
                    return Err(INVALID.into());
                }
                let score = Score {
                    fixed: 0,
                    broken: 0,
                    tasks: 0,
                    revision: spec.revision.clone(),
                    receipts: vec![],
                    pairs: vec![],
                };
                value = Some(Self {
                    spec: *spec,
                    score,
                    at: record.at,
                    id: record.attempt,
                    status: None,
                    results: vec![],
                    tokens: 0,
                    billed: Some(0.0),
                });
            } else {
                return Err(INVALID.into());
            }
        }
        value.ok_or_else(|| INVALID.into())
    }
    fn apply(&mut self, event: Event) -> Result<(), String> {
        if self.status.is_some() {
            return Err(INVALID.into());
        }
        match event {
            Event::Pair { value: p } => {
                if self.spec.cases.get(self.score.tasks).map(|c| &c.0) != Some(&p.task)
                    || p.baseline.id == p.candidate.id
                {
                    return Err(INVALID.into());
                }
                let pair = p.result()?;
                let (a, b) = (pair.baseline, pair.candidate);
                self.score.fixed += usize::from(!a && b);
                self.score.broken += usize::from(a && !b);
                self.score.tasks += 1;
                let key = format!("{} · {} / {}", p.task, p.baseline.id, p.candidate.id);
                let label = |ok, i: usize| {
                    if ok {
                        "通过".to_owned()
                    } else {
                        p.deviations[i].clone().unwrap_or_else(|| "未通过".into())
                    }
                };
                self.results
                    .push(format!("{} → {} · {key}", label(a, 0), label(b, 1)));
                self.score.receipts.push(key);
                self.score.pairs.push(pair);
                for n in p.tokens {
                    self.tokens = self.tokens.saturating_add(n);
                }
                for cost in p.billed {
                    self.billed = self.billed.zip(cost).map(|(total, charge)| total + charge);
                }
            }
            Event::Stop { reason } => self.status = Some(format!("停止 · {reason}")),
            Event::Finish { fixed, broken }
                if self.score.tasks == self.spec.cases.len()
                    && (fixed, broken) == (self.score.fixed, self.score.broken) =>
            {
                self.status = Some("验算一致".into());
            }
            _ => return Err(INVALID.into()),
        }
        Ok(())
    }
}

/// A historic, interrupted or corrupted attempt must not be used to choose
/// required cases retrospectively. This is checked while the board is locked.
pub(in crate::agent_session::pmp_skills) fn attempted(
    repo: &Repository,
    id: u64,
) -> Result<bool, String> {
    for journal in repo.journals()? {
        let replay =
            Replay::read(&journal).map_err(|_| "评测记录损坏，无法确认选题发生在评测前。")?;
        if replay.spec.id == id {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(in crate::agent_session::pmp_skills) fn report(
    repo: &Repository,
    filter: Option<u64>,
) -> Result<String, String> {
    let mut attempts = vec![];
    let mut families = BTreeMap::new();
    let mut errors = vec![];
    for journal in repo.journals()? {
        match Replay::read(&journal) {
            Ok(row) => {
                *families.entry(row.spec.rule.clone()).or_insert(0usize) += 1;
                if filter.is_none_or(|v| v == row.spec.id) {
                    attempts.push(row);
                }
            }
            Err(_) => errors.push(format!("{} · 缺失或损坏，不能重算", journal.id)),
        }
    }
    attempts.sort_by_key(|r| (r.at, r.id.clone()));
    let mut lines = vec![format!(
        "技能复测 · {} 次 · 按配对凭证重算，不改变批准状态",
        attempts.len()
    )];
    for trial in attempts {
        let s = &trial.spec;
        let score = &trial.score;
        let mode = if s.activated.is_empty() {
            "单条"
        } else {
            "组合"
        };
        lines.push(format!(
            "v{} · {mode} · {} · {} · {} · 同规则累计 {} 次",
            s.id,
            trial.at,
            trial.id,
            trial
                .status
                .as_deref()
                .unwrap_or("未结束，可能正在运行或已中断"),
            families[&s.rule]
        ));
        lines.push(format!(
            "版本 {} · 规则 {} · 基线 {} · 对照 {}\n{} · 思考 {} · 验证器 {} · 题集 {}",
            s.revision,
            s.rule,
            s.baseline,
            s.candidate,
            s.binding.label(),
            s.effort,
            s.harness,
            digest(&json!(s.cases))
        ));
        if !s.activated.is_empty() {
            lines.push(format!(
                "比较前生效的版本 {}",
                kiana_json::stringify_native(&json!(s.activated))
            ));
        }
        lines.push(format!(
            "已核验 {}/{} 对 · 修好 {} · 退化 {} · 已配对 {} token · 账单 {}",
            score.tasks,
            s.cases.len(),
            score.fixed,
            score.broken,
            trial.tokens,
            trial
                .billed
                .filter(|_| score.tasks > 0)
                .map_or_else(|| "未知".into(), |n| format!("USD {n:.6}"))
        ));
        lines.extend(trial.results);
    }
    lines.extend(errors);
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests;
