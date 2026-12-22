//! Read-only advice for an already authorized team run. The runtime owns claims.
use super::*;

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvidenceBranch {
    pub step: String,
    pub source: String,
    pub objective: String,
    /// Canonical write resources supplied by the caller, including in-flight writes.
    /// None means the caller cannot show the branch is write-isolated.
    pub writes: Option<BTreeSet<String>>,
    pub cost: u64,
    pub estimated_ms: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParallelAdvice {
    pub start: Vec<String>,
    pub missing: BTreeSet<String>,
    pub review_steps: Vec<String>,
    pub reserved_cost: u64,
    pub join_after_ms: u64,
    pub serial_ms: u64,
    pub blocked: Vec<String>,
}

/// Recalculate after every returned receipt. Source IDs must represent
/// independently obtained evidence; distinct step IDs alone confer no credit.
pub fn advise_parallel(
    root: &Path,
    run: &str,
    needed: &BTreeSet<String>,
    observed: &BTreeSet<String>,
    active_writes: &BTreeSet<String>,
    branches: &[EvidenceBranch],
    remaining: u64,
) -> Result<ParallelAdvice> {
    let board = Board::read(root)?;
    let run = board.run(run)?;
    let active = board
        .runs
        .iter()
        .flat_map(|r| &r.stages)
        .filter(|step| step.phase == Phase::Working)
        .count()
        + board
            .turns
            .iter()
            .filter(|turn| turn.state == TurnState::Working)
            .count();
    parallel_for(
        run,
        needed,
        observed,
        active_writes,
        branches,
        remaining,
        MAX_JOBS.saturating_sub(active),
    )
}

fn parallel_for(
    run: &Run,
    needed: &BTreeSet<String>,
    observed: &BTreeSet<String>,
    active_writes: &BTreeSet<String>,
    branches: &[EvidenceBranch],
    remaining: u64,
    slots: usize,
) -> Result<ParallelAdvice> {
    let missing: BTreeSet<_> = needed.difference(observed).cloned().collect();
    let mut advice = ParallelAdvice {
        start: Vec::new(),
        missing: missing.clone(),
        reserved_cost: 0,
        join_after_ms: 0,
        serial_ms: 0,
        blocked: Vec::new(),
        review_steps: run
            .flow
            .steps
            .iter()
            .zip(&run.stages)
            .filter(|(step, stage)| step.review && stage.phase != Phase::Done)
            .map(|(step, _)| step.id.clone())
            .collect(),
    };
    let mut used_writes = active_writes.clone();
    let mut projected_sources = BTreeSet::new();
    let mut candidates: Vec<_> = branches.iter().collect();
    if run
        .stages
        .iter()
        .any(|stage| matches!(stage.phase, Phase::Working | Phase::Project))
        && active_writes.is_empty()
    {
        advice
            .blocked
            .extend(candidates.iter().map(|row| row.step.clone()));
        return Ok(advice);
    }
    candidates.sort_by_key(|row| (row.cost, row.estimated_ms, row.step.as_str()));
    for branch in candidates {
        let index = run.index(&branch.step)?;
        if !run.ready(index)
            || !text(&branch.objective, MAX_TEXT)
            || !text(&branch.source, MAX_TEXT)
            || branch.estimated_ms == 0
            || branch.cost == 0
            || !missing.contains(&branch.source)
            || projected_sources.contains(&branch.source)
            || advice.start.contains(&branch.step)
            || branch.cost > remaining.saturating_sub(advice.reserved_cost)
            || advice.start.len() == slots
        {
            advice.blocked.push(branch.step.clone());
            continue;
        }
        let Some(writes) = branch.writes.as_ref().filter(|writes| {
            writes.iter().all(|key| text(key, MAX_TEXT)) && used_writes.is_disjoint(writes)
        }) else {
            advice.blocked.push(branch.step.clone());
            continue;
        };
        if !run.flow.steps[index].project.is_empty() && writes.is_empty() {
            advice.blocked.push(branch.step.clone());
            continue;
        }
        used_writes.extend(writes.iter().cloned());
        projected_sources.insert(branch.source.clone());
        advice.reserved_cost += branch.cost;
        advice.join_after_ms = advice.join_after_ms.max(branch.estimated_ms);
        advice.serial_ms = advice.serial_ms.saturating_add(branch.estimated_ms);
        advice.start.push(branch.step.clone());
    }
    Ok(advice)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SoftDependency {
    pub expected: String,
    pub decision: String,
    pub deadline_ms: u64,
    pub arrival_estimate_ms: Option<u64>,
    pub remaining: u64,
    pub do_now_cost: u64,
    pub redo_cost: u64,
    pub draft_cost: u64,
    /// Trust only host-verified classification of the proposed preparation.
    pub local_discardable_draft: bool,
    pub draft_assumption: String,
    pub fallback: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SoftDependencyAction {
    Proceed,
    Wait,
    Draft,
    DeliverPartial,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoftDependencyAdvice {
    pub action: SoftDependencyAction,
    pub deadline_ms: u64,
    pub remaining: u64,
    pub explanation: String,
}

/// The hard dependency gate is shared with the existing scheduler. This
/// function neither reserves budget nor invokes a tool.
pub fn advise_soft_dependency(
    root: &Path,
    run: &str,
    step: &str,
    extra: &SoftDependency,
    now_ms: u64,
) -> Result<SoftDependencyAdvice> {
    let board = Board::read(root)?;
    let run = board.run(run)?;
    let index = run.index(step)?;
    ensure(run.ready(index), "该步骤仍有必要输入、审批或状态约束。")?;
    soft_for(extra, now_ms)
}

fn soft_for(extra: &SoftDependency, now_ms: u64) -> Result<SoftDependencyAdvice> {
    ensure(
        text(&extra.fallback, MAX_TEXT),
        "请先明确截止时如何交付或请求决定。",
    )?;
    let (action, explanation) = if now_ms >= extra.deadline_ms
        || extra.do_now_cost > extra.remaining
    {
        (SoftDependencyAction::DeliverPartial, extra.fallback.clone())
    } else if !text(&extra.expected, MAX_TEXT)
        || !text(&extra.decision, MAX_TEXT)
        || extra.redo_cost == 0
        || extra
            .arrival_estimate_ms
            .is_none_or(|arrival| arrival < now_ms || arrival > extra.deadline_ms)
    {
        (
            SoftDependencyAction::Proceed,
            format!(
                "无法确认资料会及时改变决定，先处理已有依据的部分。到期仍不完整时按约定处理 · {}",
                extra.fallback
            ),
        )
    } else if extra.local_discardable_draft
        && text(&extra.draft_assumption, MAX_TEXT)
        && extra.draft_cost < extra.redo_cost
        && extra.draft_cost <= extra.remaining.saturating_sub(extra.do_now_cost)
    {
        (
            SoftDependencyAction::Draft,
            format!(
                "等待{}以核对{}。仅准备本地可丢弃草稿，暂定{}。截止后按约定处理 · {}",
                extra.expected, extra.decision, extra.draft_assumption, extra.fallback
            ),
        )
    } else {
        (
            SoftDependencyAction::Wait,
            format!(
                "等待{}以核对{}。截止后：{}",
                extra.expected, extra.decision, extra.fallback
            ),
        )
    };
    Ok(SoftDependencyAdvice {
        action,
        explanation,
        deadline_ms: extra.deadline_ms,
        remaining: extra.remaining,
    })
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Inquiry {
    Parallel {
        run: String,
        needed: BTreeSet<String>,
        observed: BTreeSet<String>,
        active_writes: BTreeSet<String>,
        branches: Vec<EvidenceBranch>,
        remaining: u64,
    },
    Pending {
        run: String,
        step: String,
        extra: SoftDependency,
    },
}

/// Owner-entered facts are advisory. They never become capabilities, claims,
/// approvals or evidence. Re-run with the current receipt set after each join.
pub(super) fn command(root: &Path, raw: &str) -> Result<String> {
    ensure(raw.len() <= 64 * 1024, "建议输入超过 64 KiB。")?;
    let value = match serde_json::from_str(raw)
        .map_err(|_| "请提供完整的 parallel 或 pending 建议 JSON。")?
    {
        Inquiry::Parallel {
            run,
            needed,
            observed,
            active_writes,
            branches,
            remaining,
        } => {
            ensure(
                branches.len() <= 128
                    && branches
                        .iter()
                        .map(|b| &b.step)
                        .collect::<BTreeSet<_>>()
                        .len()
                        == branches.len(),
                "最多 128 个不同步骤。",
            )?;
            let advice = advise_parallel(
                root,
                &run,
                &needed,
                &observed,
                &active_writes,
                &branches,
                remaining,
            )?;
            let proposals: Vec<_> = branches
                .iter()
                .filter(|b| advice.start.contains(&b.step))
                .collect();
            json!({"advisory":true,"decision":advice,"branches":proposals,
                   "afterJoin":"每项回执返回后核实来源，再按剩余证据与预算重算。必做复核保持有效。",
                   "waitingAdditionalCost":0,"available":remaining})
        }
        Inquiry::Pending { run, step, extra } => {
            let advice = advise_soft_dependency(root, &run, &step, &extra, timestamp())?;
            json!({"advisory":true,"decision":advice,"expected":extra.expected,"affected":extra.decision,
                   "fallback":extra.fallback,"startCost":extra.do_now_cost,"possibleRedo":extra.redo_cost,"draftCost":extra.draft_cost})
        }
    };
    Ok(kiana_json::stringify_native(&value))
}

#[cfg(test)]
mod tests;
