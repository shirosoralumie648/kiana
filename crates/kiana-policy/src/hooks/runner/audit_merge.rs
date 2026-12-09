//! 合并 HTTP 响应和各类钩子的决策，写入审计记录。
//! 汇总每次执行的警告，并将运行记录写入审计接收器。

use serde_json::Value;

use crate::hooks::audit::{HookAuditOutcome, HookAuditRecord, HookHandlerKind};
use crate::hooks::config::HttpHookConfig;
use crate::hooks::event::{HookDecision, HookEvent, HookSource};
use crate::hooks::http;
use crate::hooks::output::HookJsonOutput;

use super::{HookOutcome, HookRunRecord, HookRunner, HookTurnState};

impl HookRunner {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_http_run(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        hook: &HttpHookConfig,
        run: http::HttpRun,
        current_input: &mut Option<Value>,
        updated_input_out: &mut Option<Value>,
    ) -> HookRunRecord {
        let mut record = HookRunRecord {
            event: outcome.event,
            source,
            handler: HookHandlerKind::Http,
            summary: hook.url.clone(),
            outcome: HookAuditOutcome::Success,
            exit_code: None,
            http_status: run.status,
            stdout: run.body.text.clone(),
            stderr: String::new(),
            output_truncated: run.body.truncated,
            duration: run.duration,
            asynchronous: false,
            status_message: hook.status_message.clone(),
            warnings: Vec::new(),
        };
        let warnings_start = outcome.warnings.len();

        for warning in &run.warnings {
            outcome
                .warnings
                .push(format!("{source} HTTP hook `{}`: {warning}", hook.url));
        }

        let blocking = hook.failure_blocks();
        if run.timed_out {
            record.outcome = HookAuditOutcome::Timeout;
            outcome.warnings.push(format!(
                "{source} HTTP hook `{}` timed out after {}s",
                hook.url,
                hook.timeout.as_secs_f32()
            ));
        } else if let Some(error) = run.error {
            record.outcome = HookAuditOutcome::SpawnError;
            outcome
                .warnings
                .push(format!("{source} HTTP hook `{}` failed: {error}", hook.url));
        } else if !matches!(run.status, Some(200..=299)) {
            record.outcome = HookAuditOutcome::Warning;
        } else if blocking && run.body.truncated {
            record.outcome = HookAuditOutcome::InvalidOutput;
            outcome.warnings.push(format!(
                "{source} HTTP hook `{}` response exceeded its size limit",
                hook.url
            ));
        } else if let Some(json) = run.json {
            if let Some(error) = blocking
                .then(|| json.enforcement_error(outcome.event))
                .flatten()
            {
                record.outcome = HookAuditOutcome::InvalidOutput;
                outcome.warnings.push(format!(
                    "{source} HTTP hook `{}` produced invalid output: {error}",
                    hook.url
                ));
            } else if let Some(updated) = self.apply_json_output(
                outcome,
                state,
                source,
                &json,
                Some(&mut record.outcome),
                blocking,
            ) {
                *current_input = Some(updated.clone());
                *updated_input_out = Some(updated);
            }
        } else if (blocking && run.body.total_bytes > 0) || !run.body.text.trim().is_empty() {
            record.outcome = HookAuditOutcome::InvalidOutput;
        }

        if blocking
            && !matches!(
                record.outcome,
                HookAuditOutcome::Success | HookAuditOutcome::Blocked
            )
        {
            self.deny_hook_failure(outcome, warnings_start);
        }
        self.finish_run_record(&mut record, outcome, warnings_start);
        record
    }

    /// 应用 JSON 输出；提供审计结果时同时处理决策。返回有效的 `updatedInput`。
    pub(super) fn apply_json_output(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        json: &HookJsonOutput,
        audit_outcome: Option<&mut HookAuditOutcome>,
        blocking: bool,
    ) -> Option<Value> {
        if json.suppress_output == Some(true) {
            outcome.suppress_output = true;
        }
        if let Some(message) = &json.system_message {
            outcome.system_messages.push(message.clone());
        }
        if outcome.event == HookEvent::Notification {
            return None;
        }
        if json.continue_execution == Some(false) {
            outcome.continue_execution = false;
            if let Some(reason) = &json.stop_reason {
                outcome.stop_reason = Some(reason.clone());
            }
        }

        let mut decision: Option<HookDecision> = None;
        let mut reason = json.reason.clone();
        match json.decision.as_deref() {
            Some("approve" | "allow") => {
                if outcome.event == HookEvent::PreToolUse {
                    decision = Some(HookDecision::Allow);
                }
            }
            Some("ask") => decision = Some(HookDecision::Ask),
            Some("block" | "deny") => decision = Some(HookDecision::Deny),
            Some(other) => outcome.warnings.push(format!(
                "{source} hook returned unknown decision {other:?}; ignored"
            )),
            None => {}
        }

        let hard_deny = decision == Some(HookDecision::Deny) && (blocking || source.is_managed());
        let mut updated_input = None;
        if let Some(specific) = &json.hook_specific_output {
            if !specific.matches_event(outcome.event) {
                outcome.warnings.push(format!(
                    "{source} hook returned hookSpecificOutput for {:?}, expected {:?}; event-specific fields ignored",
                    specific.hook_event_name.as_deref().unwrap_or(""),
                    outcome.event.as_str()
                ));
            } else {
                if let Some(permission) = &specific.permission_decision {
                    if outcome.event == HookEvent::PreToolUse {
                        match permission.as_str() {
                            "allow" if !hard_deny => decision = Some(HookDecision::Allow),
                            "ask" if !hard_deny => decision = Some(HookDecision::Ask),
                            "allow" | "ask" => {}
                            "deny" => decision = Some(HookDecision::Deny),
                            other => outcome.warnings.push(format!(
                                "{source} hook returned unknown permissionDecision {other:?}; ignored"
                            )),
                        }
                        if (!hard_deny || permission == "deny")
                            && let Some(permission_reason) = &specific.permission_decision_reason
                        {
                            reason = Some(permission_reason.clone());
                        }
                    } else {
                        outcome.warnings.push(format!(
                            "{source} hook set permissionDecision on {}; only PreToolUse uses it",
                            outcome.event
                        ));
                    }
                }

                if let Some(context) = &specific.additional_context {
                    if outcome.event.accepts_additional_context() {
                        outcome.additional_context.push(context.clone());
                    } else {
                        outcome.warnings.push(format!(
                            "{source} hook set additionalContext on {}; event does not accept it",
                            outcome.event
                        ));
                    }
                }

                let rewrite = if outcome.event == HookEvent::PermissionRequest {
                    if let Some((behavior, input, message)) = specific.permission_request_decision()
                    {
                        match behavior {
                            "allow" if !hard_deny => {
                                decision = Some(HookDecision::Allow);
                                // 退出码 2 的拒绝优先，且不向后续 hook 传递改写。
                                input.filter(|_| audit_outcome.is_some())
                            }
                            "allow" => None,
                            "deny" => {
                                decision = Some(HookDecision::Deny);
                                reason = message.map(str::to_owned).or(reason);
                                None
                            }
                            other => {
                                outcome.warnings.push(format!(
                                    "{source} hook returned unknown permission request behavior {other:?}; ignored"
                                ));
                                None
                            }
                        }
                    } else {
                        None
                    }
                } else if outcome.event == HookEvent::PreToolUse {
                    specific.updated_input.as_ref()
                } else {
                    if specific.updated_input.is_some() {
                        outcome.warnings.push(format!(
                            "{source} hook set updatedInput on {}; only PreToolUse and PermissionRequest can rewrite tool input",
                            outcome.event
                        ));
                    }
                    None
                };
                if let Some(input) = rewrite {
                    if input.is_object() {
                        updated_input = Some(input.clone());
                    } else {
                        outcome.warnings.push(format!(
                            "{source} hook returned non-object updatedInput; ignored"
                        ));
                    }
                }

                if let Some(retry) = specific.retry {
                    if outcome.event == HookEvent::PermissionDenied {
                        outcome.retry = Some(retry);
                    } else {
                        outcome.warnings.push(format!(
                            "{source} hook set retry on {}; only PermissionDenied uses it",
                            outcome.event
                        ));
                    }
                }
            }
        }

        if let (Some(audit_outcome), Some(decision)) = (audit_outcome, decision) {
            if decision == HookDecision::Deny {
                *audit_outcome = HookAuditOutcome::Blocked;
            }
            self.apply_handler_decision(outcome, state, source, decision, reason, blocking);
        }

        updated_input
    }

    pub(super) fn apply_handler_decision(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        decision: HookDecision,
        reason: Option<String>,
        blocking: bool,
    ) {
        if blocking && decision == HookDecision::Deny {
            outcome.enforced_denial = true;
            merge_decision(outcome, HookDecision::Deny, reason);
        } else {
            self.apply_decision(outcome, state, source, decision, reason);
        }
    }

    pub(super) fn deny_hook_failure(&self, outcome: &mut HookOutcome, warnings_start: usize) {
        outcome.enforced_denial = true;
        let reason = outcome.warnings[warnings_start..].last().cloned();
        merge_decision(outcome, HookDecision::Deny, reason);
    }

    pub(super) fn apply_hook_failure(
        &self,
        outcome: &mut HookOutcome,
        source: HookSource,
        reason: String,
    ) {
        let warnings_start = outcome.warnings.len();
        outcome.warnings.push(format!("{source} hook: {reason}"));
        self.deny_hook_failure(outcome, warnings_start);
    }

    fn apply_decision(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        decision: HookDecision,
        reason: Option<String>,
    ) {
        let mut decision = decision;
        if decision == HookDecision::Deny && !source.is_managed() {
            if self.config.max_denies_per_turn > 0
                && state.deny_count >= self.config.max_denies_per_turn
            {
                outcome.deny_cap_reached = true;
                outcome.warnings.push(format!(
                    "{source} hook deny downgraded to ask: the per-turn deny cap ({}) was reached",
                    self.config.max_denies_per_turn
                ));
                decision = HookDecision::Ask;
            } else {
                state.deny_count = state.deny_count.saturating_add(1);
            }
        }

        merge_decision(outcome, decision, reason);
    }

    /// 把本次 handler 产生的警告写进运行记录，再写审计。
    pub(super) fn finish_run_record(
        &self,
        record: &mut HookRunRecord,
        outcome: &HookOutcome,
        warnings_start: usize,
    ) {
        record.warnings = outcome.warnings[warnings_start..].to_vec();
        self.audit(record);
    }

    pub(super) fn audit(&self, record: &HookRunRecord) {
        self.config.audit.record(record.audit_record());
    }
}

fn merge_decision(outcome: &mut HookOutcome, decision: HookDecision, reason: Option<String>) {
    outcome.decision = outcome.decision.merge(decision);
    if matches!(decision, HookDecision::Deny | HookDecision::Ask)
        && let Some(reason) = reason.filter(|reason| !reason.trim().is_empty())
    {
        match &mut outcome.reason {
            Some(existing) => {
                existing.push('\n');
                existing.push_str(&reason);
            }
            None => outcome.reason = Some(reason),
        }
    }
}

pub(super) fn notification_exit_two_warning(
    source: HookSource,
    command: &str,
    stderr: &str,
) -> String {
    let mut warning =
        format!("{source} command hook `{command}` returned exit code 2 for Notification");
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        warning.push_str(": ");
        warning.push_str(stderr);
    }
    warning
}

impl HookRunRecord {
    pub(super) fn audit_record(&self) -> HookAuditRecord {
        HookAuditRecord {
            event: self.event,
            source: self.source,
            handler: self.handler.clone(),
            summary: self.summary.clone(),
            outcome: self.outcome,
            exit_code: self.exit_code,
            http_status: self.http_status,
            duration: self.duration,
            asynchronous: self.asynchronous,
            status_message: self.status_message.clone(),
            warnings: self.warnings.clone(),
        }
    }
}
