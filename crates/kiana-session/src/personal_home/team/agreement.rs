//! Opt-in agreement on a shared material revision at a text join.
//!
//! A step can declare `[team-agree] {"steps":["a","b"],"object":"...",
//! "scope":"..."}`. The join stays queued until every declared direct
//! upstream delivered a verifiable observation for that object and scope and
//! all those observations name the same material version. The owner can send
//! the lagging branch back or explicitly continue after comparing both
//! versions; both choices are recorded in the run.
use super::evidence::{Input, ObservationCheck, ObservedClaim, Stance};
use super::*;
use std::cmp::Ordering;

const AGREE: &str = "[team-agree]";
const MAX_BLOCKS: usize = 128;

mod commands;
pub(super) use commands::local;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Agree {
    steps: Vec<String>,
    object: String,
    scope: String,
}

fn declarations(step: &Step) -> Result<Vec<Agree>> {
    step.instruction
        .lines()
        .filter_map(|line| line.trim().strip_prefix(AGREE))
        .map(|body| {
            serde_json::from_str(body.trim())
                .map_err(|_| format!("步骤 {} 的 {AGREE} 声明格式无效。", step.id))
        })
        .collect()
}

pub(super) fn validate(flow: &Flow) -> Result<()> {
    for step in &flow.steps {
        let mut seen = BTreeSet::new();
        for agree in declarations(step)? {
            ensure(
                step.project.is_empty()
                    && !agree.steps.is_empty()
                    && agree.steps.iter().collect::<BTreeSet<_>>().len() == agree.steps.len()
                    && agree.steps.iter().all(|id| step.after.contains(id))
                    && label(&agree.object, 192)
                    && label(&agree.scope, 192)
                    && seen.insert((agree.object.clone(), agree.scope.clone())),
                "共同资料条件须由文字步骤声明，指向不重复的直接上游，并包含有效的对象、范围和唯一条件。",
            )?;
        }
    }
    Ok(())
}

pub(super) fn validate_ledger(run: &Run) -> Result<()> {
    ensure(
        run.agreement.waivers.len() <= 256
            && run.agreement.counted_blocks.len() <= MAX_BLOCKS
            && run.agreement.waivers.iter().all(|waiver| {
                label(&waiver.step, 96)
                    && label(&waiver.object, 192)
                    && label(&waiver.scope, 192)
                    && !waiver.steps.is_empty()
                    && waiver.steps.iter().all(|step| label(step, 96))
                    && waiver
                        .versions
                        .iter()
                        .all(|v| label(&v.step, 96) && label(&v.version, 192))
                    && label(&waiver.operator, 96)
            }),
        "共同资料记录无效。",
    )
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Ledger {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) waivers: Vec<Waiver>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) counted_blocks: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) saved_compositions: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) false_blocks: u64,
}

impl Ledger {
    pub(super) fn is_empty(&self) -> bool {
        self.waivers.is_empty()
            && self.counted_blocks.is_empty()
            && self.saved_compositions == 0
            && self.false_blocks == 0
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Waiver {
    pub(super) step: String,
    pub(super) object: String,
    pub(super) scope: String,
    pub(super) steps: Vec<String>,
    pub(super) versions: Vec<VersionChoice>,
    pub(super) operator: String,
    pub(super) at: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct VersionChoice {
    pub(super) step: String,
    pub(super) version: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum State {
    Agreed,
    Waived,
    Pending,
    Mismatch,
    None,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingView {
    step: String,
    reason: &'static str,
    observations: Vec<Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckView {
    object: String,
    scope: String,
    steps: Vec<String>,
    state: State,
    ready: bool,
    sources: Vec<Value>,
    pending: Vec<PendingView>,
    versions: Vec<VersionChoice>,
    value_conflicts: Vec<[String; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    waiver: Option<Waiver>,
}

struct Resolved {
    step: String,
    input: Input,
    raw_id: String,
    version: String,
    value: String,
    stance: Stance,
    claim: ObservedClaim,
}

impl Resolved {
    fn row(&self) -> Value {
        let mut row = json!(&self.claim);
        if let Some(object) = row.as_object_mut() {
            object.insert("step".into(), json!(&self.step));
            object.insert("input".into(), json!(&self.input.id));
            object.insert("observationId".into(), json!(&self.raw_id));
            object.insert("inputVersion".into(), json!(self.input.version));
            object.insert("sentBytes".into(), json!(self.input.sent_bytes));
            object.insert("totalBytes".into(), json!(self.input.total_bytes));
        }
        row
    }
}

fn pending_observations(checks: &[ObservationCheck], fallback: &'static str) -> Vec<Value> {
    checks
        .iter()
        .map(|check| {
            json!({
                "observationId": &check.raw_id,
                "object": &check.object,
                "version": &check.version,
                "scope": &check.scope,
                "value": &check.value,
                "reason": check.reason.unwrap_or(fallback),
            })
        })
        .collect()
}

fn value_conflicts(sources: &[Resolved]) -> Vec<[String; 2]> {
    let mut pairs = Vec::new();
    for (index, left) in sources.iter().enumerate() {
        for right in &sources[index + 1..] {
            if left.version == right.version
                && (left.value != right.value || left.stance != right.stance)
            {
                pairs.push([left.claim.id.clone(), right.claim.id.clone()]);
                if pairs.len() == 32 {
                    return pairs;
                }
            }
        }
    }
    pairs
}

fn version_summary(versions: &[VersionChoice]) -> String {
    versions
        .iter()
        .map(|v| format!("{}={}", v.step, v.version))
        .collect::<Vec<_>>()
        .join("、")
}

fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut an = String::new();
                while let Some(&c) = ai.peek() {
                    if !c.is_ascii_digit() {
                        break;
                    }
                    an.push(c);
                    let _ = ai.next();
                }
                let mut bn = String::new();
                while let Some(&c) = bi.peek() {
                    if !c.is_ascii_digit() {
                        break;
                    }
                    bn.push(c);
                    let _ = bi.next();
                }
                let at = an.trim_start_matches('0');
                let bt = bn.trim_start_matches('0');
                let ord = at
                    .len()
                    .cmp(&bt.len())
                    .then_with(|| at.cmp(bt))
                    .then_with(|| an.len().cmp(&bn.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let _ = ai.next();
                let _ = bi.next();
                if x != y {
                    return x.cmp(&y);
                }
            }
        }
    }
}

impl Run {
    fn agreement_check(
        &self,
        i: usize,
        agree: &Agree,
        handoff: Option<&evidence::HandoffEvidence>,
    ) -> Result<CheckView> {
        let mut sources = Vec::new();
        let mut pending = Vec::new();
        let mut version_set = BTreeSet::new();
        if let Some(handoff) = handoff {
            for upstream in &agree.steps {
                let Some(input) = handoff.sent.iter().find(|input| input.id == *upstream) else {
                    pending.push(PendingView {
                        step: upstream.clone(),
                        reason: "missingDelivery",
                        observations: Vec::new(),
                    });
                    continue;
                };
                let checks = self.inspect_observations(input)?;
                let mut matching = Vec::new();
                let mut other_scope = Vec::new();
                for check in checks {
                    if check.object == agree.object && check.scope == agree.scope {
                        matching.push(check);
                    } else if check.object == agree.object {
                        other_scope.push(check);
                    }
                }
                if matching.is_empty() {
                    pending.push(PendingView {
                        step: upstream.clone(),
                        reason: if other_scope.is_empty() {
                            "missingObservation"
                        } else {
                            "differentScope"
                        },
                        observations: pending_observations(&other_scope, "differentScope"),
                    });
                    continue;
                }
                let rejected: Vec<ObservationCheck> = matching
                    .iter()
                    .filter(|check| check.accepted.is_none())
                    .cloned()
                    .collect();
                if !rejected.is_empty() {
                    pending.push(PendingView {
                        step: upstream.clone(),
                        reason: rejected[0].reason.unwrap_or("unverifiableSource"),
                        observations: pending_observations(&rejected, "unverifiableSource"),
                    });
                }
                for check in matching {
                    if let Some(claim) = check.accepted {
                        version_set.insert((upstream.clone(), check.version.clone()));
                        sources.push(Resolved {
                            step: upstream.clone(),
                            input: input.clone(),
                            raw_id: check.raw_id,
                            version: check.version,
                            value: check.value,
                            stance: check.stance,
                            claim,
                        });
                    }
                }
            }
        } else {
            for upstream in &agree.steps {
                pending.push(PendingView {
                    step: upstream.clone(),
                    reason: "awaitingUpstream",
                    observations: Vec::new(),
                });
            }
        }
        let versions: Vec<VersionChoice> = version_set
            .into_iter()
            .map(|(step, version)| VersionChoice { step, version })
            .collect();
        let distinct: BTreeSet<&str> = versions.iter().map(|v| v.version.as_str()).collect();
        let mut state = if distinct.len() > 1 {
            State::Mismatch
        } else if !pending.is_empty() || sources.is_empty() {
            State::Pending
        } else {
            State::Agreed
        };
        let mut waiver = None;
        if state == State::Mismatch && pending.is_empty() {
            let step_id = &self.flow.steps[i].id;
            if let Some(found) = self.agreement.waivers.iter().rev().find(|waiver| {
                waiver.step == *step_id
                    && waiver.object == agree.object
                    && waiver.scope == agree.scope
                    && waiver.steps == agree.steps
                    && waiver.versions == versions
            }) {
                state = State::Waived;
                waiver = Some(found.clone());
            }
        }
        let conflicts = value_conflicts(&sources);
        Ok(CheckView {
            object: agree.object.clone(),
            scope: agree.scope.clone(),
            steps: agree.steps.clone(),
            state,
            ready: matches!(state, State::Agreed | State::Waived),
            sources: sources.iter().map(Resolved::row).collect(),
            pending,
            versions,
            value_conflicts: conflicts,
            waiver,
        })
    }

    fn agreement_checks(&self, i: usize) -> Result<Vec<CheckView>> {
        let step = &self.flow.steps[i];
        let agrees = declarations(step)?;
        if agrees.is_empty() {
            return Ok(Vec::new());
        }
        let upstreams_ready = step.after.iter().all(|id| {
            self.index(id)
                .ok()
                .and_then(|k| self.stages[k].output())
                .is_some()
        });
        let handoff = if upstreams_ready {
            Some(self.evidence_inputs(i)?.1)
        } else {
            None
        };
        agrees
            .iter()
            .map(|agree| self.agreement_check(i, agree, handoff.as_ref()))
            .collect()
    }

    pub(super) fn agreement_ready(&self, i: usize) -> bool {
        self.agreement_checks(i)
            .is_ok_and(|checks| checks.iter().all(|check| check.ready))
    }

    fn agreement_stats(&self) -> Value {
        json!({
            "savedCompositions": self.agreement.saved_compositions,
            "falseBlocks": self.agreement.false_blocks,
            "waivers": &self.agreement.waivers,
            "blocked": &self.agreement.counted_blocks,
        })
    }

    pub(super) fn agreement_view(&self, i: usize) -> Result<Value> {
        let checks = self.agreement_checks(i)?;
        let state = if checks.is_empty() {
            State::None
        } else if checks.iter().any(|check| check.state == State::Mismatch) {
            State::Mismatch
        } else if checks.iter().any(|check| check.state == State::Pending) {
            State::Pending
        } else if checks.iter().any(|check| check.state == State::Waived) {
            State::Waived
        } else {
            State::Agreed
        };
        Ok(json!({
            "step": &self.flow.steps[i].id,
            "state": state,
            "ready": checks.iter().all(|check| check.ready),
            "checks": checks,
            "stats": self.agreement_stats(),
        }))
    }

    pub(super) fn note_agreement_block(&mut self, i: usize) {
        let Some(stage) = self.stages.get(i) else {
            return;
        };
        if stage.phase != Phase::Queued {
            return;
        }
        let all_done = self.flow.steps[i].after.iter().all(|id| {
            self.index(id)
                .ok()
                .is_some_and(|k| self.stages[k].phase == Phase::Done)
        });
        if !all_done {
            return;
        }
        let Ok(checks) = self.agreement_checks(i) else {
            return;
        };
        let step_id = self.flow.steps[i].id.clone();
        for check in &checks {
            if check.state != State::Mismatch {
                continue;
            }
            let signature = format!(
                "{step_id}|{}|{}|{}",
                check.object,
                check.scope,
                version_summary(&check.versions)
            );
            if self
                .agreement
                .counted_blocks
                .iter()
                .any(|recorded| recorded == &signature)
            {
                continue;
            }
            if self.agreement.counted_blocks.len() == MAX_BLOCKS {
                self.agreement.counted_blocks.remove(0);
            }
            self.agreement.counted_blocks.push(signature);
            self.agreement.saved_compositions = self.agreement.saved_compositions.saturating_add(1);
            self.log(i, "共同资料版本不符，已拦下合稿");
        }
    }

    pub(super) fn note_downstream_agreement_blocks(&mut self, i: usize) {
        let Some(step) = self.flow.steps.get(i) else {
            return;
        };
        let id = step.id.clone();
        let downstream: Vec<usize> = self
            .flow
            .steps
            .iter()
            .enumerate()
            .filter(|(_, next)| next.after.contains(&id))
            .map(|(k, _)| k)
            .collect();
        for j in downstream {
            self.note_agreement_block(j);
        }
    }

    pub(super) fn waive_agreement(
        &mut self,
        step: &str,
        object: &str,
        scope: &str,
        operator: &str,
    ) -> Result<()> {
        let i = self.index(step)?;
        let operator = operator.trim();
        let operator = if operator.is_empty() {
            "用户"
        } else {
            operator
        };
        ensure(label(operator, 96), "请填写有效的操作者。")?;
        let checks = self.agreement_checks(i)?;
        let candidates: Vec<&CheckView> = checks
            .iter()
            .filter(|check| {
                (check.state == State::Mismatch || check.state == State::Waived)
                    && (object.is_empty() || check.object == object)
                    && (scope.is_empty() || check.scope == scope)
            })
            .collect();
        let check = match candidates.as_slice() {
            [check] => *check,
            [] => return Err("当前没有版本不符可放行。".into()),
            _ => return Err("此步骤有多个共同资料条件，请指定对象和范围。".into()),
        };
        ensure(
            check.state != State::Waived,
            "已选择对照两版继续，无需重复操作。",
        )?;
        ensure(check.state == State::Mismatch, "当前没有版本不符可放行。")?;
        ensure(
            check.pending.is_empty(),
            "还有来源待核对，请先补齐来源再放行。",
        )?;
        let summary = version_summary(&check.versions);
        let waiver = Waiver {
            step: self.flow.steps[i].id.clone(),
            object: check.object.clone(),
            scope: check.scope.clone(),
            steps: check.steps.clone(),
            versions: check.versions.clone(),
            operator: operator.to_owned(),
            at: now(),
        };
        self.agreement.waivers.push(waiver);
        self.agreement.false_blocks = self.agreement.false_blocks.saturating_add(1);
        self.log(i, format!("你已选择对照两版继续（{summary}）"));
        Ok(())
    }
}

pub(super) fn add_view(run: &Run, row: &mut serde_json::Map<String, Value>) {
    row.remove("agreement");
    let mut views: BTreeMap<String, Value> = BTreeMap::new();
    for (i, step) in run.flow.steps.iter().enumerate() {
        let Ok(view) = run.agreement_view(i) else {
            continue;
        };
        let has = view
            .get("checks")
            .and_then(Value::as_array)
            .is_some_and(|checks| !checks.is_empty());
        if has {
            views.insert(step.id.clone(), view);
        }
    }
    let active = !run.agreement.waivers.is_empty()
        || run.agreement.saved_compositions > 0
        || run.agreement.false_blocks > 0;
    if !views.is_empty() {
        row.insert("agreementChecks".into(), json!(views));
    }
    if active || !views.is_empty() {
        row.insert("agreementStats".into(), run.agreement_stats());
    }
}
