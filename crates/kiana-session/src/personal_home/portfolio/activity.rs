//! Desk-only facts live beside tickets, outside the signed review material.
//! Both views render these same events. Neither polling nor acknowledging
//! an event can claim work, alter an acceptance verdict, or call a model.
use super::*;

pub(super) const VERSION: u32 = 7;

/// Privacy-safe evidence summary. Counts describe successful built-in tool
/// calls, not unique files. A shell command may have modified other files.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Operations {
    writes: usize,
    edits: usize,
    commands: usize,
    failed: usize,
}

impl Operations {
    pub(super) fn from_evidence(rows: &[crate::subagent::WorkEvidence]) -> Self {
        let mut summary = Self::default();
        for row in rows {
            if matches!(row.status.as_str(), "failed" | "cancelled" | "timed_out") {
                summary.failed += 1;
            } else if row.status == "succeeded" && row.host_builtin == Some(true) {
                match row.tool.as_str() {
                    "write" => summary.writes += 1,
                    "edit" | "apply_patch" => summary.edits += 1,
                    "bash" => summary.commands += 1,
                    _ => {}
                }
            }
        }
        summary
    }

    pub(super) fn valid(&self, evidence: usize) -> bool {
        [self.writes, self.edits, self.commands, self.failed]
            .into_iter()
            .try_fold(evidence, usize::checked_sub)
            .is_some()
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Activity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) parent: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) confirm_requested: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    reports: Vec<Report>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Report {
    state: State,
    at_ms: u64,
    read: bool,
}

fn reportable(state: State) -> bool {
    matches!(
        state,
        State::Accepted | State::AcceptedManual | State::NeedsReview | State::Failed
    )
}

pub(super) fn valid(state: &Portfolio) -> bool {
    (state.version >= VERSION || state.activity.is_empty())
        && state.activity.iter().all(|(id, a)| {
            state.tickets.iter().any(|t| &t.id == id)
                && a.parent.as_ref().is_none_or(|p| valid_offer(p) && p != id)
                && a.reports.len() <= 3
                && a.reports.iter().enumerate().all(|(i, r)| {
                    // A follow-up can reset a finished ticket to queued, so an
                    // older terminal report may no longer match the ticket state.
                    reportable(r.state) && !a.reports[..i].iter().any(|old| old.state == r.state)
                })
        })
}

/// Recover the last verdict of legacy portfolios in memory. The first
/// successful mutation persists it. Never guess a historical start time.
pub(super) fn sync(state: &mut Portfolio, previous: Option<&BTreeMap<String, State>>) {
    state
        .activity
        .retain(|id, _| state.tickets.iter().any(|t| t.id == *id));
    for t in &state.tickets {
        if t.state == State::Running
            && previous.is_some_and(|p| p.get(&t.id) == Some(&State::Queued))
        {
            state
                .activity
                .entry(t.id.clone())
                .or_default()
                .started_at_ms = Some(t.updated_at_ms);
        }
        if let Some(a) = state.activity.get_mut(&t.id) {
            for report in &mut a.reports {
                // Keep the timeline but remove actions for a superseded
                // blocker (for example after a successful project reply).
                if report.state != t.state {
                    report.read = true;
                }
            }
        }
        if reportable(t.state) {
            let a = state.activity.entry(t.id.clone()).or_default();
            if let Some(existing) = a.reports.iter_mut().find(|r| r.state == t.state) {
                if previous.is_some_and(|p| p.get(&t.id) != Some(&t.state)) {
                    existing.read = false;
                    existing.at_ms = t.updated_at_ms;
                }
            } else {
                a.reports.push(Report {
                    state: t.state,
                    at_ms: t.updated_at_ms,
                    read: false,
                });
            }
        }
    }
    if !state.activity.is_empty() {
        state.version = state.version.max(VERSION);
    }
}

pub(crate) fn acknowledge(root: &Path, id: &str, status: &str) -> Result<()> {
    update(root, |state| {
        let report = state
            .activity
            .get_mut(id)
            .and_then(|a| {
                a.reports.iter_mut().find(|r| match r.state {
                    State::Accepted => status == "accepted",
                    State::AcceptedManual => status == "accepted_manual",
                    State::Reworked => status == "reworked",
                    State::NeedsReview => status == "needs_review",
                    State::Failed => status == "failed",
                    _ => false,
                })
            })
            .ok_or("没有对应的项目汇报。")?;
        report.read = true;
        Ok(())
    })
}

impl Ticket {
    // A description of this Run only. It never grants acceptance or releases
    // dependencies. Require an unambiguous worker report and host findings.
    pub(super) fn manual_review(&self, state: &Portfolio) -> Option<&'static str> {
        use crate::acceptance::AcceptanceStatus;
        use crate::subagent::WorkExecutionEvidence;
        use crate::work_d0::control::protection::Outcome;
        let r = self.receipt.as_ref()?;
        let p = r.progress.as_ref()?;
        if self.state != State::NeedsReview
            || self.outdated
            || self.site_check.is_some()
            || !dependencies::waiting_for(state, self).is_empty()
            || r.lifecycle != "submitted"
            || r.run_id.as_deref().is_none_or(str::is_empty)
            || dependencies::exact_revision(self).is_none()
            || r.evidence == 0
            || p.tool_calls.unwrap_or_default() == 0
            || p.execution != Some(WorkExecutionEvidence::Completed)
            || p.worker_status.as_deref() != Some("success")
            || p.escalated
            || p.stop_reason.is_some()
            || p.reason_code.is_some()
            || p.checks != Some(AcceptanceStatus::Passed)
            || !checks::consistent(&p.check_results, self.acceptance_criteria.len(), p.checks)
            || p.check_results
                .iter()
                .zip(&self.acceptance_criteria)
                .any(|(row, criterion)| {
                    crate::acceptance::criterion_target(criterion)
                        .is_none_or(|(family, _, _)| family != row.family)
                })
        {
            return None;
        }
        let policy = state.charters.get(&self.project);
        if policy.map(|c| &c.stamp) != self.charter.as_ref() {
            return None;
        }
        let (constraints, rules) = execution::ticket_contract(self, policy);
        let goal = crate::work_d0::intent::GoalContract::from_work_spec(
            &self.objective,
            &self.acceptance_criteria,
            &constraints,
            &rules,
        )
        .ok()?;
        if goal.must_not().len() != p.prohibitions.len() {
            return None;
        }
        // Both sides use the contract's lexical clause order, including IDs above nine.
        let mut manual = 0;
        for ((id, clause), finding) in goal.must_not().iter().zip(&p.prohibitions) {
            if *id != finding.clause_id || finding.intent != goal.revision().0 {
                return None;
            }
            let protected = clause.text().starts_with("protect-file:")
                || clause.text() == crate::work_d0::control::protection::TEST_FILES;
            match (protected, finding.outcome) {
                (false, Outcome::Manual) => manual += 1,
                (true, Outcome::Unchanged) => {}
                _ => return None,
            }
        }
        match manual {
            0 => None,
            1 => Some(
                "做完了，执行记录里的自动检查都过了。还有一条禁止事项请你看一眼，项目尚未确认验收。",
            ),
            _ => Some(
                "做完了，执行记录里的自动检查都过了。还有几条禁止事项请你看一眼，项目尚未确认验收。",
            ),
        }
    }

    // Keep the ledger decision distinct from the worker's leaf checks.
    // Recompute from the ticket so a stale derived label is never persisted.
    pub(super) fn delivery(&self, state: &Portfolio) -> String {
        use crate::subagent::SubagentStopReason as Stop;
        if self.outdated {
            return "先前约定已失效，不能确认当前交付".into();
        }
        let receipt = self.receipt.as_ref();
        let verdict = match self.state {
            State::Queued => "待接单，尚未验收",
            State::Running => "执行中，尚未验收",
            State::NeedsReview if receipt.is_some_and(|r| r.lifecycle == "rejected") => {
                "未通过验收，需核对"
            }
            State::NeedsReview => self.manual_review(state).unwrap_or("待核对，尚未确认验收"),
            State::Failed => "派工失败，未交付",
            State::Accepted => "该次版本已通过验收",
            State::AcceptedManual => "该次版本已人工验收通过",
            State::Reworked => "已退回返工，未交付",
            State::Cancelled => "已取消，未交付",
        };
        if matches!(self.state, State::Failed | State::NeedsReview)
            && receipt.is_some_and(Receipt::approval_expired)
            && let Some(label) =
                kiana_pm_core::reasons::label(kiana_pm_core::reasons::APPROVAL_EXPIRED)
        {
            return format!("{verdict} · {label}");
        }
        let reason = receipt
            .and_then(|r| r.progress.as_ref())
            .and_then(|p| p.stop_reason);
        match reason {
            None => verdict.to_owned(),
            Some(stop) => {
                let why = match stop {
                    Stop::TokenCapped => "达到 token 上限",
                    Stop::TurnCapped => "达到轮数上限",
                    Stop::CostCapped => "达到费用上限",
                    Stop::TimeCapped => "达到时间上限",
                    Stop::LoopCapped => "重复调用工具",
                    Stop::ModelLengthCapped => "模型输出被截断",
                    Stop::PermissionDenied | Stop::ApprovalExpired => "权限不足",
                    Stop::Error => "工具或模型出错",
                };
                format!("{verdict} · 执行停止原因为{why}")
            }
        }
    }
}
