//! Claim once in the receiving workspace. The caller already opened a normal
//! Work session, including its own model, tools, trust and permission policy.

use super::*;
use crate::agent_session::AgentSession;
use crate::subagent::task_tool::TaskRequest;
use crate::subagent::work_store::{WorkHeader, WorkLifecycle};
use crate::subagent::{RunId, WorkOptions, new_run_id};

mod decision;
mod record;
mod reply;
pub(crate) use decision::decision;
pub use decision::{
    ProjectQuestion, answer_decision, answer_decision_with_sources, review_decision,
};
use record::{begin_run, record, record_after_run};
pub use reply::{ProjectReply, project_reply};

fn project(session: &AgentSession) -> Result<(PathBuf, PathBuf)> {
    session.with_session_manager_mut(|manager| {
        let root = session_root(manager).ok_or("A persistent project PM session is required.")?;
        Ok((root, PathBuf::from(manager.get_cwd())))
    })
}

pub(super) fn queued<'a>(state: &'a Portfolio, target: &str, id: &str) -> Result<&'a Ticket> {
    let ticket = state
        .tickets
        .iter()
        .find(|t| t.id == id)
        .ok_or("Unknown handoff.")?;
    if state.projects.get(&ticket.project).map(String::as_str) != Some(target)
        || ticket.binding != target
    {
        return Err("This handoff belongs to another project directory.".into());
    }
    if ticket.outdated {
        return Err(
            "The project or a prerequisite charter changed. Review and reissue this handoff."
                .into(),
        );
    }
    if ticket.state != State::Queued {
        return Err("This handoff has already been claimed or cancelled.".into());
    }
    Ok(ticket)
}

fn pending<'a>(state: &'a Portfolio, target: &str, id: &str) -> Result<&'a Ticket> {
    let ticket = queued(state, target, id)?;
    let waiting = dependencies::waiting_for(state, ticket);
    if !waiting.is_empty() {
        return Err(format!(
            "Awaiting accepted handoffs {}.",
            waiting.join(", ")
        ));
    }
    Ok(ticket)
}

/// Read-only batch preflight. The receiving process repeats this check
/// under the portfolio lock. A preview never reserves a ticket.
pub fn review(root: &Path, cwd: &Path, id: &str) -> Result<String> {
    let state = projection::snapshot(root)?;
    Ok(pending(&state, &binding(cwd)?, id)?.project.clone())
}

async fn claim(
    session: &AgentSession,
    root: &Path,
    cwd: &Path,
    id: &str,
    reviewed: Option<&str>,
    source_dirs: &[PathBuf],
) -> Result<(Ticket, Option<charter::Charter>)> {
    let target = binding(cwd)?;
    let previous = projection::snapshot(root)?;
    let original = pending(&previous, &target, id)?;
    if let Some(scope) = original.device {
        if reviewed.is_none() || !source_dirs.is_empty() {
            return Err("设备派工需要核对原始派工卡。".into());
        }
        scope.apply(session, cwd)?;
    }
    let sources = sources::Verified::observe(root, original, source_dirs).await?;
    let expected = dependencies::required_revision(&previous, original)?;
    if let Some(revision) = expected
        && crate::receipt::git_workspace_revision(cwd).await.as_deref() != Some(revision)
    {
        return Err("The project changed after prerequisite acceptance. Verify the current checkout before issuing another brief.".into());
    }
    update(root, |state| {
        let current = pending(state, &binding(cwd)?, id)?;
        sources.confirm(state, current)?;
        if original != current
            || expected != dependencies::required_revision(state, current)?
            || reviewed.is_some_and(|key| key != dependencies::review_key(state, current))
        {
            return Err("The handoff or its prerequisites changed during review.".into());
        }
        let policy = state.charters.get(&current.project).cloned();
        let ticket = state
            .tickets
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or("Unknown handoff.")?;
        begin_run(ticket);
        Ok((ticket.clone(), policy))
    })
}

/// 把执行失败归到固定原因类别。只返回固定类别，绝不把上游原始报错
/// 写进回执或对话。
fn classify_failure(error: &str, stop_reason: Option<&str>) -> Option<&'static str> {
    use kiana_pm_core::reasons::{MODEL_AUTH_FAILED, NO_MODEL, SANDBOX_FAILED, TIMEOUT};
    let lower = error.to_ascii_lowercase();
    let hit = |words: &[&str]| {
        words
            .iter()
            .any(|word| lower.contains(word) || error.contains(word))
    };
    if stop_reason == Some("time_capped") || hit(&["timed out", "timeout", "超时"]) {
        return Some(TIMEOUT);
    }
    if hit(&[
        "no available model",
        "no model",
        "model not found",
        "unknown model",
        "没有可用模型",
        "模型不存在",
        "未配置模型",
    ]) {
        return Some(NO_MODEL);
    }
    if hit(&["sandbox", "bubblewrap", "bwrap", "沙箱"]) {
        return Some(SANDBOX_FAILED);
    }
    if hit(&[
        "401",
        "403",
        "unauthorized",
        "forbidden",
        "authentication",
        "invalid api key",
        "api key",
        "api_key",
        "credential",
        "oauth",
        "invalid_grant",
        "expired token",
        "token expired",
        "鉴权",
        "认证",
        "密钥",
        "凭据",
        "未授权",
    ]) {
        return Some(MODEL_AUTH_FAILED);
    }
    None
}

fn receipt(session: &AgentSession, work: &WorkHeader, ticket: &Ticket) -> Receipt {
    let report = session.project_report(work);
    let run = work.tip_run();
    let result = run.and_then(|r| r.terminal_result());
    let acceptance = result
        .filter(|r| {
            r.work_id == work.work_id
                && r.run_id.as_ref() == run.map(|r| &r.run_id)
                && work.acceptance_criteria == ticket.acceptance_criteria
        })
        .and_then(|r| r.acceptance.as_ref());
    let failure = result.and_then(|r| match &r.terminal {
        crate::subagent::WorkTerminal::TimedOut { .. } => Some(kiana_pm_core::reasons::TIMEOUT),
        crate::subagent::WorkTerminal::Failed { error, stop_reason } => {
            classify_failure(error, stop_reason.as_deref())
        }
        _ => None,
    });
    let unverified = acceptance
        .is_some_and(|a| a.report.status == crate::acceptance::AcceptanceStatus::Unverified);
    let reason_code = failure
        .or(unverified.then_some(kiana_pm_core::reasons::CHECKS_UNVERIFIABLE))
        .map(str::to_owned);
    Receipt {
        work_id: work.work_id.0,
        work_uid: work.work_uid.clone(),
        run_id: run.map(|r| r.run_id.0.clone()),
        lifecycle: work.state.as_str().into(),
        evidence: result.map_or(0, |r| r.evidence.len()),
        phase: report.as_ref().map(|r| r.phase),
        progress: Some(Progress {
            revision: work.revision,
            workspace_revision: work
                .control
                .acceptance
                .proof
                .as_ref()
                .filter(|p| {
                    p.run_id.as_deref() == run.map(|r| r.run_id.0.as_str())
                        && !work.control.acceptance.superseded
                })
                .and_then(|p| p.workspace_revision.as_deref())
                .filter(|revision| crate::receipt::valid_revision(revision))
                .map(str::to_owned),
            milestones: report.as_ref().map(|r| r.milestones),
            escalated: report.as_ref().is_some_and(|r| r.action == "escalate"),
            blocker: report.as_ref().and_then(|r| r.blocker),
            lead_tokens: report.as_ref().and_then(|r| r.lead_tokens),
            planning_revision: report.and_then(|r| r.planning_revision),
            worker_status: run.map(|_| result.map_or("running", |r| r.terminal.status()).into()),
            // Only known stop codes can leave the project. Error messages
            // may contain commands, provider responses and private paths.
            stop_reason: result.and_then(|r| match &r.terminal {
                crate::subagent::WorkTerminal::Failed {
                    stop_reason: Some(code),
                    ..
                } => serde_json::from_value(serde_json::Value::String(code.clone())).ok(),
                _ => None,
            }),
            checks: acceptance.map(|a| a.report.status),
            check_results: acceptance
                .map(|a| checks::summarize(&a.report, &ticket.acceptance_criteria))
                .unwrap_or_default(),
            prohibitions: work
                .control
                .acceptance
                .proof
                .as_ref()
                .filter(|p| {
                    p.run_id.as_deref() == run.map(|r| r.run_id.0.as_str())
                        && !work.control.acceptance.superseded
                })
                .map(|p| p.prohibitions.clone())
                .unwrap_or_default(),
            worker_tokens: result.map(|r| r.usage.total_tokens),
            tool_calls: result.map(|r| r.usage.tool_calls),
            operations: result.map(|r| activity::Operations::from_evidence(&r.evidence)),
            reason_code,
        }),
    }
}

fn ticket_contract(
    ticket: &Ticket,
    policy: Option<&charter::Charter>,
) -> (Vec<String>, Vec<String>) {
    let (mut constraints, mut must_not) =
        policy.map(charter::Charter::contract).unwrap_or_default();
    if let Some(plan) = &ticket.delivery {
        constraints.push(format!("交付物：{}", plan.deliverable));
        constraints.push(plan.summary().to_owned());
        must_not.extend(plan.out_of_scope.iter().cloned());
    }
    (constraints, must_not)
}

/// Reconstruct the receiving Work's original contract. A later change to a
/// constraint or exclusion must not receive credit for the earlier brief.
fn same_contract(ticket: &Ticket, policy: Option<&charter::Charter>, work: &WorkHeader) -> bool {
    use crate::work_d0::intent::GoalContract;
    let (constraints, must_not) = ticket_contract(ticket, policy);
    !ticket.outdated
        && ticket.charter.as_ref() == policy.map(|p| &p.stamp)
        && work.objective == ticket.objective
        && work.acceptance_criteria == ticket.acceptance_criteria
        && work.constraints == constraints
        && GoalContract::from_work_spec(
            &ticket.objective,
            &ticket.acceptance_criteria,
            &constraints,
            &must_not,
        )
        .is_ok_and(|expected| {
            work.control.intent_revision == expected.revision().0
                && work.control.goal_contract.as_ref() == Some(&expected)
        })
}

fn ready_to_delegate(session: &AgentSession) -> Result<()> {
    if !session.on_pm_home()
        || session.is_streaming()
        || session.is_compacting()
        || session.durable_work_store().is_none()
    {
        return Err("Open the receiving project's idle Work Home before taking a handoff.".into());
    }
    if !session
        .get_active_tool_names()
        .iter()
        .any(|name| name == "task")
    {
        return Err("The receiving project has disabled task delegation.".into());
    }
    Ok(())
}

/// Accept a reviewed handoff. Completion is derived from the persisted Work
/// and its exact tip, even if the worker's final prose claims success.
pub async fn take(session: &AgentSession, id: &str) -> Result<String> {
    take_reviewed(session, id, None).await
}

/// For a confirmed batch, require the same reviewed brief in every child.
pub async fn take_reviewed(
    session: &AgentSession,
    id: &str,
    reviewed: Option<&str>,
) -> Result<String> {
    take_reviewed_with_sources(session, id, reviewed, &[]).await
}

/// Only the receiving process uses these user-selected source directories.
pub async fn take_reviewed_with_sources(
    session: &AgentSession,
    id: &str,
    reviewed: Option<&str>,
    source_dirs: &[PathBuf],
) -> Result<String> {
    ready_to_delegate(session)?;
    let (root, cwd) = project(session)?;
    let (ticket, policy) = claim(session, &root, &cwd, id, reviewed, source_dirs).await?;
    let (constraints, must_not) = ticket_contract(&ticket, policy.as_ref());
    let work = match session
        .create_pm_work_with_contract(
            ticket.objective.clone(),
            ticket.acceptance_criteria.clone(),
            constraints,
            must_not,
        )
        .await
    {
        Ok(work) => work,
        Err(e) => {
            record(&root, &ticket, State::Failed, None)?;
            return Err(e);
        }
    };
    // A durable correlation is written before the first model call. A crash
    // can be inspected and reconciled without automatically running it twice.
    record(
        &root,
        &ticket,
        State::Running,
        Some(receipt(session, &work, &ticket)),
    )?;
    let prompt = ticket.delivery.as_ref().map_or_else(
        || ticket.objective.clone(),
        |plan| plan.prompt(&ticket.objective),
    );
    let prompt = super::origin::append_prompt(prompt, &ticket.origin);
    execute_claimed(session, &root, &ticket, policy.as_ref(), &work, prompt).await
}

/// Reuse the ordinary authenticated project worker and independent verifier
/// after a clarification. No fresh Work, criteria or permission override.
async fn execute_claimed(
    session: &AgentSession,
    root: &Path,
    ticket: &Ticket,
    policy: Option<&charter::Charter>,
    work: &WorkHeader,
    prompt: String,
) -> Result<String> {
    let id = &ticket.id;
    let request = TaskRequest {
        work_id: Some(work.work_id),
        description: ticket.objective.chars().take(120).collect(),
        prompt,
        subagent_type: Some("general-purpose".into()),
        sub_pm: None,
        acceptance_criteria: ticket.acceptance_criteria.clone(),
        final_submission: true,
        run_in_background: false,
        resumable: false,
    };
    // Persist the intended identity before invoking the planner. If the
    // process dies after begin_work, the next owner can still prove which
    // Run was ours without guessing from the Work's latest successful tip.
    let reserved = ticket
        .reserved_run_id
        .as_deref()
        .ok_or("Missing handoff reservation.")?;
    let mut options = WorkOptions::default().with_run_id(RunId::new(reserved));
    let display = super::tool_progress::Writer::open(root, ticket, work.work_id);
    if let Some(display) = &display {
        options = options.with_event_sink(display.event_sink());
    }
    let device_tools = ticket.device.map(DeviceScope::tools);
    let (outcome, reply, delivered) = super::follow_up::run_with_follow_up(
        root,
        ticket,
        session,
        request,
        options,
        device_tools
            .as_deref()
            .or_else(|| ticket.assignment.as_ref().map(|a| a.tools.as_slice())),
    )
    .await;
    let latest = session
        .work_engine()
        .status(work.work_id)
        .await
        .map_err(error)?;
    if latest.work_uid != work.work_uid || !latest.is_writable_by(&session.session_id()) {
        return Err("The receiving Work changed ownership. Reconciliation required.".into());
    }
    let mut summary = receipt(session, &latest, ticket);
    if let (Err(error), Some(progress)) = (&outcome, &mut summary.progress)
        && let Some(code) = classify_failure(&error.to_string(), None)
    {
        progress.reason_code = Some(code.to_owned());
    }
    if let Ok(outcome) = &outcome
        && let Some(run_id) = &summary.run_id
        && outcome.details["verification"]["runId"] == *run_id
        && let Some(value) = outcome.details["verification"]["workspaceRevision"].as_str()
        && crate::receipt::valid_revision(value)
        && let Some(progress) = &mut summary.progress
    {
        progress.workspace_revision = Some(value.to_owned());
        // Only the host verification result can attach a code to this Run.
        // Omitting the optional field must never manufacture a positive row.
        if let Some(findings) = outcome.details["verification"].get("prohibitions") {
            progress.prohibitions = serde_json::from_value(findings.clone()).map_err(error)?;
        }
    }
    let verified = outcome.as_ref().is_ok_and(|result| {
        !result.is_error
            && result.details["persisted"] == true
            && result.details["workId"] == latest.work_id.0
            && summary.run_id.is_some()
            && result.details["runId"].as_str() == summary.run_id.as_deref()
            && result.details["verification"]["runId"].as_str() == summary.run_id.as_deref()
            && result.details["verification"]["verdict"] == "accepted"
    }) && latest.state == WorkLifecycle::Accepted
        && same_contract(ticket, policy, &latest);
    let status = State::after_run(
        verified,
        summary.progress.as_ref().is_some_and(|p| p.escalated),
        outcome.is_err() && summary.run_id.is_none(),
    );
    let persisted = record_after_run(root, ticket, status, Some(summary), delivered);
    if let Some(display) = display {
        display.finish().await;
    }
    let status = persisted?;
    let undelivered = status == State::Queued;
    // The optional, local answer is never proof of delivery. If its write
    // fails, still commit the independent verdict and do not retry execution.
    if status == State::Accepted
        && let Some(text) = reply
    {
        reply::save(session, ticket, &latest, &text);
    }
    let message = format!(
        "Handoff {id} · Work {} · {}",
        work.work_id.0,
        latest.state.as_str()
    );
    match outcome {
        Ok(_) if status == State::Accepted => Ok(message),
        Ok(_) if undelivered => Err(format!(
            "{message}. The follow-up requirement was not delivered in time."
        )),
        Ok(outcome) if outcome.is_error => Err(format!("{message}. {}", outcome.content)),
        Ok(_) => Err(message + ". Review the project's Work before continuing."),
        Err(e) if undelivered => Err(format!(
            "{message}. {e}. The follow-up requirement was not delivered in time."
        )),
        Err(e) => Err(format!("{message}. {e}")),
    }
}

/// Refresh a prior handoff while holding the original project's writer lease.
/// Never launch a worker, change the Work's disposition, or reuse an older
/// acceptance for a different run. A claim interrupted before Work creation
/// has no evidence and requires an explicit new brief.
pub async fn reconcile(session: &AgentSession, id: &str) -> Result<String> {
    if !session.on_pm_home()
        || session.is_streaming()
        || session.is_compacting()
        || session.durable_work_store().is_none()
    {
        return Err("Open the receiving project's idle Work Home before reconciling.".into());
    }
    let (root, cwd) = project(session)?;
    let target = binding(&cwd)?;
    let view = projection::snapshot(&root)?;
    let ticket = view
        .tickets
        .into_iter()
        .find(|t| t.id == id && t.binding == target)
        .ok_or("No such handoff in this project.")?;
    if ticket.outdated {
        return Err("The project or a prerequisite changed. Review the original Work and issue a new handoff.".into());
    }
    // A worker can publish acceptance just before releasing the project lease.
    // Reopening after release confirms the same accepted handoff without a new run.
    if ticket.state == State::Accepted {
        return Ok(format!("Handoff {id} · accepted"));
    }
    if !matches!(ticket.state, State::Running | State::NeedsReview) {
        return Err("Only running or unresolved handoffs can be reconciled.".into());
    }
    let (state, latest) = match &ticket.receipt {
        None => (State::NeedsReview, None),
        Some(prior) => {
            let work = session
                .work_engine()
                .status(crate::subagent::WorkId(prior.work_id))
                .await
                .map_err(error)?;
            if !work.is_writable_by(&session.session_id())
                || work.work_uid != prior.work_uid
                || work.active_run_id.is_some()
                || !same_contract(&ticket, view.charters.get(&ticket.project), &work)
                || prior
                    .progress
                    .as_ref()
                    .is_some_and(|p| p.revision > work.revision)
            {
                return Err(
                    "Work is active or its original ownership and contract cannot be confirmed."
                        .into(),
                );
            }
            let latest = receipt(session, &work, &ticket);
            // A reserved ID is not evidence that any worker ran. It only
            // permits matching the actual Run in the original Work ledger.
            let matches_reservation = prior.run_id.is_none()
                && latest.run_id.is_some()
                && latest.run_id == ticket.reserved_run_id;
            if prior.run_id != latest.run_id && !matches_reservation {
                if ticket.state == State::Running {
                    // An earlier client may have crashed with no reservation.
                    // Preserve its original evidence and release the claim
                    // for human review. Never import an unrelated tip.
                    record(&root, &ticket, State::NeedsReview, Some(prior.clone()))?;
                }
                return Err("The project's latest Run differs from this handoff. Inspect the original Work.".into());
            }
            let confirmed = latest.run_id.is_some()
                && work.state == WorkLifecycle::Accepted
                && !latest.progress.as_ref().is_some_and(|p| p.escalated);
            (
                if confirmed {
                    State::Accepted
                } else {
                    State::NeedsReview
                },
                Some(latest),
            )
        }
    };
    update(&root, |portfolio| {
        let current = portfolio
            .tickets
            .iter_mut()
            .find(|t| **t == ticket)
            .ok_or("Handoff changed during reconciliation. Read it again.")?;
        current.state = state;
        current.reserved_run_id = None;
        current.receipt = latest;
        current.updated_at_ms = timestamp();
        Ok(())
    })?;
    Ok(format!(
        "Handoff {id} · {}",
        if state == State::Accepted {
            "accepted"
        } else {
            "needs_review"
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fallback_receipt() -> Receipt {
        Receipt {
            work_id: 1,
            work_uid: "work-uid".into(),
            run_id: Some("run-00000000-0000-0000-0000-000000000001".into()),
            lifecycle: "rejected".into(),
            evidence: 0,
            phase: None,
            progress: None,
        }
    }

    #[test]
    fn claim_clears_the_receipt_left_by_a_follow_up_fallback() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = home.path();
        link(root, project.path(), "photos").unwrap();
        enqueue(
            root,
            "photos",
            "Check",
            vec!["file:index.txt exists".into()],
        )
        .unwrap();
        // 追加要求没送到，run 结束退回 Queued，上一 Run 的 receipt 还在。
        update(root, |state| {
            let ticket = &mut state.tickets[0];
            ticket.state = State::Queued;
            ticket.receipt = Some(fallback_receipt());
            Ok(())
        })
        .unwrap();
        // 旧 claim 只写 Running + reserved_run_id 不清 receipt：写前校验拒绝。
        let refused = update(root, |state| {
            let ticket = &mut state.tickets[0];
            ticket.state = State::Running;
            ticket.reserved_run_id = Some(new_run_id().0);
            Ok(())
        });
        assert!(refused.is_err());
        assert_eq!(
            projection::snapshot(root).unwrap().tickets[0].state,
            State::Queued
        );
        // 新 claim 顺手清掉 receipt 和 site_check，校验通过。
        update(root, |state| {
            begin_run(&mut state.tickets[0]);
            Ok(())
        })
        .unwrap();
        let state = projection::snapshot(root).unwrap();
        assert_eq!(state.tickets[0].state, State::Running);
        assert!(state.tickets[0].receipt.is_none());
        assert!(state.tickets[0].site_check.is_none());
        assert!(state.tickets[0].reserved_run_id.is_some());
    }

    // claim 时的 ticket：origin 为空，和生产的 claim 一致；追加的 quote 由 push_follow_up 单独写。
    fn claimed_running_ticket(root: &Path) -> Ticket {
        update(root, |state| {
            let ticket = &mut state.tickets[0];
            ticket.state = State::Running;
            ticket.reserved_run_id = Some("run-00000000-0000-0000-0000-000000000001".into());
            Ok(())
        })
        .unwrap();
        projection::snapshot(root).unwrap().tickets[0].clone()
    }

    fn push_follow_up(root: &Path) {
        update(root, |state| {
            let ticket = &mut state.tickets[0];
            ticket.origin.push(Quote {
                at_ms: ticket.updated_at_ms + 1,
                source: "follow-up".into(),
                text: "继续处理边界情况".into(),
                excerpt: None,
            });
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn an_undelivered_follow_up_sends_the_handoff_back_to_the_queue() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = home.path();
        link(root, project.path(), "photos").unwrap();
        enqueue(
            root,
            "photos",
            "Check",
            vec!["file:index.txt exists".into()],
        )
        .unwrap();
        let ticket = claimed_running_ticket(root);
        assert!(ticket.origin.is_empty());
        push_follow_up(root);
        let status = record_after_run(
            root,
            &ticket,
            State::NeedsReview,
            Some(fallback_receipt()),
            0,
        )
        .unwrap();
        assert_eq!(status, State::Queued);
        let state = projection::snapshot(root).unwrap();
        assert_eq!(state.tickets[0].state, State::Queued);
        assert!(state.tickets[0].reserved_run_id.is_none());
        assert!(state.tickets[0].receipt.is_some());
    }

    #[test]
    fn a_delivered_follow_up_keeps_the_outcome() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = home.path();
        link(root, project.path(), "photos").unwrap();
        enqueue(
            root,
            "photos",
            "Check",
            vec!["file:index.txt exists".into()],
        )
        .unwrap();
        let ticket = claimed_running_ticket(root);
        assert!(ticket.origin.is_empty());
        push_follow_up(root);
        let status = record_after_run(
            root,
            &ticket,
            State::NeedsReview,
            Some(fallback_receipt()),
            1,
        )
        .unwrap();
        assert_eq!(status, State::NeedsReview);
        assert_eq!(
            projection::snapshot(root).unwrap().tickets[0].state,
            State::NeedsReview
        );
    }
}
