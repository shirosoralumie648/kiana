//! A short status for the active turn. Use event kinds and counters only,
//! never private reasoning, arguments or provider error bodies.
use super::*;

const IDLE_AFTER: Duration = Duration::from_secs(20);

/// 本轮长时间没有新内容时提醒一次；用户选择继续等后不再重复打扰。
#[derive(Default)]
pub(super) struct Idle {
    last: Option<Instant>,
    snoozed: bool,
}

impl Idle {
    pub(super) fn touch(&mut self, now: Instant) {
        self.last = Some(now);
        self.snoozed = false;
    }

    pub(super) fn snooze(&mut self, now: Instant) {
        self.last = Some(now);
        self.snoozed = true;
    }

    pub(super) fn reset(&mut self) {
        self.last = None;
        self.snoozed = false;
    }

    pub(super) fn reminder(&self, now: Instant) -> Option<&'static str> {
        if self.snoozed {
            return None;
        }
        let last = self.last?;
        (now.saturating_duration_since(last) >= IDLE_AFTER).then_some("已经 20 秒没有新内容")
    }
}

#[derive(Default)]
pub(super) struct Progress {
    phase: &'static str,
    retry: Option<String>,
    running: usize,
    calls: usize,
    hook_running: usize,
    hook_wait: Option<String>,
}

impl Progress {
    pub(super) fn update(&mut self, packet: &Value) {
        let kind = packet["type"].as_str().unwrap_or_default();
        match kind {
            "hook_started" => {
                self.hook_running += 1;
                let label = packet["statusMessage"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        let event = packet["hookEvent"].as_str().unwrap_or("hook");
                        format!("{event} 钩子")
                    });
                self.hook_wait = Some(format!("正在等钩子 {label}"));
                return;
            }
            "hook_finished" => {
                self.hook_running = self.hook_running.saturating_sub(1);
                if self.hook_running == 0 {
                    self.hook_wait = None;
                }
                return;
            }
            _ => {}
        }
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
            "compaction_start" => "正在压缩上下文…",
            "auto_retry_start" => {
                self.retry = Some(kiana_core::provider_diagnostic::retry(
                    packet["errorMessage"].as_str().unwrap_or_default(),
                    packet["attempt"].as_u64().unwrap_or(1),
                    packet["delayMs"].as_u64().unwrap_or_default(),
                ));
                self.phase = "正在重试";
                return;
            }
            "turn_start" | "compaction_end" => "等待模型",
            "fallback_model_switched" => {
                self.retry = None;
                self.phase = "等待模型";
                return;
            }
            _ => return,
        };
        self.retry = None;
        self.phase = phase;
    }

    pub(super) fn label(&self, width: usize) -> String {
        if width < 40 {
            return String::new();
        }
        if self.hook_running > 0
            && let Some(wait) = &self.hook_wait
        {
            return format!("{wait}  ");
        }
        if let Some(label) = &self.retry {
            return format!("{label}  ");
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

impl Ui {
    pub(super) fn idle_reminder(&self) -> Option<&'static str> {
        self.events
            .active()
            .then(|| self.idle.reminder(Instant::now()))
            .flatten()
    }

    pub(super) fn idle_wait(&mut self) {
        self.idle.snooze(Instant::now());
    }

    pub(super) async fn idle_retry(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        if !self.events.active() {
            return self.retry_turn(rpc).await;
        }
        self.queue.pause();
        self.idle.snooze(Instant::now());
        self.interrupt();
        self.after_abort = Some(AfterAbort::Retry);
        self.notice = "正在停止当前请求，随后重试…".into();
        Ok(())
    }

    pub(super) async fn idle_model(&mut self, rpc: &mut Rpc) -> Result<(), String> {
        if !self.events.active() {
            return self.command(rpc, "/model").await;
        }
        self.queue.pause();
        self.idle.snooze(Instant::now());
        self.interrupt();
        self.after_abort = Some(AfterAbort::Model);
        self.notice = "正在停止当前请求，随后选择模型…".into();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_reminder_waits_twenty_seconds_and_can_be_snoozed() {
        let start = Instant::now();
        let mut idle = Idle::default();
        idle.touch(start);
        assert!(idle.reminder(start + Duration::from_secs(19)).is_none());
        assert_eq!(
            idle.reminder(start + Duration::from_secs(20)),
            Some("已经 20 秒没有新内容")
        );
        idle.snooze(start + Duration::from_secs(20));
        assert!(idle.reminder(start + Duration::from_secs(40)).is_none());
        idle.touch(start + Duration::from_secs(41));
        assert_eq!(
            idle.reminder(start + Duration::from_secs(61)),
            Some("已经 20 秒没有新内容")
        );
        idle.reset();
        assert!(idle.reminder(start + Duration::from_secs(100)).is_none());
    }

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
        progress.update(&json!({"type":"auto_retry_start","attempt":2,"delayMs":1200,"errorMessage":"429: secret"}));
        assert_eq!(
            progress.label(80).trim(),
            "上游限流，正在第 2 次重试，约 2 秒后再请求"
        );
        assert!(progress.label(35).is_empty());
    }

    #[test]
    fn long_running_hook_shows_waiting_label_until_finished() {
        let mut progress = Progress::default();
        progress.update(&json!({"type":"hook_started","hookEvent":"PreToolUse","statusMessage":"running linters"}));
        assert_eq!(progress.label(80).trim(), "正在等钩子 running linters");
        progress.update(&json!({"type":"hook_started","hookEvent":"PostToolUse"}));
        progress.update(&json!({"type":"hook_finished","hookEvent":"PreToolUse"}));
        assert!(progress.label(80).contains("正在等钩子 PostToolUse 钩子"));
        progress.update(&json!({"type":"hook_finished","hookEvent":"PostToolUse"}));
        assert!(!progress.label(80).contains("正在等钩子"));
    }
}
