//! A short status for the active turn. Use event kinds and counters only,
//! never private reasoning, arguments or provider error bodies.
use super::*;

#[derive(Default)]
pub(super) struct Progress {
    phase: &'static str,
    running: usize,
    calls: usize,
}

impl Progress {
    pub(super) fn update(&mut self, packet: &Value) {
        let kind = packet["type"].as_str().unwrap_or_default();
        let phase = match kind {
            "message_update" => match packet["assistantMessageEvent"]["type"].as_str() {
                Some("thinking_start" | "thinking_delta") => "正在思考",
                Some("text_start" | "text_delta") => "正在回复",
                Some("toolcall_start" | "toolcall_delta") => "准备工具",
                _ => return,
            },
            "tool_execution_start" => {
                self.running += 1;
                self.calls += 1;
                "执行工具"
            }
            "tool_execution_end" => {
                self.running = self.running.saturating_sub(1);
                "处理结果"
            }
            "compaction_start" => "整理上下文",
            "auto_retry_start" => "正在重试",
            "turn_start" | "compaction_end" => "等待模型",
            _ => return,
        };
        self.phase = phase;
    }

    pub(super) fn label(&self, width: usize) -> String {
        if width < 40 {
            return String::new();
        }
        if self.running > 0 {
            return format!("执行工具 × {}  ", self.running);
        }
        let phase = if self.phase.is_empty() {
            "正在处理"
        } else {
            self.phase
        };
        if width >= 68 && self.calls > 0 {
            format!("{phase}  ·  已调用 {} 次  ", self.calls)
        } else {
            format!("{phase}  ")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_exposes_only_the_stage_and_counts_parallel_tools() {
        let mut progress = Progress::default();
        progress.update(&json!({"type":"message_update","assistantMessageEvent":{
            "type":"thinking_delta","delta":"hidden"}}));
        assert_eq!(progress.label(80).trim(), "正在思考");
        for _ in 0..2 {
            progress.update(&json!({"type":"tool_execution_start"}));
        }
        progress.update(&json!({"type":"tool_execution_end"}));
        assert_eq!(progress.label(80).trim(), "执行工具 × 1");
        progress.update(&json!({"type":"tool_execution_end"}));
        progress.update(&json!({"type":"auto_retry_start","errorMessage":"secret"}));
        assert_eq!(progress.label(80).trim(), "正在重试  ·  已调用 2 次");
        assert!(progress.label(35).is_empty());
    }
}
