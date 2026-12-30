//! Text formatting and option parsing for `/work batch` commands.

use std::path::Path;

use super::BatchError;
use super::manifest::{BatchLimits, BatchSpec};
use super::run::{BatchRunReport, BatchStopReason};
use super::store::{BatchItemStatus, BatchRecheck, BatchStore};

/// Parsed options for a batch run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRunOptions {
    pub only_failed: bool,
    pub index: Option<usize>,
    pub role: String,
}

/// Parses `--concurrency`, `--max-cost`, and `--max-tokens` preview options.
pub fn parse_limits(args: &[&str]) -> Result<BatchLimits, String> {
    let mut limits = BatchLimits::default();
    let mut index = 0usize;
    while index < args.len() {
        let option = args[index];
        match option {
            "--concurrency" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--concurrency requires a value".to_string())?;
                limits.concurrency = value
                    .parse()
                    .map_err(|_| "concurrency must be an integer".to_string())?;
                index += 2;
            }
            "--max-cost" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--max-cost requires a value".to_string())?;
                let cost = value
                    .parse::<f64>()
                    .map_err(|_| "max cost must be a number".to_string())?;
                limits.max_cost_usd = Some(cost);
                index += 2;
            }
            "--max-tokens" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--max-tokens requires a value".to_string())?;
                let tokens = value
                    .parse::<u64>()
                    .map_err(|_| "max tokens must be an integer".to_string())?;
                limits.max_tokens = Some(tokens);
                index += 2;
            }
            other => return Err(format!("unknown batch option: {other}")),
        }
    }
    limits.validate()?;
    Ok(limits)
}

/// Parses `--only-failed` and `--role` run options.
pub fn parse_run_options(args: &[&str]) -> Result<BatchRunOptions, String> {
    let mut options = BatchRunOptions {
        only_failed: false,
        index: None,
        role: "scout".into(),
    };
    let mut index = 0usize;
    while index < args.len() {
        match args[index] {
            "--only-failed" => {
                options.only_failed = true;
                index += 1;
            }
            "--index" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--index requires a value".to_string())?;
                options.index = Some(
                    value
                        .parse()
                        .map_err(|_| "index must be an integer".to_string())?,
                );
                index += 2;
            }
            "--role" => {
                let role = args
                    .get(index + 1)
                    .ok_or_else(|| "--role requires a value".to_string())?;
                options.role = role.trim().to_string();
                index += 2;
            }
            other => return Err(format!("unknown batch run option: {other}")),
        }
    }
    if options.index.is_some() && !options.only_failed {
        return Err("--index requires --only-failed".into());
    }
    if options.role.is_empty() {
        return Err("role must not be empty".into());
    }
    Ok(options)
}

/// Renders the imported batch preview with ids, sources, tasks, and input versions.
pub fn format_preview(spec: &BatchSpec) -> String {
    let cost = spec
        .limits
        .max_cost_usd
        .map_or_else(|| "无".to_string(), |value| format!("${value}"));
    let tokens = spec
        .limits
        .max_tokens
        .map_or_else(|| "无".to_string(), |value| value.to_string());
    let mut lines = vec![
        format!(
            "Batch {} · {} 项 · 并发 {} · 费用上限 {} · token 上限 {}",
            spec.batch_id,
            spec.rows.len(),
            spec.limits.concurrency,
            cost,
            tokens
        ),
        format!("清单：{}", spec.manifest_path),
    ];
    for row in &spec.rows {
        lines.push(format!(
            "#{} {} 来源 {} ({}) 输入版本 {} 任务：{}{}",
            row.index,
            row.id,
            row.source,
            row.source_path,
            row.input_version,
            row.task,
            if row.missing { " [缺文件]" } else { "" }
        ));
    }
    lines.join("\n")
}

/// Renders current counts, pause state, spend, and per-row status.
pub fn format_status(store: &BatchStore, batch_id: &str) -> Result<String, BatchError> {
    let spec = store.load_spec(batch_id)?;
    let items = store.load_items(&spec)?;
    let mut saved = 0usize;
    let mut failed = 0usize;
    let mut reconciliation = 0usize;
    let mut pending = 0usize;
    let mut removed = 0usize;
    let mut cost = 0.0;
    let mut tokens = 0u64;
    for (row, record) in spec.rows.iter().zip(items.iter()) {
        cost += record.cost_usd;
        tokens = tokens.saturating_add(record.tokens);
        if row.removed || record.removed {
            removed += 1;
            continue;
        }
        match record.status {
            BatchItemStatus::Saved => saved += 1,
            BatchItemStatus::Failed => failed += 1,
            BatchItemStatus::NeedsReconciliation => reconciliation += 1,
            BatchItemStatus::Pending | BatchItemStatus::Running | BatchItemStatus::Received => {
                pending += 1;
            }
        }
    }
    let yes = |on: bool| if on { "是" } else { "否" };
    let running = yes(store.is_running(batch_id));
    let paused = yes(store.is_paused(batch_id)?);
    let mut lines = vec![
        format!("Batch {}", spec.batch_id),
        format!(
            "已保存 {saved} · 失败 {failed} · 待核对 {reconciliation} · 待运行 {pending} · 已移除 {removed}"
        ),
        format!(
            "后台运行：{running} · 暂停：{paused} · 已结算费用：${cost:.4} · 已结算 token：{tokens}"
        ),
    ];
    for (row, record) in spec.rows.iter().zip(items.iter()) {
        let removed_flag = if row.removed || record.removed {
            " removed"
        } else {
            ""
        };
        let missing_flag = if row.missing { " missing" } else { "" };
        let error = record
            .error
            .as_ref()
            .map_or_else(String::new, |error| format!(" error={error}"));
        let review_reason = record
            .review_reason
            .as_ref()
            .map_or_else(String::new, |reason| format!(" review_reason={reason}"));
        let prior_review_reason = record
            .source_prior_review_reason
            .as_ref()
            .map_or_else(String::new, |reason| {
                format!(" other_review_reason={reason}")
            });
        let receipt = if record.needs_review {
            format!(
                " receipt={}",
                record
                    .receipt
                    .as_ref()
                    .map_or("none", |value| value.id.as_str())
            )
        } else {
            String::new()
        };
        let accounting = record
            .partial_accounting
            .as_ref()
            .map_or_else(String::new, |observed| {
                format!(
                    " partial_attempt={} agent={} partial_cost={} partial_tokens={} observation={}",
                    observed.attempt,
                    observed.agent_id,
                    observed.cost_usd,
                    observed.tokens,
                    observed.observation
                )
            });
        let settlement = record
            .manual_settlement
            .as_ref()
            .map_or_else(String::new, |value| {
                format!(
                    " manual_cost={} manual_tokens={} source={} stopped_confirmed={}",
                    value.cost_usd, value.tokens, value.source, value.stopped_confirmed
                )
            });
        lines.push(format!(
            "#{} {} [{}] attempts={} needs_review={}{removed_flag}{missing_flag}{error}{review_reason}{prior_review_reason}{receipt}{accounting}{settlement}",
            row.index,
            row.id,
            record.status.as_str(),
            record.attempts,
            record.needs_review
        ));
    }
    Ok(lines.join("\n"))
}

/// Renders the result of a recheck.
pub fn format_recheck(result: &BatchRecheck) -> String {
    if result.review.is_empty() && result.added.is_empty() && result.removed.is_empty() {
        return format!("无需复核：{} 项未变。", result.unchanged);
    }
    let mut lines = vec![format!(
        "复核完成：需复核 {} 项，新增 {} 项，移除 {} 项，未变 {} 项",
        result.review.len(),
        result.added.len(),
        result.removed.len(),
        result.unchanged
    )];
    if !result.review.is_empty() {
        lines.push(format!("需复核：{}", result.review.join(", ")));
    }
    if !result.added.is_empty() {
        lines.push(format!("新增：{}", result.added.join(", ")));
    }
    if !result.removed.is_empty() {
        lines.push(format!("移除：{}", result.removed.join(", ")));
    }
    lines.join("\n")
}

/// Renders a run report.
pub fn format_run_report(report: &BatchRunReport) -> String {
    let stop = match report.stop {
        None => "完成",
        Some(BatchStopReason::Paused) => "已暂停",
        Some(BatchStopReason::BudgetExhausted) => "预算耗尽",
        Some(BatchStopReason::AccountingUncertain) => "费用未结算，已停止派工；账单待人工核对",
        Some(BatchStopReason::Cancelled) => "已取消",
    };
    let outdated = match report.outdated {
        0 => String::new(),
        count => format!(
            "\n{count} 项的材料在导入后改过，没有派出去。先运行 /work batch recheck {} <清单> 再跑。",
            report.batch_id
        ),
    };
    format!(
        "Batch {} {stop} · 本次派发 {} · 已保存 {} · 失败 {} · 待核对 {} · 待运行 {} · 恢复保存 {} · 恢复待核对 {} · 已结算费用 ${:.4} · 已结算 token {}{outdated}",
        report.batch_id,
        report.dispatched,
        report.saved,
        report.failed,
        report.needs_reconciliation,
        report.pending,
        report.recovered_saved,
        report.recovered_reconciliation,
        report.spent_cost_usd,
        report.spent_tokens
    )
}

/// Exports CSV in input order, returning it as text or writing it to a path.
pub fn export_to_path(
    store: &BatchStore,
    batch_id: &str,
    path: Option<&Path>,
) -> Result<String, BatchError> {
    let csv = store.export_csv(batch_id)?;
    let spec = store.load_spec(batch_id)?;
    match path {
        None => Ok(csv),
        Some(path) => {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            kiana_core::atomic_file::write_atomic(
                path,
                csv.as_bytes(),
                kiana_core::atomic_file::AtomicWriteMode::ProjectShared,
            )?;
            Ok(format!(
                "已按输入顺序导出 {} 项到 {}",
                spec.rows.len(),
                path.display()
            ))
        }
    }
}
