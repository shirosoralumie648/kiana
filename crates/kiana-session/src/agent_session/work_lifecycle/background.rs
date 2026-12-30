//! 记录后台任务与执行者的关联，将后台终态映射为所属 Work 的运行结果。

use super::*;

impl AgentSession {
    pub(crate) fn record_worker_link(&self, link: &crate::subagent::SubagentLink) {
        self.with_session_manager_mut(|manager| {
            if manager.get_session_id() == link.parent_session_id
                && let Err(error) = crate::subagent::record_spawn_in_parent(manager, link)
            {
                self.record_continuity_diagnostic(format!("cannot record worker link: {error}"));
            }
        });
    }

    /// 把 Work 账本的权威终态映射成后台 attempt 的 `TaskOutcome`。
    ///
    /// 后台 task 记录不是权威状态：它只承载本次 attempt 的输出与通知。映射必须
    /// 覆盖 `WorkTerminal` 的全部变体，`Suspended`/`Skipped` 没有对应的 task 状态，
    /// 按失败上报并保留原因。
    pub(in crate::agent_session) fn background_task_outcome(
        result: &crate::subagent::WorkResult,
    ) -> crate::background::TaskOutcome {
        use crate::background::{BackgroundTaskStatus, TaskOutcome, TaskUsage};
        use crate::subagent::WorkTerminal;

        let (status, reason, exit_code) = match &result.terminal {
            WorkTerminal::Success { .. } => (BackgroundTaskStatus::Completed, None, Some(0)),
            // 崩溃恢复落定的 Work 与 `recovery=fail` 共用 `Failed` 变体，靠
            // `stopReason=interrupted` 区分。后台 attempt 应报 Interrupted，而不是
            // 普通 Failed——两者在面板与通知里的恢复语义不同。
            WorkTerminal::Failed {
                stop_reason: Some(reason),
                ..
            } if reason == "interrupted" => (
                BackgroundTaskStatus::Interrupted,
                Some("process_lost".to_string()),
                None,
            ),
            WorkTerminal::Failed { error, .. } => {
                (BackgroundTaskStatus::Failed, Some(error.clone()), None)
            }
            WorkTerminal::Cancelled { reason } => (
                BackgroundTaskStatus::Cancelled,
                Some(reason.clone().unwrap_or_else(|| "cancelled".to_string())),
                None,
            ),
            WorkTerminal::TimedOut { reason } => {
                (BackgroundTaskStatus::TimedOut, reason.clone(), None)
            }
            WorkTerminal::Suspended { reason } => {
                (BackgroundTaskStatus::Failed, Some(reason.clone()), None)
            }
            WorkTerminal::Skipped { reason } => {
                (BackgroundTaskStatus::Failed, Some(reason.clone()), None)
            }
        };
        let output = match &result.terminal {
            WorkTerminal::Success {
                output: Some(value),
            } => format!(
                "{}\n",
                kiana_json::stringify(&kiana_json::normalize_numbers(value.clone()))
            ),
            _ => String::new(),
        };
        TaskOutcome {
            status,
            reason,
            exit_code,
            output,
            usage: TaskUsage {
                input_tokens: result.usage.input_tokens,
                output_tokens: result.usage.output_tokens,
                total_tokens: result.usage.total_tokens,
            },
            verification: None,
            acceptance: result
                .acceptance
                .as_ref()
                .map(|acceptance| acceptance.report.clone()),
        }
    }

    /// 后台 attempt 已随进程丢失、但 Work 仍可能被显式恢复时写入的 task 终态。
    pub(in crate::agent_session) fn background_attempt_never_started()
    -> crate::background::TaskOutcome {
        crate::background::TaskOutcome {
            status: crate::background::BackgroundTaskStatus::Interrupted,
            reason: Some("never_started".to_string()),
            exit_code: None,
            output: String::new(),
            usage: crate::background::TaskUsage::default(),
            verification: None,
            acceptance: None,
        }
    }

    pub(in crate::agent_session) fn background_attempt_interrupted()
    -> crate::background::TaskOutcome {
        crate::background::TaskOutcome {
            status: crate::background::BackgroundTaskStatus::Interrupted,
            reason: Some("process_lost".to_string()),
            exit_code: None,
            output: String::new(),
            usage: crate::background::TaskUsage::default(),
            verification: None,
            acceptance: None,
        }
    }
}

/// 保留已分配的 Run 身份，不为未启动的 Worker 写会话链接或执行证据。
pub(super) fn cancelled_before_launch(
    request: &crate::subagent::WorkRequest,
    parent: &str,
    worker_ids: &[String],
) -> crate::subagent::SubagentRunOutcome {
    use crate::subagent::{
        SubagentLink, SubagentRunOutcome, SubagentTerminal, SubagentTerminalState,
    };
    SubagentRunOutcome {
        terminal: SubagentTerminalState::with_terminal(SubagentTerminal::Cancelled, None),
        execution: None,
        messages: Vec::new(),
        usage: Default::default(),
        receipts: Vec::new(),
        receipt_scopes: Vec::new(),
        output: None,
        acceptance: None,
        session_file: None,
        isolation: None,
        link: SubagentLink::new(
            parent,
            worker_ids.first().unwrap_or(&request.run_id.0).as_str(),
            request.run_id.0.clone(),
            request.profile.clone(),
            request.depth,
        ),
        review_gate: None,
    }
}
