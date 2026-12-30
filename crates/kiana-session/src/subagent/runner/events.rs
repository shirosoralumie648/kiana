//! 监听子代理事件，将工具回合收尾和共享预算停止原因反馈给执行器。

use super::*;
use kiana_agent_core::agent::{AgentListener, Subscription};
use kiana_agent_core::types::AgentEvent;

pub(super) fn subscribe(agent: &Agent, runtime: &Arc<SubagentRuntime>) -> Subscription {
    let weak = agent.downgrade();
    runtime.notify_agent_ready(weak.clone());
    let listener_runtime = Arc::clone(runtime);
    let listener: AgentListener = Arc::new(move |event, _signal| {
        let runtime = Arc::clone(&listener_runtime);
        let agent = weak.clone();
        Box::pin(async move {
            match event {
                AgentEvent::TurnStart => {
                    // 宿主可能在事件到达前已经 timeout()/fail()（例如外部取消）；
                    // 终态已定时继续跑只会产生归属不明的消息。
                    if runtime.record_turn() || runtime.terminal().is_some() {
                        agent.abort();
                    }
                }
                AgentEvent::MessageEnd { message } => {
                    // 落盘失败不能静默：in-memory transcript 仍有消息，但磁盘上的
                    // 子会话会缺条目；标记失败并中止，交给宿主重试/诊断。
                    if let Err(error) = runtime.append_message_if_new(message) {
                        runtime.fail(format!("failed to persist subagent transcript: {error}"));
                        agent.abort();
                    }
                }
                AgentEvent::TurnEnd { message, .. } => {
                    if let Some(assistant) = message.as_assistant() {
                        // 防死循环硬停后，`MessageEnd` 落盘的 assistant 还是 `toolUse`；
                        // 用 `TurnEnd` 的终态版本原位替换，transcript 与终态保持一致。
                        if assistant.raw_stop_reason.as_deref() == Some("loopDetected") {
                            let _ = runtime.replace_last_assistant_message(message.clone());
                        }
                        if runtime.record_usage(&assistant.usage)
                            || record_shared_budget_stop(&runtime, assistant.stop_reason)
                        {
                            agent.abort();
                        }
                    }
                }
                _ => {}
            }
        })
    });
    agent.subscribe(listener)
}

pub(super) fn record_shared_budget_stop(runtime: &SubagentRuntime, reason: StopReason) -> bool {
    let reason = match reason {
        StopReason::TurnCapped => SubagentStopReason::TurnCapped,
        StopReason::TokenCapped => SubagentStopReason::TokenCapped,
        StopReason::CostCapped => SubagentStopReason::CostCapped,
        StopReason::TimeCapped => SubagentStopReason::TimeCapped,
        _ => return false,
    };
    runtime.try_set_terminal(
        SubagentTerminalState::failed(format!("session budget exhausted ({})", reason.as_str()))
            .with_stop_reason(reason)
            .with_usage(runtime.usage_snapshot()),
    );
    true
}
pub(super) fn finish_tool_turn(runtime: &SubagentRuntime) {
    if let Some(budget) = &runtime.parent().shared_budget {
        let stopped = budget
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stop_reason();
        if let Some(reason) = stopped {
            record_shared_budget_stop(runtime, reason.stop_reason());
        }
    }
}
