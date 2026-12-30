//! 运行时性能指标：Kiana 自身耗时、空闲 CPU 与请求摘要缓存。
//!
//! 这些指标只用于 `/status` 文本展示，不进入持久化格式、`SessionStats` 或
//! `/status --json`。摘要缓存按消息前缀增量维护，且每次都会回放工具名并与旧
//! `dispatch_digest` 保持逐字节等价。

use std::collections::HashSet;

use indexmap::IndexMap;
use kiana_ai::types::Message;
use serde_json::Value;
use sha2::{Digest, Sha256};
use web_time::{Duration, Instant};

use crate::session_telemetry::SessionTelemetry;
use crate::types::{AgentEvent, AgentMessage};

#[path = "runtime_metrics_message_eq.rs"]
mod message_eq;
use message_eq::same_message;

/// 对外暴露的运行时指标快照。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuntimeMetricsSnapshot {
    /// 已记录的 Kiana 自身耗时样本数。
    pub own_time_samples: u64,
    /// 第一个样本（毫秒）。
    pub first_ms: Option<f64>,
    /// 最近一个样本（毫秒）。
    pub latest_ms: Option<f64>,
    /// 最大样本（毫秒）。
    pub max_ms: Option<f64>,
    /// 最近一次空闲窗口的单核 CPU 百分比。
    pub idle_cpu_percent: Option<f64>,
}

const WINDOW: usize = 20;

/// 两个互不重叠的自身耗时窗口，各取 20 步。
#[derive(Debug, Clone, Copy)]
pub struct OwnTimeMedians {
    pub first_ms: f64,
    pub last_ms: f64,
}

fn median(mut samples: [f64; WINDOW]) -> f64 {
    samples.sort_unstable_by(f64::total_cmp);
    samples[WINDOW / 2 - 1].midpoint(samples[WINDOW / 2])
}

#[derive(Debug, Default)]
pub(crate) struct RuntimeMetricsState {
    pending_start: Option<Instant>,
    active_tools: HashSet<String>,
    tool_active_since: Option<Instant>,
    tool_active: Duration,
    own_time_samples: u64,
    first_window: [f64; WINDOW],
    last_window: [f64; WINDOW],
    first_ms: Option<f64>,
    latest_ms: Option<f64>,
    max_ms: Option<f64>,
    idle_cpu_percent: Option<f64>,
    digest: WireDigestCaches,
}

impl RuntimeMetricsState {
    fn reset_tools(&mut self) {
        self.active_tools.clear();
        self.tool_active_since = None;
        self.tool_active = Duration::ZERO;
    }

    fn observe_event_at(&mut self, event: &AgentEvent, now: Instant) {
        match event {
            AgentEvent::AgentStart => {
                self.pending_start = None;
                self.reset_tools();
            }
            AgentEvent::MessageEnd {
                message: AgentMessage::Standard(Message::Assistant(_)),
            } => {
                self.pending_start = Some(now);
                self.reset_tools();
            }
            AgentEvent::ToolExecutionStart { tool_call_id, .. } => {
                if self.pending_start.is_some() {
                    if self.active_tools.is_empty() {
                        self.tool_active_since = Some(now);
                    }
                    self.active_tools.insert(tool_call_id.clone());
                }
            }
            AgentEvent::ToolExecutionEnd {
                tool_call_id,
                duration_ms,
                ..
            } => {
                if self.pending_start.is_some() {
                    if self.active_tools.remove(tool_call_id) {
                        if self.active_tools.is_empty()
                            && let Some(since) = self.tool_active_since.take()
                        {
                            self.tool_active += now.saturating_duration_since(since);
                        }
                    } else if let Some(ms) = duration_ms {
                        self.tool_active += Duration::from_secs_f64(ms.max(0.0) / 1000.0);
                    }
                }
            }
            AgentEvent::AgentEnd { .. } => {
                // 用户空闲不能算进 Kiana 自身耗时：丢弃未完成的样本。
                self.pending_start = None;
                self.reset_tools();
            }
            _ => {}
        }
    }

    fn request_sent_at(&mut self, now: Instant) {
        if let Some(start) = self.pending_start.take() {
            let mut active = self.tool_active;
            if let Some(since) = self.tool_active_since.take() {
                active += now.saturating_duration_since(since);
            }
            let elapsed = now.saturating_duration_since(start);
            let own_ms = elapsed.saturating_sub(active).as_secs_f64() * 1000.0;
            let slot = (self.own_time_samples % WINDOW as u64) as usize;
            if self.own_time_samples < WINDOW as u64 {
                self.first_window[slot] = own_ms;
            } else {
                self.last_window[slot] = own_ms;
            }
            self.own_time_samples += 1;
            if self.first_ms.is_none() {
                self.first_ms = Some(own_ms);
            }
            self.latest_ms = Some(own_ms);
            self.max_ms = Some(self.max_ms.map_or(own_ms, |max| max.max(own_ms)));
        }
        self.reset_tools();
    }

    fn medians(&self) -> Option<OwnTimeMedians> {
        (self.own_time_samples >= (2 * WINDOW) as u64).then(|| OwnTimeMedians {
            first_ms: median(self.first_window),
            last_ms: median(self.last_window),
        })
    }

    fn snapshot(&self) -> RuntimeMetricsSnapshot {
        RuntimeMetricsSnapshot {
            own_time_samples: self.own_time_samples,
            first_ms: self.first_ms,
            latest_ms: self.latest_ms,
            max_ms: self.max_ms,
            idle_cpu_percent: self.idle_cpu_percent,
        }
    }
}

impl SessionTelemetry {
    /// 把一个 agent 事件喂给运行时指标跟踪器。
    pub fn record_runtime_event(&self, event: &AgentEvent) {
        let mut state = self
            .runtime_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.observe_event_at(event, Instant::now());
    }

    /// 在请求真正发出前调用：结算上一个 assistant 回答到现在的自身耗时。
    pub fn record_request_sent(&self) {
        let mut state = self
            .runtime_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.request_sent_at(Instant::now());
    }

    /// 记录一个空闲窗口内的单核 CPU 百分比。
    pub fn record_idle_cpu_percent(&self, percent: f64) {
        if !percent.is_finite() {
            return;
        }
        let mut state = self
            .runtime_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.idle_cpu_percent = Some(percent.max(0.0));
    }

    /// 运行时指标快照。
    pub fn runtime_metrics(&self) -> RuntimeMetricsSnapshot {
        self.runtime_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .snapshot()
    }

    /// 同一时刻的运行时快照与中位数。仅在读取时对窗口副本排序。
    pub fn runtime_metrics_with_medians(&self) -> (RuntimeMetricsSnapshot, Option<OwnTimeMedians>) {
        let state = self
            .runtime_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (state.snapshot(), state.medians())
    }

    /// 用增量缓存计算 wire digest；结果与 [`wire_digest_uncached`] 逐字节一致。
    pub fn wire_digest_cached(&self, messages: &[Message]) -> String {
        let mut state = self
            .runtime_metrics
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.digest.digest(messages)
    }
}

/// 两个有界槽分别保留交替出现的准备前和转换后上下文。
#[derive(Debug, Default)]
struct WireDigestCaches {
    slots: [WireDigestCache; 2],
    last_used: usize,
}

impl WireDigestCaches {
    fn digest(&mut self, messages: &[Message]) -> String {
        let recent = self.last_used;
        let recent_common = self.slots[recent].common_prefix(messages);
        if recent_common == messages.len() && self.slots[recent].prefixes.len() == messages.len() {
            return self.slots[recent].digest_with_common(messages, recent_common);
        }

        let other = 1 - recent;
        let other_common = self.slots[other].common_prefix(messages);
        let index = if other_common == messages.len()
            && self.slots[other].prefixes.len() == messages.len()
        {
            other
        } else if self.slots[recent].prefixes.is_empty() {
            recent
        } else if self.slots[other].prefixes.is_empty()
            || (recent_common == 0 && other_common == 0)
            || other_common > recent_common
        {
            other
        } else if recent_common > other_common {
            recent
        } else {
            0
        };
        self.last_used = index;
        let common = if index == recent {
            recent_common
        } else {
            other_common
        };
        self.slots[index].digest_with_common(messages, common)
    }
}

/// 缓存规范 JSON 中每个消息前缀的 SHA-256 状态，追加时只处理新消息。
#[derive(Debug, Default)]
struct WireDigestCache {
    prefixes: Vec<(Message, Sha256)>,
    #[cfg(test)]
    serializations: usize,
    #[cfg(test)]
    tool_scans: usize,
    tools: Vec<String>,
    tools_json: String,
    digest: Option<String>,
}

impl WireDigestCache {
    fn common_prefix(&self, messages: &[Message]) -> usize {
        self.prefixes
            .iter()
            .zip(messages)
            .take_while(|((cached, _), current)| same_message(cached, current))
            .count()
    }

    #[cfg(test)]
    fn digest(&mut self, messages: &[Message]) -> String {
        let common = self.common_prefix(messages);
        self.digest_with_common(messages, common)
    }

    fn digest_with_common(&mut self, messages: &[Message], common: usize) -> String {
        if common == self.prefixes.len()
            && common == messages.len()
            && let Some(digest) = &self.digest
        {
            return digest.clone();
        }
        if common != self.prefixes.len() || common != messages.len() {
            self.prefixes.truncate(common);
            self.digest = None;
        }
        let mut hasher = match self.prefixes.last() {
            Some((_, prefix)) => prefix.clone(),
            None => {
                let mut hasher = Sha256::new();
                hasher.update(b"{\"messages\":[");
                hasher
            }
        };
        for message in &messages[common..] {
            #[cfg(test)]
            {
                self.serializations += 1;
            }
            let value = serde_json::to_value(message).unwrap_or(Value::Null);
            let text = kiana_json::stringify(&kiana_json::normalize_numbers(value));
            if !self.prefixes.is_empty() {
                hasher.update(b",");
            }
            hasher.update(text.as_bytes());
            self.prefixes.push((message.clone(), hasher.clone()));
        }
        #[cfg(test)]
        {
            self.tool_scans += 1;
        }
        let tools = current_tool_names(messages);
        if tools != self.tools || self.tools_json.is_empty() {
            let value = Value::Array(tools.iter().cloned().map(Value::String).collect());
            self.tools_json = kiana_json::stringify(&kiana_json::normalize_numbers(value));
            self.tools = tools;
            self.digest = None;
        }
        if let Some(digest) = &self.digest {
            return digest.clone();
        }
        hasher.update(b"],\"tools\":");
        hasher.update(self.tools_json.as_bytes());
        hasher.update(b"}");
        let digest = hex::encode(hasher.finalize());
        self.digest = Some(digest.clone());
        digest
    }
}

fn current_tool_names(messages: &[Message]) -> Vec<String> {
    let mut tools: IndexMap<String, ()> = IndexMap::new();
    for message in messages {
        let Message::System(system) = message else {
            continue;
        };
        for tool in system.tools_removed.iter().flatten() {
            tools.shift_remove(&tool.name);
        }
        for tool in system.tools_added.iter().flatten() {
            tools.insert(tool.name.clone(), ());
        }
    }
    tools.into_keys().collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

/// 无缓存的 wire digest，供一次性调用与等价性测试使用。
pub fn wire_digest_uncached(messages: &[Message]) -> String {
    let payload = serde_json::json!({
        "messages": messages,
        "tools": current_tool_names(messages),
    });
    let text = kiana_json::stringify(&kiana_json::normalize_numbers(payload));
    sha256_hex(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiana_ai::types::{AssistantMessage, AssistantRole};

    fn assistant() -> AgentMessage {
        AgentMessage::Standard(Message::Assistant(AssistantMessage {
            role: AssistantRole::Assistant,
            content: Vec::new(),
            api: "test".into(),
            provider: "test".into(),
            model: "test".into(),
            response_model: None,
            response_id: None,
            provider_thinking_level: None,
            thinking_level: None,
            diagnostics: None,
            usage: Default::default(),
            stop_reason: kiana_ai::types::StopReason::Stop,
            deferred: None,
            error_message: None,
            raw_stop_reason: None,
            end_turn: None,
            timestamp: 1,
            duration_ms: None,
        }))
    }

    fn tool_start(id: &str) -> AgentEvent {
        AgentEvent::ToolExecutionStart {
            tool_call_id: id.into(),
            tool_name: "read".into(),
            args: Value::Null,
        }
    }

    fn tool_end(id: &str) -> AgentEvent {
        AgentEvent::ToolExecutionEnd {
            tool_call_id: id.into(),
            tool_name: "read".into(),
            result: Value::Null,
            is_error: false,
            duration_ms: Some(1.0),
        }
    }

    #[test]
    fn own_time_subtracts_parallel_tool_union_and_keeps_samples() {
        let base = Instant::now();
        let mut state = RuntimeMetricsState::default();
        state.observe_event_at(
            &AgentEvent::MessageEnd {
                message: assistant(),
            },
            base,
        );
        state.observe_event_at(&tool_start("a"), base + Duration::from_millis(10));
        state.observe_event_at(&tool_start("b"), base + Duration::from_millis(20));
        state.observe_event_at(&tool_end("a"), base + Duration::from_millis(30));
        state.observe_event_at(&tool_end("b"), base + Duration::from_millis(50));
        state.request_sent_at(base + Duration::from_millis(100));
        let snap = state.snapshot();
        assert_eq!(snap.own_time_samples, 1);
        assert!((snap.first_ms.unwrap() - 60.0).abs() < 0.01, "{snap:?}");
        assert_eq!(snap.latest_ms, snap.first_ms);
        assert_eq!(snap.max_ms, snap.first_ms);
    }

    #[test]
    fn own_time_medians_require_disjoint_windows_and_follow_the_last_twenty() {
        let mut state = RuntimeMetricsState::default();
        let mut base = Instant::now();
        for step in 1..=161 {
            state.observe_event_at(
                &AgentEvent::MessageEnd {
                    message: assistant(),
                },
                base,
            );
            state.observe_event_at(&tool_start("read"), base);
            base += Duration::from_millis(step);
            state.observe_event_at(&tool_end("read"), base);
            base += Duration::from_millis(step);
            state.request_sent_at(base);
            if step < 40 {
                assert!(state.medians().is_none());
            } else {
                let medians = state.medians().unwrap();
                assert!((medians.first_ms - 10.5).abs() < 0.001);
                assert!((medians.last_ms - (step as f64 - 9.5)).abs() < 0.001);
            }
        }
    }

    #[test]
    fn first_request_agent_end_and_internal_requests_do_not_record() {
        let base = Instant::now();
        let mut state = RuntimeMetricsState::default();
        state.request_sent_at(base);
        assert_eq!(state.snapshot().own_time_samples, 0);
        state.observe_event_at(
            &AgentEvent::MessageEnd {
                message: assistant(),
            },
            base,
        );
        state.observe_event_at(
            &AgentEvent::AgentEnd { messages: vec![] },
            base + Duration::from_millis(5),
        );
        state.request_sent_at(base + Duration::from_millis(50));
        assert_eq!(state.snapshot().own_time_samples, 0);
    }
}

#[cfg(test)]
#[path = "runtime_metrics_digest_tests.rs"]
mod digest_tests;
