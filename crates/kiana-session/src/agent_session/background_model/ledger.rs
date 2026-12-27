//! 后台小模型用量台账：按本地日期分桶，落盘到 `agent_dir()/background-usage/<safe-session-id>.json`。

use super::*;
use kiana_ai::types::Usage;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub(super) const LEDGER_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BackgroundTaskUsage {
    pub operation: String,
    pub requests: u64,
    pub successes: u64,
    pub failures: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BackgroundUsageSummary {
    pub date: String,
    pub models: Vec<String>,
    pub requests: u64,
    pub successes: u64,
    pub failures: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
    pub duration_ms: u64,
    pub tasks: Vec<BackgroundTaskUsage>,
    pub sessions: usize,
    pub all_requests: u64,
    pub all_total_tokens: u64,
    pub all_cost_usd: f64,
    pub main_cost_usd: f64,
}

impl BackgroundUsageSummary {
    pub(crate) fn to_json(&self, setting: &str) -> JsonValue {
        json!({
            "date": self.date,
            "setting": setting,
            "models": self.models,
            "requests": self.requests,
            "successes": self.successes,
            "failures": self.failures,
            "inputTokens": self.input_tokens,
            "outputTokens": self.output_tokens,
            "cacheReadTokens": self.cache_read_tokens,
            "cacheWriteTokens": self.cache_write_tokens,
            "totalTokens": self.total_tokens,
            "costUsd": self.cost_usd,
            "durationMs": self.duration_ms,
            "tasks": serde_json::to_value(&self.tasks).unwrap_or(JsonValue::Null),
            "sessions": self.sessions,
            "allRequests": self.all_requests,
            "allTotalTokens": self.all_total_tokens,
            "allCostUsd": self.all_cost_usd,
            "mainCostUsd": self.main_cost_usd,
        })
    }

    pub(crate) fn line(&self, setting: &str) -> String {
        let models = if self.models.is_empty() {
            "none".to_string()
        } else {
            self.models.join(", ")
        };
        let tasks = if self.tasks.is_empty() {
            "none".to_string()
        } else {
            self.tasks
                .iter()
                .map(|task| {
                    format!(
                        "{} {}/{} ok · {} ms",
                        task.operation, task.successes, task.requests, task.duration_ms
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let text = format!(
            "Background model: {models} ({setting}) · today {} requests ({} ok, {} failed) · {} tokens · ${:.4} · {} ms · tasks: {tasks} · all sessions {} requests · ${:.4} · main session ${:.4}",
            self.requests,
            self.successes,
            self.failures,
            self.total_tokens,
            self.cost_usd,
            self.duration_ms,
            self.all_requests,
            self.all_cost_usd,
            self.main_cost_usd
        );
        crate::panel_commands::sanitize_status_text(&text)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct BackgroundUsageLedger {
    version: u32,
    session_id: String,
    date: String,
    models: BTreeSet<String>,
    requests: u64,
    successes: u64,
    failures: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    total_tokens: u64,
    cost_usd: f64,
    duration_ms: u64,
    tasks: BTreeMap<String, BackgroundTaskUsage>,
    notice_pending: bool,
    notice_acknowledged: bool,
    notice_text: String,
    last_recap_activity_ms: i64,
    title_attempted: bool,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Default for BackgroundUsageLedger {
    fn default() -> Self {
        Self {
            version: LEDGER_VERSION,
            session_id: String::new(),
            date: String::new(),
            models: BTreeSet::new(),
            requests: 0,
            successes: 0,
            failures: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            total_tokens: 0,
            cost_usd: 0.0,
            duration_ms: 0,
            tasks: BTreeMap::new(),
            notice_pending: false,
            notice_acknowledged: false,
            notice_text: String::new(),
            last_recap_activity_ms: 0,
            title_attempted: false,
            path: None,
        }
    }
}

impl BackgroundUsageLedger {
    pub(super) fn load(agent_dir: &Path, session_id: &str) -> Self {
        let path = ledger_path(agent_dir, session_id);
        let mut ledger = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| kiana_json::parse_native(&text).ok())
            .and_then(|value| serde_json::from_value::<Self>(value).ok())
            .filter(|ledger| ledger.version == LEDGER_VERSION)
            .unwrap_or_default();
        ledger.session_id = session_id.to_string();
        ledger.path = Some(path);
        ledger.ensure_date(&today());
        ledger
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let Ok(value) = serde_json::to_value(self) else {
            return;
        };
        let encoded = kiana_json::stringify_native(&value);
        if let Some(parent) = path.parent() {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            if let Err(error) = builder.create(parent) {
                log(
                    Warn,
                    "background_model",
                    &format!("background usage dir: {error}"),
                );
                return;
            }
        }
        if let Err(error) = write_atomic(path, encoded.as_bytes(), AtomicWriteMode::Private) {
            log(
                Warn,
                "background_model",
                &format!("background usage ledger: {error}"),
            );
        }
    }

    fn ensure_date(&mut self, date: &str) {
        if self.date == date {
            return;
        }
        self.date = date.to_string();
        self.models.clear();
        self.requests = 0;
        self.successes = 0;
        self.failures = 0;
        self.input_tokens = 0;
        self.output_tokens = 0;
        self.cache_read_tokens = 0;
        self.cache_write_tokens = 0;
        self.total_tokens = 0;
        self.cost_usd = 0.0;
        self.duration_ms = 0;
        self.tasks.clear();
    }

    fn task(&mut self, operation: &str) -> &mut BackgroundTaskUsage {
        self.tasks
            .entry(operation.to_string())
            .or_insert_with(|| BackgroundTaskUsage {
                operation: operation.to_string(),
                ..Default::default()
            })
    }

    pub(super) fn record_success(
        &mut self,
        date: &str,
        operation: &str,
        provider: &str,
        model_id: &str,
        usage: &Usage,
        cost_usd: f64,
        duration_ms: u64,
    ) {
        self.ensure_date(date);
        let tokens = usage.input + usage.output + usage.cache_read + usage.cache_write;
        self.models.insert(format!("{provider}/{model_id}"));
        self.requests += 1;
        self.successes += 1;
        self.input_tokens += usage.input;
        self.output_tokens += usage.output;
        self.cache_read_tokens += usage.cache_read;
        self.cache_write_tokens += usage.cache_write;
        self.total_tokens += tokens;
        self.cost_usd += cost_usd;
        self.duration_ms += duration_ms;
        let task = self.task(operation);
        task.requests += 1;
        task.successes += 1;
        task.input_tokens += usage.input;
        task.output_tokens += usage.output;
        task.cache_read_tokens += usage.cache_read;
        task.cache_write_tokens += usage.cache_write;
        task.total_tokens += tokens;
        task.cost_usd += cost_usd;
        task.duration_ms += duration_ms;
        self.save();
    }

    pub(super) fn record_failure(&mut self, date: &str, operation: &str, duration_ms: u64) {
        self.ensure_date(date);
        self.requests += 1;
        self.failures += 1;
        self.duration_ms += duration_ms;
        let task = self.task(operation);
        task.requests += 1;
        task.failures += 1;
        task.duration_ms += duration_ms;
        self.save();
    }

    pub(super) fn summary(&self) -> BackgroundUsageSummary {
        BackgroundUsageSummary {
            date: self.date.clone(),
            models: self.models.iter().cloned().collect(),
            requests: self.requests,
            successes: self.successes,
            failures: self.failures,
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_read_tokens: self.cache_read_tokens,
            cache_write_tokens: self.cache_write_tokens,
            total_tokens: self.total_tokens,
            cost_usd: self.cost_usd,
            duration_ms: self.duration_ms,
            tasks: self.tasks.values().cloned().collect(),
            sessions: 0,
            all_requests: 0,
            all_total_tokens: 0,
            all_cost_usd: 0.0,
            main_cost_usd: 0.0,
        }
    }

    pub(super) fn notice_pending(&self) -> bool {
        self.notice_pending
    }

    pub(super) fn notice_acknowledged(&self) -> bool {
        self.notice_acknowledged
    }

    pub(super) fn notice_text(&self) -> &str {
        &self.notice_text
    }

    pub(super) fn set_notice_pending(&mut self, text: &str) {
        self.notice_pending = true;
        self.notice_text = text.to_string();
        self.save();
    }

    pub(super) fn acknowledge_notice(&mut self) {
        self.notice_pending = false;
        self.notice_acknowledged = true;
        self.save();
    }

    pub(super) fn last_recap_activity_ms(&self) -> i64 {
        self.last_recap_activity_ms
    }

    pub(super) fn set_last_recap_activity_ms(&mut self, stamp: i64) {
        self.last_recap_activity_ms = stamp;
        self.save();
    }

    pub(super) fn take_title_attempt(&mut self) -> bool {
        if self.title_attempted {
            return false;
        }
        self.title_attempted = true;
        self.save();
        true
    }

    pub(super) fn release_title_attempt(&mut self) {
        if self.title_attempted {
            self.title_attempted = false;
            self.save();
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct CrossSessionTotals {
    pub sessions: usize,
    pub requests: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
}

pub(super) fn cross_session_totals(agent_dir: &Path, date: &str) -> CrossSessionTotals {
    let Ok(entries) = std::fs::read_dir(agent_dir.join("background-usage")) else {
        return CrossSessionTotals::default();
    };
    let mut totals = CrossSessionTotals::default();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(value) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| kiana_json::parse_native(&text).ok())
        else {
            continue;
        };
        let Ok(other) = serde_json::from_value::<BackgroundUsageLedger>(value) else {
            continue;
        };
        if other.version != LEDGER_VERSION {
            continue;
        }
        if other.date != date {
            continue;
        }
        totals.sessions += 1;
        totals.requests += other.requests;
        totals.total_tokens += other.total_tokens;
        totals.cost_usd += other.cost_usd;
    }
    totals
}

pub(super) fn safe_session_id(session_id: &str) -> String {
    let mut safe: String = session_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .take(128)
        .collect();
    if safe.is_empty() {
        safe.push_str("default");
    }
    safe
}

pub(super) fn ledger_path(agent_dir: &Path, session_id: &str) -> PathBuf {
    agent_dir
        .join("background-usage")
        .join(format!("{}.json", safe_session_id(session_id)))
}

pub(super) fn today() -> String {
    chrono::Local::now()
        .date_naive()
        .format("%Y-%m-%d")
        .to_string()
}
