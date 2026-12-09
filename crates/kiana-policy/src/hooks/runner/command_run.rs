//! 合并同步命令钩子的执行状态、输出及权限决策。

use serde_json::Value;

use crate::hooks::audit::{HookAuditOutcome, HookHandlerKind};
use crate::hooks::command;
use crate::hooks::config::CommandHookConfig;
use crate::hooks::event::{HookDecision, HookEvent, HookSource};
use crate::hooks::output::{HookJsonOutput, ParsedStdout, parse_stdout};

use super::audit_merge::notification_exit_two_warning;
use super::{HookOutcome, HookRunRecord, HookRunner, HookTurnState};

impl HookRunner {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_command_run(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        source: HookSource,
        command: &CommandHookConfig,
        run: command::CommandRun,
        current_input: &mut Option<Value>,
        updated_input_out: &mut Option<Value>,
    ) -> HookRunRecord {
        let mut record = HookRunRecord {
            event: outcome.event,
            source,
            handler: HookHandlerKind::Command,
            summary: command.command.clone(),
            outcome: HookAuditOutcome::Success,
            exit_code: run.exit_code,
            http_status: None,
            stdout: run.stdout.text.clone(),
            stderr: run.stderr.text.clone(),
            output_truncated: run.stdout.truncated || run.stderr.truncated,
            duration: run.duration,
            asynchronous: false,
            status_message: command.status_message.clone(),
            warnings: Vec::new(),
        };
        let warnings_start = outcome.warnings.len();
        let blocking = command.failure_blocks();

        if run.cancelled {
            record.outcome = HookAuditOutcome::Warning;
            outcome.warnings.push(format!(
                "{source} command hook `{}` was cancelled",
                command.command
            ));
        } else if let Some(error) = run.spawn_error {
            record.outcome = HookAuditOutcome::SpawnError;
            outcome.warnings.push(format!(
                "{source} command hook `{}` failed to start: {error}",
                command.command
            ));
        } else if run.timed_out {
            record.outcome = HookAuditOutcome::Timeout;
            outcome.warnings.push(format!(
                "{source} command hook `{}` timed out after {}s and its process group was killed",
                command.command,
                command.timeout.as_secs_f32()
            ));
        } else if let Some(code @ (0 | 2)) = run.exit_code {
            let output_error = if run.stdout.truncated {
                Some("hook output exceeded its size limit")
            } else if run.stdout_invalid_utf8 {
                Some("hook stdout is not valid UTF-8")
            } else {
                None
            };
            if let Some(updated) =
                self.apply_command_output(outcome, state, &mut record, code, blocking, output_error)
            {
                *current_input = Some(updated.clone());
                *updated_input_out = Some(updated);
            }
        } else {
            record.outcome = HookAuditOutcome::Warning;
            let status = run.exit_code.map_or_else(
                || "was terminated by a signal".to_string(),
                |code| format!("exited with status {code}"),
            );
            let stderr = run.stderr.text.trim();
            let detail = if stderr.is_empty() {
                String::new()
            } else {
                format!(": {stderr}")
            };
            outcome.warnings.push(format!(
                "{source} command hook `{}` {status}{detail}",
                command.command
            ));
        }

        let failed = match record.outcome {
            HookAuditOutcome::Success | HookAuditOutcome::Blocked => false,
            HookAuditOutcome::Warning => run.cancelled || run.exit_code != Some(2),
            _ => true,
        };
        if blocking && failed {
            self.deny_hook_failure(outcome, warnings_start);
        }
        self.finish_run_record(&mut record, outcome, warnings_start);
        record
    }

    fn apply_command_output(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        record: &mut HookRunRecord,
        code: i32,
        blocking: bool,
        output_error: Option<&str>,
    ) -> Option<Value> {
        let parsed = parse_stdout(&record.stdout);
        let invalid = blocking
            .then_some(output_error)
            .flatten()
            .or_else(|| match &parsed {
                ParsedStdout::Json(json) if blocking => json.enforcement_error(outcome.event),
                ParsedStdout::InvalidJson { error, .. } if blocking || code == 0 => Some(error),
                ParsedStdout::Plain(_) if blocking => Some("expected a JSON object on stdout"),
                _ => None,
            });
        if let Some(error) = invalid {
            record.outcome = HookAuditOutcome::InvalidOutput;
            outcome.warnings.push(format!(
                "{} command hook `{}` produced invalid output: {error}",
                record.source, record.summary
            ));
            return None;
        }
        if code == 2 {
            return self.apply_command_exit_two(outcome, state, record, parsed, blocking);
        }
        match parsed {
            ParsedStdout::Json(json) => self.apply_json_output(
                outcome,
                state,
                record.source,
                &json,
                Some(&mut record.outcome),
                blocking,
            ),
            ParsedStdout::Plain(text) if outcome.event.plain_stdout_is_context() => {
                outcome.additional_context.push(text);
                None
            }
            _ => None,
        }
    }

    fn apply_command_exit_two(
        &self,
        outcome: &mut HookOutcome,
        state: &mut HookTurnState,
        record: &mut HookRunRecord,
        parsed: ParsedStdout,
        blocking: bool,
    ) -> Option<Value> {
        let source = record.source;
        if outcome.event == HookEvent::Notification {
            record.outcome = HookAuditOutcome::Warning;
            outcome.warnings.push(notification_exit_two_warning(
                source,
                &record.summary,
                &record.stderr,
            ));
            return None;
        }
        record.outcome = HookAuditOutcome::Blocked;
        let mut reason = record.stderr.trim().to_string();
        let updated = if let ParsedStdout::Json(json) = parsed {
            if reason.is_empty() {
                reason = exit_two_json_reason(&json, outcome.event).unwrap_or_default();
            }
            // 退出码 2 的决策优先，JSON 只贡献附加字段。
            self.apply_json_output(outcome, state, source, &json, None, blocking)
        } else {
            None
        };
        if reason.is_empty() {
            reason = "Blocked by hook".to_string();
        }
        if outcome.event.blocks_on_exit_two() {
            self.apply_handler_decision(
                outcome,
                state,
                source,
                HookDecision::Deny,
                Some(reason),
                blocking,
            );
        } else if outcome.event.feedback_on_exit_two() {
            outcome.model_feedback.push(reason);
        } else {
            outcome.warnings.push(format!(
                "{source} command hook `{}` returned exit code 2, which is not blocking for {}; ignored",
                record.summary, outcome.event
            ));
        }
        updated
    }
}

fn exit_two_json_reason(json: &HookJsonOutput, event: HookEvent) -> Option<String> {
    json.hook_specific_output
        .as_ref()
        .and_then(|specific| {
            if event == HookEvent::PermissionRequest {
                specific
                    .permission_request_decision()
                    .filter(|_| specific.matches_event(event))
                    .and_then(|(_, _, message)| message.map(str::to_owned))
            } else {
                specific.permission_decision_reason.clone()
            }
        })
        .or_else(|| json.reason.clone())
}
