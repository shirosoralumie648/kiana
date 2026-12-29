//! Explicit decisions for delivery ambiguity; never starts a retry.

use serde_json::Value;

use super::BatchError;
use super::store::{BatchItemStatus, BatchStore, confirm_received, now_ms};

impl BatchStore {
    /// Confirms one ambiguous delivery against its receipt; retry requires a separate run.
    pub fn review_delivery(
        &self,
        batch_id: &str,
        index: usize,
        receipt_id: &str,
        decision: &str,
    ) -> Result<(), BatchError> {
        let _claim = self
            .claim(batch_id)
            .ok_or_else(|| BatchError::State("batch is busy".into()))?;
        let spec = self.load_spec(batch_id)?;
        let mut record = self
            .load_items(&spec)?
            .into_iter()
            .find(|item| item.index == index)
            .ok_or_else(|| BatchError::State("batch item not found".into()))?;
        let reason = record.review_reason.as_deref();
        let legacy = reason == Some("旧格式无法区分 null 和缺失结果，请人工核对");
        let missing = reason == Some("执行者没有交付结果，请人工核对");
        if record.status != BatchItemStatus::NeedsReconciliation
            || !(legacy || missing)
            || record
                .receipt
                .as_ref()
                .is_some_and(|receipt| receipt.external_write)
            || record
                .receipt
                .as_ref()
                .map_or("none", |receipt| receipt.id.as_str())
                != receipt_id
        {
            return Err(BatchError::State(
                "item or receipt changed; inspect status again".into(),
            ));
        }
        let receipt = record.receipt.as_ref().ok_or_else(|| {
            BatchError::State("缺少回执，不能确认费用或重试；请先人工核对账单".into())
        })?;
        receipt.validate().map_err(BatchError::State)?;
        if (record.attempt_cost_usd - receipt.cost_usd).abs() > 1e-9
            || record.attempt_tokens != receipt.tokens
        {
            return Err(BatchError::State(
                "回执与记录费用不一致，请先人工核对账单".into(),
            ));
        }
        match decision {
            "null" if legacy => {
                record.result = Some(Value::Null);
                record.status = BatchItemStatus::Received;
                confirm_received(&mut record).map_err(BatchError::State)?;
            }
            "missing" => {
                record.status = BatchItemStatus::Failed;
                record.error = Some("用户确认没有交付；可单项重试".into());
            }
            _ => {
                return Err(BatchError::State(
                    "decision must be null (legacy only) or missing".into(),
                ));
            }
        }
        record.review_reason = record.prior_review_reason.take();
        if decision == "null"
            && record.result_input_version.as_deref() != Some(record.input_version.as_str())
        {
            record.review_reason = Some(match record.review_reason.take() {
                Some(reason) => format!("{reason}；结果版本无法确认，须复核来源"),
                None => "结果版本无法确认，须复核来源".into(),
            });
        }
        record.needs_review = record.prior_needs_review || record.review_reason.is_some();
        record.prior_needs_review = false;
        record.updated_at_ms = now_ms();
        self.save_item(batch_id, &record)
    }
}
