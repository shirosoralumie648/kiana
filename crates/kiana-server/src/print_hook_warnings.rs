//! `-p`（非 JSON 流模式）下钩子失败警告的 stderr 转发与合并。
//!
//! 同一回合内同一钩子反复失败时，第一次完整写 stderr，之后只累计次数；
//! 在 `agent_settled` 时若累计超过一次，再写一行汇总，避免刷屏。

use std::collections::BTreeMap;
use std::sync::Mutex;

use kiana_session::agent_session::AgentSessionEvent;

use crate::PrintErrorSink;

#[derive(Default)]
pub(crate) struct HookStderrGate {
    state: Mutex<GateState>,
}

#[derive(Default)]
struct GateState {
    /// key = (hook_event, message)，value = 自上次汇总以来累计的次数。
    seen: BTreeMap<(String, String), usize>,
    order: Vec<(String, String)>,
}

impl HookStderrGate {
    pub(crate) fn handle(&self, event: &AgentSessionEvent, errors: &dyn PrintErrorSink) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            AgentSessionEvent::HookNotification {
                message,
                hook_event,
                ..
            } if hook_event == "background_closeout" => {
                let summary = message
                    .lines()
                    .filter(|line| !line.starts_with("用 /tasks closeout"))
                    .collect::<Vec<_>>()
                    .join("\n");
                errors.write_line(&format!(
                    "{summary}\n非交互进程退出后不能在此进程选择收尾策略。"
                ));
            }
            AgentSessionEvent::HookNotification {
                message,
                level,
                hook_event,
            } if level == "warning" => {
                let key = (hook_event.clone(), message.clone());
                let count = state.seen.get(&key).copied().unwrap_or(0);
                if count == 0 {
                    errors.write_line(&format!("[hook {hook_event} warning] {message}"));
                    state.order.push(key.clone());
                }
                state.seen.insert(key, count + 1);
            }
            AgentSessionEvent::AgentSettled { .. } => {
                let mut extra_total = 0usize;
                for key in &state.order {
                    let count = state.seen.get(key).copied().unwrap_or(0);
                    if count > 1 {
                        extra_total += count - 1;
                    }
                }
                if extra_total > 0 {
                    errors.write_line(&format!(
                        "[hook warning] 本回合钩子反复失败已合并，另有 {extra_total} 次相同失败未逐条重复"
                    ));
                }
                state.seen.clear();
                state.order.clear();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct CollectSink(std::sync::Mutex<Vec<String>>);

    impl PrintErrorSink for CollectSink {
        fn write_line(&self, text: &str) {
            self.0.lock().unwrap().push(text.to_string());
        }
    }

    #[test]
    fn print_reports_closeout_and_its_noninteractive_limit() {
        let gate = HookStderrGate::default();
        let sink = CollectSink::default();
        gate.handle(
            &AgentSessionEvent::HookNotification {
                message: "后台任务仍可能产生费用\n用 /tasks closeout finish 选择。".into(),
                level: "info".into(),
                hook_event: "background_closeout".into(),
            },
            &sink,
        );
        let lines = sink.0.lock().unwrap();
        assert!(lines[0].contains("仍可能产生费用"));
        assert!(lines[0].contains("不能在此进程选择"));
        assert!(!lines[0].contains("用 /tasks closeout finish"));
    }

    #[test]
    fn twenty_repeated_failures_emit_at_most_two_stderr_lines() {
        let gate = HookStderrGate::default();
        let sink = CollectSink::default();
        for _ in 0..20 {
            gate.handle(
                &AgentSessionEvent::HookNotification {
                    message: "project command hook `sh ./x.sh` timed out after 1s".to_string(),
                    level: "warning".to_string(),
                    hook_event: "PreToolUse".to_string(),
                },
                &sink,
            );
        }
        gate.handle(&AgentSessionEvent::AgentSettled { aborted: false }, &sink);
        // 复制出来再看：拿着锁再发一条会把自己锁死。
        let lines = sink.0.lock().unwrap().clone();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("PreToolUse") && lines[0].contains("timed out after 1s"));
        assert!(lines[1].contains("19"));

        // 正常 info 通知不写 stderr。
        gate.handle(
            &AgentSessionEvent::HookNotification {
                message: "ok".to_string(),
                level: "info".to_string(),
                hook_event: "PreToolUse".to_string(),
            },
            &sink,
        );
        assert_eq!(sink.0.lock().unwrap().len(), 2);
    }
}
