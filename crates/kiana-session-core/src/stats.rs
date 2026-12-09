//! Bounded, read-only aggregation over the flat and project session layouts.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use kiana_ai::model_catalog::{js_date_parse, js_date_to_iso_string};
use kiana_ai::types::{Message, Usage};
use serde::{Deserialize, Serialize};

use crate::cost_summary::{ModelCostEntry, entry_time_span, session_usage_totals, total_tokens};
use crate::session_maintenance::{
    DAY_MS, MaintenanceError, regular_session_file, session_files, session_json_depth_supported,
    system_time_ms,
};
use crate::session_manager::{FileEntry, SessionEntry, js_trim, parse_session_entries};

/// Workspace and time scope for calculating session activity.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatsFilter {
    /// Rolling window ending at `now_ms`, intersected with the explicit range.
    pub days: Option<u32>,
    /// Inclusive Unix milliseconds, compared with the session start.
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    pub now_ms: Option<i64>,
    /// Model ID or full provider/model key.
    pub model: Option<String>,
    /// Project cwd, cwd basename or on-disk project directory.
    pub project: Option<String>,
    pub no_cache: bool,
}

/// Session read, filter, or cancellation failure during statistics collection.
#[derive(Debug, thiserror::Error)]
pub enum StatsError {
    #[error("invalid stats date range")]
    InvalidRange,
    #[error("session stats scan cancelled")]
    Cancelled,
    #[error(transparent)]
    Files(MaintenanceError),
    #[error("{path}: {source}")]
    Cache {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl StatsError {
    /// Returns a stable machine-readable identifier for the statistics failure.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidRange => "invalid_range",
            Self::Cancelled => "cancelled",
            Self::Files(_) => "session_files",
            Self::Cache { .. } => "stats_cache",
        }
    }
}

impl From<MaintenanceError> for StatsError {
    fn from(error: MaintenanceError) -> Self {
        match error {
            MaintenanceError::Cancelled => Self::Cancelled,
            error => Self::Files(error),
        }
    }
}

/// Aggregated session and usage statistics for the requested scope.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsReport {
    pub sessions: u64,
    pub messages: u64,
    pub total_tokens: u64,
    pub total_cost_usd: f64,
    pub models: Vec<ModelCostEntry>,
    pub daily_activity: Vec<DailyActivity>,
    pub longest_session: Option<LongestSession>,
    pub streak: ActivityStreak,
    pub corrupt_files: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cache_warnings: Vec<&'static str>,
}

/// Session activity attributed to one calendar day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyActivity {
    pub date: String,
    pub messages: u64,
}

/// The longest observed session and its measured duration.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LongestSession {
    pub session_id: String,
    pub project: String,
    pub duration_ms: f64,
    pub messages: u64,
}

/// Consecutive days with recorded session activity.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityStreak {
    pub current_days: u64,
    pub longest_days: u64,
}

/// Serializes the statistics report with optional indentation.
pub fn report_to_json(report: &StatsReport, pretty: bool) -> String {
    let value = serde_json::to_value(report).expect("stats report contains only JSON values");
    if pretty {
        kiana_json::js_object::stringify_pretty(&value, 2)
    } else {
        kiana_json::js_object::stringify(&value)
    }
}

/// Scans persisted sessions and aggregates activity within the filters.
pub fn scan_sessions_stats(
    sessions_dir: impl AsRef<Path>,
    filter: &StatsFilter,
) -> Result<StatsReport, StatsError> {
    scan_sessions_stats_with_cancel(sessions_dir, filter, || false)
}

/// Synchronously parses one file at a time. Cancellation is checked during
/// discovery and between files, so the scan can run on a single-threaded caller.
pub fn scan_sessions_stats_with_cancel(
    sessions_dir: impl AsRef<Path>,
    filter: &StatsFilter,
    cancel: impl Fn() -> bool,
) -> Result<StatsReport, StatsError> {
    scan_with(
        sessions_dir.as_ref(),
        filter,
        &cancel,
        |path, _, metadata| FileStats::read(path, metadata),
    )
}

pub(crate) fn scan_with(
    root: &Path,
    filter: &StatsFilter,
    cancel: &impl Fn() -> bool,
    mut load: impl FnMut(&Path, &Path, &fs::Metadata) -> Option<FileStats>,
) -> Result<StatsReport, StatsError> {
    let now = filter
        .now_ms
        .unwrap_or_else(|| system_time_ms(SystemTime::now()));
    let (since, until) = date_bounds(filter, now)?;
    let mut report = StatsReport::default();
    let mut daily = BTreeMap::new();
    let mut models = BTreeMap::new();
    check_cancel(cancel)?;
    for relative in session_files(root, cancel)? {
        check_cancel(cancel)?;
        let metadata = match regular_session_file(root, &relative) {
            Ok(Some(metadata)) => metadata,
            Ok(None) | Err(MaintenanceError::UnsafePath(_)) => continue,
            Err(_) => {
                report.corrupt_files += 1;
                continue;
            }
        };
        let Some(session) = load(&root.join(&relative), &relative, &metadata) else {
            report.corrupt_files += 1;
            continue;
        };
        if !(since..=until).contains(&session.started_at_ms)
            || filter
                .project
                .as_deref()
                .is_some_and(|project| !project_matches(project, &session.project, &relative))
        {
            continue;
        }
        let model_matches = |model: &str| {
            filter.model.as_deref().is_none_or(|wanted| {
                model == wanted || model.split_once('/').is_some_and(|(_, id)| id == wanted)
            })
        };
        if filter.model.is_some() && !session.model_ids.iter().any(|model| model_matches(model)) {
            continue;
        }
        report.sessions += 1;
        report.messages = report.messages.saturating_add(session.messages);
        if filter.model.is_none() {
            report.total_tokens = report.total_tokens.saturating_add(session.total_tokens);
            report.total_cost_usd += session.total_cost_usd;
        }
        for (model, usage) in session.models {
            if !model_matches(&model) {
                continue;
            }
            if filter.model.is_some() {
                report.total_tokens = report.total_tokens.saturating_add(usage.tokens);
                report.total_cost_usd += usage.cost_usd;
            }
            let total: &mut ModelUsage = models.entry(model).or_default();
            total.tokens = total.tokens.saturating_add(usage.tokens);
            total.cost_usd += usage.cost_usd;
        }
        for (day, messages) in session.daily_activity {
            let count = daily.entry(day).or_insert(0_u64);
            *count = count.saturating_add(messages);
        }
        if report
            .longest_session
            .as_ref()
            .is_none_or(|longest| session.duration_ms > longest.duration_ms)
        {
            report.longest_session = Some(LongestSession {
                session_id: session.session_id,
                project: session.project,
                duration_ms: session.duration_ms,
                messages: session.messages,
            });
        }
    }
    check_cancel(cancel)?;

    report.models = models
        .into_iter()
        .map(|(model, usage)| ModelCostEntry {
            model,
            cost_usd: usage.cost_usd,
            tokens: usage.tokens as f64,
        })
        .collect();
    report
        .models
        .sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd));
    let streak_day = (if filter.until_ms.is_some() {
        until
    } else {
        now
    })
    .div_euclid(DAY_MS);
    report.streak = activity_streak(&daily, streak_day);
    report.daily_activity = daily
        .into_iter()
        .map(|(day, messages)| {
            let mut date = js_date_to_iso_string(day * DAY_MS);
            if let Some(separator) = date.find('T') {
                date.truncate(separator);
            }
            DailyActivity { date, messages }
        })
        .collect();
    Ok(report)
}

pub(crate) fn date_bounds(filter: &StatsFilter, now: i64) -> Result<(i64, i64), StatsError> {
    if matches!((filter.since_ms, filter.until_ms), (Some(since), Some(until)) if since > until) {
        return Err(StatsError::InvalidRange);
    }
    let mut since = filter.since_ms.unwrap_or(i64::MIN);
    let mut until = filter.until_ms.unwrap_or(i64::MAX);
    if let Some(days) = filter.days {
        since = since.max(now.saturating_sub(i64::from(days) * DAY_MS));
        until = until.min(now);
    }
    Ok((since, until))
}

pub(crate) fn check_cancel(cancel: &impl Fn() -> bool) -> Result<(), StatsError> {
    if cancel() {
        return Err(StatsError::Cancelled);
    }
    Ok(())
}

fn project_matches(wanted: &str, cwd: &str, file: &Path) -> bool {
    cwd == wanted
        || Path::new(cwd)
            .file_name()
            .is_some_and(|name| name == wanted)
        || file
            .parent()
            .is_some_and(|parent| parent == Path::new(wanted))
}

fn activity_streak(daily: &BTreeMap<i64, u64>, today: i64) -> ActivityStreak {
    let mut streak = ActivityStreak::default();
    let mut previous = None;
    let mut length = 0;
    for &day in daily.keys() {
        if previous == Some(day - 1) {
            length += 1;
        } else {
            length = 1;
        }
        streak.longest_days = streak.longest_days.max(length);
        if day == today || day == today - 1 {
            streak.current_days = length;
        }
        previous = Some(day);
    }
    streak
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileStats {
    session_id: String,
    project: String,
    started_at_ms: i64,
    duration_ms: f64,
    messages: u64,
    #[serde(with = "cache_tokens")]
    total_tokens: u64,
    total_cost_usd: f64,
    model_ids: BTreeSet<String>,
    models: BTreeMap<String, ModelUsage>,
    daily_activity: BTreeMap<i64, u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelUsage {
    #[serde(with = "cache_tokens")]
    tokens: u64,
    cost_usd: f64,
}

// JSON.stringify uses JS numbers. Keep exact u64 accumulators across cache hits.
mod cache_tokens {
    use serde::{Deserialize, Deserializer, Serializer};

    /// Writes token totals as decimal strings so cache storage preserves exact integers.
    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    /// Parses an exact unsigned token total from the cache's decimal representation.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl FileStats {
    pub(crate) fn valid_for_cache(&self) -> bool {
        date_millis(self.started_at_ms as f64).is_some()
            && self.duration_ms.is_finite()
            && self.duration_ms >= 0.0
            && self
                .daily_activity
                .keys()
                .all(|day| (-100_000_000..=100_000_000).contains(day))
    }

    pub(crate) fn read(path: &Path, metadata: &fs::Metadata) -> Option<Self> {
        let content = fs::read_to_string(path).ok()?;
        if !session_json_depth_supported(&content) {
            return None;
        }
        let parsed = parse_session_entries(&content);
        // The parser recovers by skipping invalid JSON. Count those files as
        // corrupt instead of aggregating an incomplete session.
        if parsed.len()
            != content
                .lines()
                .filter(|line| !js_trim(line).is_empty())
                .count()
        {
            return None;
        }
        let mut parsed = parsed.into_iter();
        let FileEntry::Header(header) = parsed.next()? else {
            return None;
        };
        let mut entries = Vec::new();
        for entry in parsed {
            let FileEntry::Entry(entry) = entry else {
                return None;
            };
            entries.push(entry);
        }

        let mut spans = entries.iter().filter_map(entry_time_span).peekable();
        let started = header
            .timestamp
            .as_deref()
            .and_then(js_date_parse)
            .or_else(|| spans.peek().map(|(start, _)| *start))
            .unwrap_or_else(|| metadata.modified().map_or(0, system_time_ms) as f64);
        // JS dates and cache timestamps use the same supported range.
        let started_at_ms = date_millis(started).unwrap_or_default();
        let ended = spans.map(|(_, end)| end).fold(started, f64::max);
        let totals = session_usage_totals(&entries);
        let project = header.cwd.unwrap_or_default();
        let mut report = Self {
            session_id: header.id,
            project,
            started_at_ms,
            duration_ms: (ended - started).clamp(0.0, f64::MAX),
            messages: 0,
            total_tokens: total_tokens(totals),
            total_cost_usd: finite_cost(totals.cost),
            model_ids: BTreeSet::new(),
            models: BTreeMap::new(),
            daily_activity: BTreeMap::new(),
        };
        for entry in &entries {
            if let Some(message) = entry.message() {
                report.messages += 1;
                let timestamp = message
                    .timestamp()
                    .and_then(|ms| date_millis(ms as f64))
                    .or_else(|| {
                        entry
                            .timestamp()
                            .and_then(js_date_parse)
                            .and_then(date_millis)
                    })
                    .unwrap_or(started_at_ms);
                *report
                    .daily_activity
                    .entry(timestamp.div_euclid(DAY_MS))
                    .or_default() += 1;
            }
            report.record_model_usage(entry);
        }
        Some(report)
    }

    fn record_model_usage(&mut self, entry: &SessionEntry) {
        match entry {
            SessionEntry::Message(entry) => match entry.message.as_standard() {
                Some(Message::Assistant(message)) => self.add_model(
                    format!(
                        "{}/{}",
                        message.provider,
                        message.response_model.as_deref().unwrap_or(&message.model)
                    ),
                    &message.usage,
                ),
                Some(Message::ToolResult(message)) => self.add_summary(message.usage.as_ref()),
                _ => {}
            },
            SessionEntry::Usage(entry) => {
                self.add_model(format!("{}/{}", entry.provider, entry.model), &entry.usage);
            }
            SessionEntry::Compaction(entry) => self.add_summary(entry.usage.as_ref()),
            SessionEntry::BranchSummary(entry) => self.add_summary(entry.usage.as_ref()),
            _ => {}
        }
    }

    fn add_summary(&mut self, usage: Option<&Usage>) {
        if let Some(usage) = usage {
            self.add_model("Tools/summaries".to_owned(), usage);
        }
    }

    fn add_model(&mut self, model: String, usage: &Usage) {
        let tokens = usage
            .input
            .saturating_add(usage.output)
            .saturating_add(usage.cache_read)
            .saturating_add(usage.cache_write);
        self.model_ids.insert(model.clone());
        if tokens != 0 || usage.cost.total != 0.0 {
            let total = self.models.entry(model).or_default();
            total.tokens = total.tokens.saturating_add(tokens);
            total.cost_usd = finite_cost(total.cost_usd + usage.cost.total);
        }
    }
}

fn date_millis(value: f64) -> Option<i64> {
    (value.abs() <= 8.64e15).then_some(value as i64)
}

fn finite_cost(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}
