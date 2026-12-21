//! A finished workflow may supply evidence for the Work's independent
//! acceptance step. Only a real command on the active path can do this.
//! Inspection, model output, gate decisions and workflow status never sign data.

use super::*;
use crate::receipt::{WorkReceiptScope, canonical_workdir, load_receipt_verifying_key};
use crate::subagent::work::{
    RunId, WORK_PROTOCOL_VERSION, WorkAcceptancePolicy, WorkApproval, WorkMode, WorkRecovery,
    WorkRequest, WorkResult, WorkTerminal,
};
use crate::subagent::work_store::{WorkHeader, WorkRecord, WorkState};
use crate::workflow::{CommandProof, Outcome};

impl WorkEngine {
    pub(super) async fn publish_command_receipts(
        &self,
        run: &WorkflowRun,
        outcome: Outcome,
    ) -> Result<(), WorkEngineError> {
        let checks = run.command_checks();
        let Some(first) = checks.first() else {
            return Ok(());
        };
        let id = run.id();
        let saved = self.load_run(id)?;
        let (owner, registered) = self.live_run(id)?.ok_or_else(invalid)?;
        self.require_run_owner(id, &owner)?;
        let uid = saved.work_uid.as_ref().ok_or_else(invalid)?;
        let governance = saved.governance.ok_or_else(invalid)?;
        if !run.same_run(&registered)
            || saved.cancelled
            || saved.owner.as_ref() != Some(&owner)
            || governance
                .work_revision
                .is_some_and(|rev| rev != first.work_revision)
        {
            return Err(invalid());
        }
        let record = self.status_uid(uid).await?;
        if !record.is_writable_by(&owner) || record.current.is_some() {
            return Err(invalid());
        }
        let header = record.legacy.ok_or_else(invalid)?;
        // Re-opening a completed graph must neither duplicate nor re-promote
        // its old Run after a subsequent execution or submission.
        if let Some(previous) = header.runs.get(id) {
            return if previous.request.profile == "workflow" && previous.is_terminal() {
                Ok(())
            } else {
                Err(invalid())
            };
        }
        self.workflow_contract(uid, first.work_revision, &owner)
            .await?;
        let request = self.workflow_request(&header, id)?;
        let worker_id = format!("workflow:{id}");
        let at_ms = crate::approval_broker::now_ms();
        let mut result = WorkResult::failure(
            &request,
            "Workflow check failed",
            saved.created_at_ms,
            at_ms,
        );
        self.bind_checks(&mut result, &header, &worker_id, checks)?;
        if outcome == Outcome::Passed && checks_succeeded(&result.evidence) {
            result.terminal = WorkTerminal::Success { output: None };
        }
        let mut terminal = WorkRecord::new(request, &owner, None, None, saved.created_at_ms);
        self.session
            .bind_history_source(&mut terminal, "host/command".into());
        terminal.worker_session_ids.push(worker_id);
        terminal.updated_at_ms = at_ms;
        terminal.state = WorkState::Terminal {
            result: Box::new(result),
            terminal_seq: 1,
        };
        self.ledger()?
            .publish_workflow(&owner, &header, terminal)
            .await?;
        self.session.invalidate_work_control_scope();
        Ok(())
    }

    fn bind_checks(
        &self,
        result: &mut WorkResult,
        header: &WorkHeader,
        worker_id: &str,
        checks: Vec<CommandProof>,
    ) -> Result<(), WorkEngineError> {
        let agent_dir = self.session.settings_manager().agent_dir();
        let key = load_receipt_verifying_key(&agent_dir)?;
        let cwd = canonical_workdir(&self.root()?);
        for (index, check) in checks.into_iter().enumerate() {
            let CommandProof {
                work_revision,
                evidence,
                context,
            } = check;
            let seq = index as u64 + 1;
            let signed = evidence.signed_receipt.as_ref().ok_or_else(invalid)?;
            if evidence.seq != seq
                || work_revision != header.revision
                || context.work_uid.as_ref() != Some(&header.work_uid)
                || context.work_id != Some(header.work_id.0)
                || context.run_id.as_deref() != result.run_id.as_ref().map(|id| id.0.as_str())
                || context.workdir != cwd
                || context.parent_session_id != self.session.session_id()
                || context.child_session_id != worker_id
                || !signed
                    .receipt_id
                    .starts_with(&format!("workflow:{work_revision}:"))
                || !evidence.binding(&context).verify(signed, &key)
            {
                return Err(invalid());
            }
            result.evidence.push(evidence);
            result.receipt_scopes.push(WorkReceiptScope {
                first_seq: seq,
                last_seq: seq,
                context,
            });
        }
        result.usage.tool_calls = result.evidence.len() as u64;
        if crate::subagent::verify::verify_work_at_agent_dir_with_artifacts(
            result,
            &agent_dir,
            self.session.artifact_store().as_deref(),
        )
        .mismatches
            > 0
        {
            return Err(WorkEngineError::State(
                "Workflow checkpoint content does not match the signed command receipt.".into(),
            ));
        }
        Ok(())
    }

    fn workflow_request(
        &self,
        header: &WorkHeader,
        id: &str,
    ) -> Result<WorkRequest, WorkEngineError> {
        Ok(WorkRequest {
            protocol: WORK_PROTOCOL_VERSION,
            work_id: header.work_id,
            run_id: RunId::new(id),
            plan_id: None,
            profile: "workflow".into(),
            prompt: header.objective.clone(),
            mode: WorkMode::Task,
            approval: if self.session.worker_approval_available() {
                WorkApproval::Interactive
            } else {
                WorkApproval::Headless
            },
            recovery: WorkRecovery::Fail,
            acceptance_policy: WorkAcceptancePolicy::ReportOnly,
            acceptance_criteria: header.acceptance_criteria.clone(),
            workdir: Some(canonical_workdir(&self.root()?)),
            isolation: None,
            depth: 1,
            max_turns: None,
            token_budget: None,
            timeout_seconds: None,
            max_calls: None,
            read_only: false,
            resumable: false,
            profile_hash: None,
        })
    }
}

/// A pass from a different node must not hide a failure. A loop may run
/// the same node again, but only a retry of its exact argv supersedes it.
/// The signed argument digest includes both node_id and the literal command.
fn checks_succeeded(checks: &[crate::subagent::work::WorkEvidence]) -> bool {
    let mut latest = std::collections::HashSet::new();
    !checks.is_empty()
        && checks
            .iter()
            .rev()
            .all(|check| !latest.insert(&check.args_sha256) || check.status == "succeeded")
}

fn invalid() -> WorkEngineError {
    WorkEngineError::State("Workflow receipt does not match its Work, host or active run.".into())
}

/// Bounded, user-facing command history. A recorded process exit is separate
/// from the Host verification verdict. Neither raw arguments nor output need
/// to be copied into a global event or model request.
pub struct WorkflowCheck {
    pub seq: u64,
    pub title: String,
    pub exit_code: Option<i32>,
    pub succeeded: bool,
}

impl WorkRecord {
    pub fn workflow_checks(&self) -> Vec<WorkflowCheck> {
        let Some(result) = self
            .terminal_result()
            .filter(|_| self.request.profile == "workflow")
        else {
            return Vec::new();
        };
        result
            .evidence
            .iter()
            .filter_map(|item| {
                let receipt = item.signed_receipt.as_ref()?;
                if item.tool != "bash"
                    || receipt.session_id != format!("workflow:{}", self.run_id.0)
                    || !receipt.receipt_id.starts_with("workflow:")
                {
                    return None;
                }
                let arguments = item.arguments.as_ref();
                let command = arguments
                    .and_then(|a| a["command"].as_str())
                    .unwrap_or_default();
                let node = arguments
                    .and_then(|a| a["node_id"].as_str())
                    .unwrap_or("command");
                // Show an exact, user-declared test or a known test launcher.
                // Arbitrary argv (tokens, headers, scripts, etc.) stay private.
                let declared = self.request.acceptance_criteria.iter().any(|rule| {
                    rule.trim()
                        .strip_prefix("tests_passed:")
                        .is_some_and(|v| v.trim() == command)
                });
                let label = if declared && !command.is_empty() {
                    Some(command)
                } else {
                    [
                        "npm test",
                        "npm run test",
                        "pnpm test",
                        "yarn test",
                        "bun test",
                        "cargo test",
                        "go test",
                        "pytest",
                        "python3 -m pytest",
                        "node --test",
                    ]
                    .into_iter()
                    .find(|name| {
                        command == *name
                            || command
                                .strip_prefix(*name)
                                .is_some_and(|tail| tail.starts_with(' '))
                    })
                };
                let title =
                    label.map_or_else(|| node.to_owned(), |name| format!("{node} · {name}"));
                let scrubbed = kiana_core::redact::redact(&title, &[]);
                let title =
                    kiana_session_core::work_protocol::sanitize::sanitize_text(&scrubbed, &[])
                        .chars()
                        .take(180)
                        .collect();
                let exit_code = item
                    .output
                    .as_ref()
                    .and_then(|v| v["exit_code"].as_i64())
                    .and_then(|code| i32::try_from(code).ok());
                Some(WorkflowCheck {
                    seq: item.seq,
                    title,
                    exit_code,
                    succeeded: item.status == "succeeded",
                })
            })
            .collect()
    }
}
