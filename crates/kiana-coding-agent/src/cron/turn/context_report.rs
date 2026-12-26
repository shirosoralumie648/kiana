//! 定时上下文的预算分配、来源报告与不完整记录标记。

use std::path::Path;

use super::super::context::{
    ContextReport, ContextSourceReport, ContextSourceStatus, LoadedContext, read_context_entries,
    validate_context_sources,
};

const MAX_CONTEXT_RECORDS: usize = 50;
const MAX_INCOMPLETE_PREVIEW_BYTES: usize = 512;
const REPORT_RETRY_LIMIT: usize = 32;

#[derive(Clone)]
struct PreparedRecord {
    index: usize,
    line: String,
}

struct PreparedSource {
    source: String,
    state: PreparedState,
}

enum PreparedState {
    Empty,
    ReadFailed(String),
    Records {
        total: usize,
        window: Vec<PreparedRecord>,
        omitted_by_count: usize,
    },
}

enum SelectedRecord {
    Complete(String),
    Incomplete(String),
}

struct ActiveSource {
    source: String,
    total: usize,
    window: Vec<PreparedRecord>,
    omitted_by_count: usize,
    delimiter: String,
    delimiter_charged: bool,
    selected: Vec<SelectedRecord>,
    stopped: bool,
    selected_bytes: usize,
}

enum SelectionSlot {
    Fixed(ContextSourceReport),
    Active(ActiveSource),
}

pub(super) fn load_context_report_with_budget(
    root: &Path,
    sources: &[String],
    max_bytes: usize,
) -> Result<LoadedContext, String> {
    validate_context_sources(sources)?;
    if sources.is_empty() {
        return Ok(LoadedContext::empty(max_bytes));
    }
    let prepared = prepare_sources(root, sources);
    let mut reserve = 0usize;
    for _ in 0..REPORT_RETRY_LIMIT {
        let body_budget = max_bytes.saturating_sub(reserve);
        let (mut report, body) = select_context(&prepared, body_budget);
        report.budget_bytes = max_bytes;
        let report_text = report.render();
        let total_bytes = report_text.len() + body.len();
        if total_bytes <= max_bytes {
            report.used_bytes = total_bytes;
            return Ok(LoadedContext {
                report,
                report_text,
                body,
            });
        }
        if report_text.len() <= reserve {
            break;
        }
        reserve = report_text.len();
    }
    let (mut report, body) = select_context(&prepared, max_bytes.saturating_sub(reserve));
    report.budget_bytes = max_bytes;
    let report_text = report.render();
    let total_bytes = report_text.len() + body.len();
    report.used_bytes = total_bytes;
    if total_bytes <= max_bytes {
        Ok(LoadedContext {
            report,
            report_text,
            body,
        })
    } else {
        let (mut report, _) = select_context(&prepared, 0);
        report.budget_bytes = max_bytes;
        let report_text = report.render();
        report.used_bytes = report_text.len();
        Ok(LoadedContext {
            report,
            report_text,
            body: String::new(),
        })
    }
}

fn prepare_sources(root: &Path, sources: &[String]) -> Vec<PreparedSource> {
    let mut prepared: Vec<PreparedSource> = sources
        .iter()
        .map(|source| PreparedSource {
            source: source.clone(),
            state: prepare_source(root, source),
        })
        .collect();
    // 来源顺序不能决定预算归属；统一按来源 ID 排序，交换 contextFrom 顺序结果不变。
    prepared.sort_by(|left, right| left.source.cmp(&right.source));
    prepared
}

fn prepare_source(root: &Path, source: &str) -> PreparedState {
    let entries = match read_context_entries(root, source) {
        Ok(entries) => entries,
        Err(error) => return PreparedState::ReadFailed(failure_reason(&error)),
    };
    let mut records: Vec<PreparedRecord> = entries
        .iter()
        .skip(1)
        .enumerate()
        .map(|(offset, entry)| {
            let value = serde_json::to_value(entry).unwrap_or(serde_json::Value::Null);
            let mut line = kiana_json::js_object::stringify(&value);
            line.push('\n');
            PreparedRecord {
                index: offset + 1,
                line,
            }
        })
        .collect();
    let total = records.len();
    if total == 0 {
        return PreparedState::Empty;
    }
    let omitted_by_count = total.saturating_sub(MAX_CONTEXT_RECORDS);
    if omitted_by_count > 0 {
        records.drain(..omitted_by_count);
    }
    PreparedState::Records {
        total,
        window: records,
        omitted_by_count,
    }
}

fn failure_reason(error: &str) -> String {
    if error.contains("not a managed session") {
        "not_a_managed_session"
    } else if error.contains("size limit") {
        "session_file_too_large"
    } else if error.contains("ambiguous") {
        "ambiguous_session_reference"
    } else if error.contains("invalid session header") {
        "invalid_session_header"
    } else {
        "unreadable"
    }
    .to_owned()
}

fn source_delimiter(source: &str) -> String {
    let value = serde_json::json!({ "cronContextSource": source });
    let mut line = kiana_json::js_object::stringify(&value);
    line.push('\n');
    line
}

fn select_context(prepared: &[PreparedSource], body_budget: usize) -> (ContextReport, String) {
    let mut remaining = body_budget;
    let mut slots: Vec<SelectionSlot> = prepared
        .iter()
        .map(|prepared| match &prepared.state {
            PreparedState::Empty => SelectionSlot::Fixed(fixed_report(
                &prepared.source,
                ContextSourceStatus::Empty,
                None,
            )),
            PreparedState::ReadFailed(reason) => SelectionSlot::Fixed(fixed_report(
                &prepared.source,
                ContextSourceStatus::ReadFailed,
                Some(reason.clone()),
            )),
            PreparedState::Records {
                total,
                window,
                omitted_by_count,
            } => SelectionSlot::Active(ActiveSource {
                source: prepared.source.clone(),
                total: *total,
                window: window.clone(),
                omitted_by_count: *omitted_by_count,
                delimiter: source_delimiter(&prepared.source),
                delimiter_charged: false,
                selected: Vec::new(),
                stopped: false,
                selected_bytes: 0,
            }),
        })
        .collect();
    select_newest_records(&mut slots, &mut remaining);
    select_older_records(&mut slots, &mut remaining);
    let mut reports = Vec::with_capacity(slots.len());
    let mut body = String::new();
    for slot in &slots {
        match slot {
            SelectionSlot::Fixed(report) => reports.push(report.clone()),
            SelectionSlot::Active(active) => {
                reports.push(active_report(active));
                if !active.selected.is_empty() {
                    body.push_str(&active.delimiter);
                    for record in active.selected.iter().rev() {
                        match record {
                            SelectedRecord::Complete(line) | SelectedRecord::Incomplete(line) => {
                                body.push_str(line);
                            }
                        }
                    }
                }
            }
        }
    }
    let material_complete = reports.iter().all(is_source_complete);
    let report = ContextReport {
        sources: reports,
        material_complete,
        budget_bytes: 0,
        used_bytes: 0,
    };
    (report, body)
}

fn fixed_report(
    source: &str,
    status: ContextSourceStatus,
    reason: Option<String>,
) -> ContextSourceReport {
    ContextSourceReport {
        source: source.to_owned(),
        status,
        total_records: 0,
        selected_first: None,
        selected_last: None,
        complete_records: 0,
        incomplete_records: 0,
        omitted_by_count: 0,
        omitted_by_bytes: 0,
        selected_bytes: 0,
        reason,
    }
}

fn active_report(active: &ActiveSource) -> ContextSourceReport {
    let selected_count = active.selected.len();
    let complete_records = active
        .selected
        .iter()
        .filter(|record| matches!(record, SelectedRecord::Complete(_)))
        .count();
    let incomplete_records = selected_count - complete_records;
    let selected_first = (selected_count > 0).then(|| active.total - selected_count + 1);
    let selected_last = (selected_count > 0).then_some(active.total);
    let status = if selected_count == 0 {
        ContextSourceStatus::NotSelected
    } else {
        ContextSourceStatus::Included
    };
    let reason = (incomplete_records > 0 || status == ContextSourceStatus::NotSelected)
        .then(|| "byte_budget".to_owned());
    ContextSourceReport {
        source: active.source.clone(),
        status,
        total_records: active.total,
        selected_first,
        selected_last,
        complete_records,
        incomplete_records,
        omitted_by_count: active.omitted_by_count,
        omitted_by_bytes: active.window.len().saturating_sub(selected_count),
        selected_bytes: active.selected_bytes,
        reason,
    }
}

fn is_source_complete(report: &ContextSourceReport) -> bool {
    report.status == ContextSourceStatus::Included
        && report.incomplete_records == 0
        && report.omitted_by_count == 0
        && report.omitted_by_bytes == 0
}

fn select_newest_records(slots: &mut [SelectionSlot], remaining: &mut usize) {
    // 第一轮只保留每个来源最新的一条完整记录；超大记录留到下一轮用标记占位。
    for slot in slots.iter_mut() {
        let SelectionSlot::Active(active) = slot else {
            continue;
        };
        let Some(record) = active.window.last() else {
            continue;
        };
        let delimiter_cost = if active.delimiter_charged {
            0
        } else {
            active.delimiter.len()
        };
        let cost = delimiter_cost + record.line.len();
        if cost <= *remaining {
            let line = record.line.clone();
            *remaining -= cost;
            active.delimiter_charged = true;
            active.selected_bytes += line.len();
            active.selected.push(SelectedRecord::Complete(line));
        }
    }
    // 余量再给放不下完整记录的来源放“不完整”标记，仍然优先短的最新决定。
    for slot in slots.iter_mut() {
        let SelectionSlot::Active(active) = slot else {
            continue;
        };
        if !active.selected.is_empty() || active.window.is_empty() {
            continue;
        }
        let Some(record) = active.window.last() else {
            continue;
        };
        let delimiter_cost = if active.delimiter_charged {
            0
        } else {
            active.delimiter.len()
        };
        let marker = incomplete_marker(
            &active.source,
            record,
            active.total,
            remaining.saturating_sub(delimiter_cost),
        );
        if let Some(marker) = marker {
            let cost = delimiter_cost + marker.len();
            if cost <= *remaining {
                *remaining -= cost;
                active.delimiter_charged = true;
                active.selected_bytes += marker.len();
                active.selected.push(SelectedRecord::Incomplete(marker));
            }
        }
        active.stopped = true;
    }
}

fn select_older_records(slots: &mut [SelectionSlot], remaining: &mut usize) {
    let max_window = slots
        .iter()
        .filter_map(|slot| match slot {
            SelectionSlot::Active(active) => Some(active.window.len()),
            SelectionSlot::Fixed(_) => None,
        })
        .max()
        .unwrap_or(0);
    for distance in 1..max_window {
        let mut pending = Vec::new();
        for (slot_index, slot) in slots.iter_mut().enumerate() {
            let SelectionSlot::Active(active) = slot else {
                continue;
            };
            if active.stopped || distance >= active.window.len() {
                continue;
            }
            let record = &active.window[active.window.len() - 1 - distance];
            let delimiter_cost = if active.delimiter_charged {
                0
            } else {
                active.delimiter.len()
            };
            let cost = delimiter_cost + record.line.len();
            if cost <= *remaining {
                let line = record.line.clone();
                *remaining -= cost;
                active.delimiter_charged = true;
                active.selected_bytes += line.len();
                active.selected.push(SelectedRecord::Complete(line));
            } else {
                pending.push(slot_index);
            }
        }
        for slot_index in pending {
            let SelectionSlot::Active(active) = &mut slots[slot_index] else {
                continue;
            };
            let record = &active.window[active.window.len() - 1 - distance];
            let delimiter_cost = if active.delimiter_charged {
                0
            } else {
                active.delimiter.len()
            };
            let marker = incomplete_marker(
                &active.source,
                record,
                active.total,
                remaining.saturating_sub(delimiter_cost),
            );
            if let Some(marker) = marker {
                let cost = delimiter_cost + marker.len();
                if cost <= *remaining {
                    *remaining -= cost;
                    active.delimiter_charged = true;
                    active.selected_bytes += marker.len();
                    active.selected.push(SelectedRecord::Incomplete(marker));
                }
            }
            active.stopped = true;
        }
    }
}

fn incomplete_marker(
    source: &str,
    record: &PreparedRecord,
    total_records: usize,
    max_bytes: usize,
) -> Option<String> {
    if max_bytes == 0 {
        return None;
    }
    let original_bytes = record.line.len();
    let limit = record
        .line
        .floor_char_boundary(record.line.len().min(MAX_INCOMPLETE_PREVIEW_BYTES));
    let mut boundaries: Vec<usize> = record.line[..limit]
        .char_indices()
        .map(|(index, _)| index)
        .collect();
    boundaries.push(limit);
    let mut low = 0usize;
    let mut high = boundaries.len() - 1;
    let mut best = None;
    while low <= high {
        let middle = (low + high) / 2;
        let shown = boundaries[middle];
        let marker = render_incomplete_marker(
            source,
            record,
            total_records,
            original_bytes,
            &record.line[..shown],
        );
        if marker.len() <= max_bytes {
            best = Some(marker);
            low = middle + 1;
        } else if middle == 0 {
            break;
        } else {
            high = middle - 1;
        }
    }
    best
}

fn render_incomplete_marker(
    source: &str,
    record: &PreparedRecord,
    total_records: usize,
    original_bytes: usize,
    preview: &str,
) -> String {
    let value = serde_json::json!({
        "kind": "cron_context_incomplete_record",
        "incomplete": true,
        "source": source,
        "record": record.index,
        "totalRecords": total_records,
        "originalBytes": original_bytes,
        "shownBytes": preview.len(),
        "preview": preview,
    });
    let mut line = kiana_json::js_object::stringify(&value);
    line.push('\n');
    line
}
