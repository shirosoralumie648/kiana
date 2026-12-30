//! 驱动单次 Agent 运行，协调终态消息、错误事件和运行守卫。
//! 预算和循环保护可能晚于模型结束事件生效，仅回填标识匹配的最后一条助手消息。

use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantRole, Message, StopReason, TextContent,
    TextKind,
};
use tokio_util::sync::CancellationToken;

use super::{Agent, AgentError, RunExecutor, RunGuard, lock, now_ms};
use crate::agent_loop::LOOP_STOP_REASON;
use crate::types::{AgentEvent, AgentMessage};

/// Reconcile terminal metadata decided after the provider's MessageEnd event.
pub fn sync_terminal_metadata(messages: &mut [AgentMessage], turn_end: &AgentMessage) {
    let Some(assistant) = turn_end.as_assistant() else {
        return;
    };
    if assistant.stop_reason != StopReason::TimeCapped
        && assistant.raw_stop_reason.as_deref() != Some(LOOP_STOP_REASON)
    {
        return;
    }
    if let Some(AgentMessage::Standard(Message::Assistant(stored))) = messages
        .iter_mut()
        .rfind(|message| message.as_assistant().is_some())
        && stored.timestamp == assistant.timestamp
        && stored.provider == assistant.provider
        && stored.model == assistant.model
        && stored.response_id == assistant.response_id
    {
        stored.stop_reason = assistant.stop_reason;
        stored
            .raw_stop_reason
            .clone_from(&assistant.raw_stop_reason);
        stored.error_message.clone_from(&assistant.error_message);
        // record_loop_diagnostic appends one item after MessageEnd. Earlier
        // diagnostics may have been edited or removed by an extension.
        if assistant.raw_stop_reason.as_deref() == Some(LOOP_STOP_REASON)
            && let Some(stop) = assistant
                .diagnostics
                .as_ref()
                .and_then(|items| items.last())
            && stop.kind == "kiana_loop_stop"
        {
            let diagnostics = stored.diagnostics.get_or_insert_with(Vec::new);
            if !diagnostics.contains(stop) {
                diagnostics.push(stop.clone());
            }
        }
    }
}

impl Agent {
    /// 在独立任务中执行已登记的运行。执行器失败且仍需发送终态时才合成失败消息。
    /// 守卫和任务一起移动，即便任务在第一次轮询前就被丢弃，也能释放运行占用。
    pub(super) async fn execute_run(
        &self,
        signal: CancellationToken,
        executor: RunExecutor,
        mut guard: RunGuard,
    ) -> Result<(), AgentError> {
        // Only synthesize a failure turn if the run still owns its terminal event.
        let result = match executor(signal.clone()).await {
            Ok(()) => Ok(()),
            Err(message) => {
                let emitted_agent_end = lock(&self.inner.active_run)
                    .as_ref()
                    .is_some_and(|run| run.id == guard.run_id && run.emitted_agent_end);
                if emitted_agent_end {
                    Ok(())
                } else {
                    self.handle_run_failure(message, signal.is_cancelled())
                        .await
                }
            }
        };
        // 手动清理后解除 guard，避免 Drop 时重复执行 finish_run。
        self.finish_run(guard.run_id);
        guard.armed = false;
        result
    }

    /// `handleRunFailure(error, aborted)`：合成 assistant 失败消息并发出完整生命周期事件。
    ///
    /// 事件序列固定为 `message_start` → `message_end` → `turn_end` → `agent_end`，不带
    /// `agent_start` / `turn_start`：失败可能发生在 `agent_start` 之前——`run_agent_loop_continue`
    /// 的前置校验失败时，executor 在发出任何事件前就返回（见 `agent_loop.rs` 的
    /// `validate_continue`），此时 run 内没有任何前序事件；其余路径循环已发过 `agent_start`。
    /// 这里只补 TS `handleRunFailure` 的收尾事件。
    ///
    /// 失败消息的字段：空的文本内容块、模型信息取自当前 `state.model`、零用量、
    /// `stopReason` 按 `aborted` 取 `"aborted"` 或 `"error"`、错误文本放在 `errorMessage`、
    /// `timestamp` 取当前时间；`agent_end` 只带这一条消息，而不是完整 transcript。
    ///
    /// 这些事件同样经过 `process_events`，因此失败消息会被追加进 `state.messages`，
    /// 并在 `turn_end` 时把 `errorMessage` 写进 `state.error_message`。
    async fn handle_run_failure(&self, error: String, aborted: bool) -> Result<(), AgentError> {
        let model = self.model();
        let failure_message = AgentMessage::Standard(Message::Assistant(AssistantMessage {
            role: AssistantRole::Assistant,
            content: vec![AssistantContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: String::new(),
                text_signature: None,
            })],
            api: model.api.clone(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            usage: Default::default(),
            stop_reason: if aborted {
                StopReason::Aborted
            } else {
                StopReason::Error
            },
            error_message: Some(error),
            timestamp: now_ms(),
            ..Default::default()
        }));

        self.process_events(
            AgentEvent::MessageStart {
                message: failure_message.clone(),
            },
            None,
        )
        .await?;
        self.process_events(
            AgentEvent::MessageEnd {
                message: failure_message.clone(),
            },
            None,
        )
        .await?;
        self.process_events(
            AgentEvent::TurnEnd {
                message: failure_message.clone(),
                tool_results: Vec::new(),
            },
            None,
        )
        .await?;
        self.process_events(
            AgentEvent::AgentEnd {
                messages: vec![failure_message],
            },
            None,
        )
        .await?;
        Ok(())
    }
}
