//! 扣费回执与按调用去重的回执簿。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::ChargeSource;
use crate::background::journal::{BackgroundTaskRecord, BackgroundTaskStatus, TaskUsage};

/// 单次后台调用的扣费回执。按 `call_id` 去重，启动时间、结束时间和扣费来源分开记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChargeReceipt {
    /// 调用 id（当前为 task id；同一调用的重复回执使用同一 id）。
    pub call_id: String,
    /// task id。
    pub task_id: String,
    /// 父会话 id。
    pub parent_session_id: String,
    /// 父 turn id。
    pub parent_turn_id: String,
    /// 产生任务的服务端工具名。
    pub tool: String,
    /// 扣费来源。
    pub charge_source: ChargeSource,
    /// 当前/终态状态。
    pub status: BackgroundTaskStatus,
    /// 启动时间（Unix 毫秒）。
    pub started_at_ms: u64,
    /// 结束时间（Unix 毫秒）；未结束时为 `None`。
    pub finished_at_ms: Option<u64>,
    /// token 用量（只取该调用自身的终态用量）。
    pub usage: TaskUsage,
    /// 估算费用（USD）；未知时为 `None`，不能当作 0。
    pub estimated_cost_usd: Option<f64>,
    /// 输出文件路径。
    pub output_path: String,
}

impl ChargeReceipt {
    /// 从 journal 记录构造回执。
    pub fn from_record(
        record: &BackgroundTaskRecord,
        charge_source: ChargeSource,
        estimated_cost_usd: Option<f64>,
    ) -> Self {
        let terminal = record.terminal.as_ref();
        Self {
            call_id: record.task_id.clone(),
            task_id: record.task_id.clone(),
            parent_session_id: record.parent_session_id.clone(),
            parent_turn_id: record.parent_turn_id.clone(),
            tool: record.tool.clone(),
            charge_source,
            status: record.status,
            started_at_ms: record.created_at_ms,
            finished_at_ms: terminal.map(|terminal| terminal.finished_at_ms),
            usage: terminal.map(|terminal| terminal.usage).unwrap_or_default(),
            estimated_cost_usd,
            output_path: record.output_path.clone(),
        }
    }

    /// 费用说明：未知费用不显示 0 元，也不显示已停止计费。
    pub fn cost_description(&self) -> String {
        if self.charge_source == ChargeSource::LocalOnly {
            return "费用说明：本地命令，不调用付费模型".to_string();
        }
        if !self.charge_source.observable() {
            return "费用未知（仍可能产生费用）".to_string();
        }
        match self.estimated_cost_usd {
            Some(cost) if cost.is_finite() && cost >= 0.0 => {
                format!("估算费用：{cost:.4} USD")
            }
            Some(_) | None => "费用未知（仍可能产生费用）".to_string(),
        }
    }

    /// 回执文字，分别列出启动时间、结束时间和扣费来源。
    pub fn describe(&self) -> String {
        let finished = self
            .finished_at_ms
            .map(|ms| format!("{ms} ms"))
            .unwrap_or_else(|| "未结束".to_string());
        format!(
            "调用 {}：启动时间 {} ms；结束时间 {}；扣费来源 {}（{}）；{}；状态 {}；用量 input={} output={} total={}；输出 {}",
            self.call_id,
            self.started_at_ms,
            finished,
            self.charge_source.label(),
            self.charge_source.as_str(),
            self.cost_description(),
            self.status.as_str(),
            self.usage.input_tokens,
            self.usage.output_tokens,
            self.usage.total_tokens,
            self.output_path,
        )
    }

    /// 结束提示（外部/未知命令明确仍可能产生费用）。
    pub fn completion_notice(&self) -> Option<String> {
        self.charge_source.completion_notice(self.status)
    }
}

/// 按调用 id 去重的回执簿。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChargeReceiptBook {
    receipts: BTreeMap<String, ChargeReceipt>,
}

impl ChargeReceiptBook {
    /// 新建空回执簿。
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录回执。同一 `call_id` 重复到达时只合并终态/结束时间，不重复计一次调用。
    ///
    /// 返回 `true` 表示首次记录，`false` 表示合并到了已有调用。
    pub fn record(&mut self, receipt: ChargeReceipt) -> bool {
        let Some(existing) = self.receipts.get_mut(&receipt.call_id) else {
            self.receipts.insert(receipt.call_id.clone(), receipt);
            return true;
        };
        existing.started_at_ms = existing.started_at_ms.min(receipt.started_at_ms);
        existing.finished_at_ms = match (existing.finished_at_ms, receipt.finished_at_ms) {
            (Some(left), Some(right)) => Some(left.max(right)),
            (Some(left), None) => Some(left),
            (None, Some(right)) => Some(right),
            (None, None) => None,
        };
        if existing.charge_source == ChargeSource::Unknown
            && receipt.charge_source != ChargeSource::Unknown
        {
            existing.charge_source = receipt.charge_source;
        }
        // 终态回执的 token 用量已经定稿，迟到的重复回执不能覆盖。
        let was_terminal = existing.status.is_terminal();
        if receipt.status.is_terminal() || !was_terminal {
            existing.status = receipt.status;
            if !was_terminal {
                existing.usage = receipt.usage;
            }
            existing.estimated_cost_usd =
                existing.estimated_cost_usd.or(receipt.estimated_cost_usd);
        }
        existing.output_path = receipt.output_path;
        false
    }

    /// 去重后的调用数。
    pub fn total_calls(&self) -> usize {
        self.receipts.len()
    }

    /// 是否没有回执。
    pub fn is_empty(&self) -> bool {
        self.receipts.is_empty()
    }

    /// 按 `call_id` 排序的回执。
    pub fn receipts(&self) -> Vec<&ChargeReceipt> {
        self.receipts.values().collect()
    }

    /// 已知估算费用合计（每次调用只计一次）。
    pub fn known_cost_usd(&self) -> f64 {
        self.receipts
            .values()
            .filter_map(|receipt| receipt.estimated_cost_usd)
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
            .sum()
    }

    /// 费用未知且可能产生费用的调用数。
    ///
    /// 无法观测的来源即使上游上报了 0 或其它估算值，也按费用未知计数。
    pub fn unknown_cost_calls(&self) -> usize {
        self.receipts
            .values()
            .filter(|receipt| {
                receipt.charge_source.may_incur_charges()
                    && (!receipt.charge_source.observable()
                        || receipt
                            .estimated_cost_usd
                            .is_none_or(|cost| !cost.is_finite() || cost < 0.0))
            })
            .count()
    }

    /// 回执合计文字。
    pub fn describe_totals(&self) -> String {
        let unknown = self.unknown_cost_calls();
        if unknown > 0 {
            format!(
                "回执：共 {} 次调用（已去重），已知估算费用 {:.4} USD，另有 {unknown} 次调用费用未知（仍可能产生费用）",
                self.total_calls(),
                self.known_cost_usd()
            )
        } else {
            format!(
                "回执：共 {} 次调用（已去重），已知估算费用 {:.4} USD",
                self.total_calls(),
                self.known_cost_usd()
            )
        }
    }

    /// 合计加逐条回执。
    pub fn describe(&self) -> String {
        let mut lines = vec![self.describe_totals()];
        lines.extend(self.receipts.values().map(ChargeReceipt::describe));
        lines.join("\n")
    }
}
