//! 收尾摘要构造。

use std::collections::HashMap;

use super::{
    ChargeReceipt, ChargeReceiptBook, ChargeSource, CloseoutScope, CloseoutSummary, CloseoutTask,
    PermissionWindow, SessionCloseout, StopEntry,
};
use crate::background::journal::{BackgroundTaskRecord, BackgroundTaskStatus};

pub(crate) fn build_closeout_summary(
    scope: &CloseoutScope,
    records: &[BackgroundTaskRecord],
    charge_sources: &HashMap<String, ChargeSource>,
    closeout: Option<&SessionCloseout>,
    estimated_costs: &HashMap<String, f64>,
    now_ms: u64,
) -> CloseoutSummary {
    let mut still_running = Vec::new();
    let mut wrapping_up = Vec::new();
    let mut stop_ids = Vec::new();
    let mut book = ChargeReceiptBook::new();
    let mut external_caveats = Vec::new();
    for record in records {
        if !scope.matches(record) {
            continue;
        }
        let source = charge_sources
            .get(&record.task_id)
            .copied()
            .unwrap_or_else(|| super::infer_record_charge_source(record));
        if !record.status.is_terminal() {
            stop_ids.push(record.task_id.clone());
            let task = CloseoutTask::from_record(record, source);
            if source.may_incur_charges() {
                wrapping_up.push(task);
            } else {
                still_running.push(task);
            }
        }
        let cost = estimated_costs.get(&record.task_id).copied();
        book.record(ChargeReceipt::from_record(record, source, cost));
        if !source.observable() {
            let notice = source.startup_notice().unwrap_or_default();
            external_caveats.push(format!(
                "任务 {}（{}）：{notice}",
                record.task_id,
                source.label()
            ));
        }
    }
    let permission = closeout
        .map(SessionCloseout::permission)
        .unwrap_or(PermissionWindow::Open);
    let remaining_budget_usd = closeout.and_then(|state| state.remaining_budget_usd);
    let can_start_new_paid_calls = permission.allows_new_paid_calls(now_ms)
        && remaining_budget_usd.is_none_or(|remaining| remaining > 0.0);
    let permission_until_ms = match permission {
        PermissionWindow::Until { expires_at_ms } => Some(expires_at_ms),
        _ => None,
    };
    let policy = closeout.and_then(|state| state.policy);
    let receipts: Vec<ChargeReceipt> = book.receipts().into_iter().cloned().collect();
    let stop_entry = StopEntry::new(stop_ids);
    let notice = render_notice(
        scope,
        policy,
        permission,
        now_ms,
        can_start_new_paid_calls,
        remaining_budget_usd,
        &still_running,
        &wrapping_up,
        &stop_entry,
        &book,
        &external_caveats,
    );
    CloseoutSummary {
        parent_session_id: scope.parent_session_id().to_string(),
        parent_turn_id: scope.parent_turn_id().map(str::to_string),
        policy,
        permission,
        permission_until_ms,
        can_start_new_paid_calls,
        remaining_budget_usd,
        still_running,
        wrapping_up,
        stop_entry,
        receipts,
        external_caveats,
        notice,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_notice(
    scope: &CloseoutScope,
    policy: Option<super::CloseoutPolicy>,
    permission: PermissionWindow,
    now_ms: u64,
    can_start_new_paid_calls: bool,
    remaining_budget_usd: Option<f64>,
    still_running: &[CloseoutTask],
    wrapping_up: &[CloseoutTask],
    stop_entry: &StopEntry,
    book: &ChargeReceiptBook,
    external_caveats: &[String],
) -> String {
    let mut notice = String::new();
    let turn = scope
        .parent_turn_id()
        .map(|turn| format!("回合 {turn}"))
        .unwrap_or_else(|| "整个会话".to_string());
    notice.push_str(&format!(
        "收尾检查（会话 {}，{turn}）\n",
        scope.parent_session_id()
    ));
    match policy {
        Some(policy) => notice.push_str(&format!("当前策略：{}\n", policy.label())),
        None if permission == PermissionWindow::AwaitingChoice => notice.push_str(
            "当前策略：等待你选择（继续 / 做完已开始的，别再开新请求 / 停止）。不选时已开始的调用在收尾，新的受管付费调用暂停。\n",
        ),
        None => notice.push_str("当前策略：尚未进入收尾\n"),
    }
    let running = |tasks: &[CloseoutTask]| {
        tasks
            .iter()
            .filter(|task| task.status == BackgroundTaskStatus::Running)
            .count()
    };
    let local = running(still_running);
    let total = local + running(wrapping_up);
    let queued = still_running.len() + wrapping_up.len() - total;
    notice.push_str(&format!(
        "仍在运行：{total} 个任务，其中 {local} 个已确认只在本地运行。排队中：{queued} 个任务。\n"
    ));
    for task in still_running {
        notice.push_str(&format!("  - {}\n", task.describe()));
    }
    notice.push_str(&format!(
        "可能产生费用的任务：{} 个（受管请求的运行状态见下方回执；外部命令的内部请求状态未知）\n",
        wrapping_up.len()
    ));
    for task in wrapping_up {
        notice.push_str(&format!("  - {}\n", task.describe()));
    }
    notice.push_str(&format!(
        "当前会话新任务允许启动受管付费调用：{}\n",
        if can_start_new_paid_calls {
            "是"
        } else {
            "否"
        }
    ));
    notice.push_str("受管模型请求在提交传输时检查许可。外部进程内部调用、后台 Work 发起的 shell 及自定义模型实现仍可能产生费用，内部请求不受逐次约束。\n");
    notice.push_str(&format!("{}\n", permission.describe(now_ms)));
    notice.push_str(&format!(
        "{}\n",
        describe_remaining_budget(remaining_budget_usd)
    ));
    notice.push_str(&format!("{}\n", stop_entry.describe()));
    notice.push_str(&format!(
        "关联任务记录：{} 条。以下受管请求回执以本机传输时间为准，上游扣费未知。\n",
        book.receipts().len()
    ));
    if !external_caveats.is_empty() {
        notice.push_str("外部/未知命令限制：\n");
        for caveat in external_caveats {
            notice.push_str(&format!("  - {caveat}\n"));
        }
    }
    notice
}

fn describe_remaining_budget(remaining: Option<f64>) -> String {
    match remaining {
        Some(value) if value.is_finite() => format!("剩余额度：{value:.4} USD"),
        _ => "剩余额度：未知（没有绑定可计量的 Work 预算；未知不等于没有费用）".to_string(),
    }
}
