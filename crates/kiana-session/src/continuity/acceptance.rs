//! 按执行序号采集验收记录，签署后再加入会话记录集。关闭验收时跳过采集。

use std::path::Path;
use std::sync::atomic::Ordering;

use kiana_ai::types::JsonValue;

use crate::acceptance::{
    AcceptanceContext, AcceptanceReport, ExecutionRecord, evaluate_acceptance,
};
use crate::subagent::result::ReceiptStatus;

use super::ContinuityRuntime;

impl ContinuityRuntime {
    /// 采集一条运行时执行记录（验收证据）。没启用时返回 `None`。
    pub fn record_execution(
        &self,
        tool: &str,
        arguments: JsonValue,
        output: String,
        status: ReceiptStatus,
    ) -> Option<ExecutionRecord> {
        self.record_execution_with_receipt(tool, arguments, output, status, |_| {})
    }

    pub(crate) fn record_execution_with_receipt(
        &self,
        tool: &str,
        arguments: JsonValue,
        output: String,
        status: ReceiptStatus,
        sign: impl FnOnce(&mut ExecutionRecord),
    ) -> Option<ExecutionRecord> {
        if !self.acceptance {
            return None;
        }
        let seq = self.next_record_seq.fetch_add(1, Ordering::SeqCst);
        let mut record = ExecutionRecord::record(tool, arguments, output, status, seq, None);
        sign(&mut record);
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(record.clone());
        Some(record)
    }

    /// 当前采集到的全部执行记录（按完成顺序）。
    pub fn execution_records(&self) -> Vec<ExecutionRecord> {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 用已采集的记录判定 acceptance criteria。
    pub fn evaluate(&self, criteria: &[String], workdir: &Path) -> AcceptanceReport {
        let records = self.execution_records();
        evaluate_acceptance(criteria, &AcceptanceContext::new(workdir, &records))
    }
}
