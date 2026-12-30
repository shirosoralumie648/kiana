//! Explicit decisions for delivery ambiguity; never starts a retry.

use serde_json::Value;

use super::BatchError;
use super::store::{BatchItemStatus, BatchManualSettlement, BatchStore, confirm_received, now_ms};

pub(crate) struct VerifiedBill<'a> {
    pub cost_usd: f64,
    pub tokens: u64,
    pub source: &'a str,
}

impl BatchStore {
    /// Records a user's verified final bill without starting another attempt.
    pub fn settle_accounting(
        &self,
        batch_id: &str,
        index: usize,
        attempt: u32,
        agent_id: &str,
        VerifiedBill {
            cost_usd,
            tokens,
            source,
        }: VerifiedBill<'_>,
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
        let observed = record
            .partial_accounting
            .clone()
            .ok_or_else(|| BatchError::State("缺少可信的部分费用观察，不能解除阻塞".into()))?;
        if record.status != BatchItemStatus::NeedsReconciliation
            || attempt == 0
            || record.attempts != attempt
            || observed.attempt != attempt
            || observed.agent_id != agent_id
            || agent_id.trim().is_empty()
            || source.trim().is_empty()
            || observed.observation.trim().is_empty()
            || record.manual_settlement.is_some()
            || record
                .receipt
                .as_ref()
                .is_some_and(|receipt| receipt.validate().is_ok())
            || !observed.cost_usd.is_finite()
            || observed.cost_usd < 0.0
            || !cost_usd.is_finite()
            || cost_usd < observed.cost_usd
            || tokens < observed.tokens
            || !record.cost_usd.is_finite()
            || !record.attempt_cost_usd.is_finite()
            || record.attempt_cost_usd < 0.0
            || record.cost_usd < record.attempt_cost_usd
            || record.tokens < record.attempt_tokens
        {
            return Err(BatchError::State(
                "核账信息无效或尝试已变化；请重新查看状态".into(),
            ));
        }
        let total = record.cost_usd - record.attempt_cost_usd + cost_usd;
        let total_tokens = (record.tokens - record.attempt_tokens)
            .checked_add(tokens)
            .ok_or_else(|| BatchError::State("token 总数溢出".into()))?;
        if !total.is_finite() {
            return Err(BatchError::State("费用总数溢出".into()));
        }
        record.cost_usd = total;
        record.tokens = total_tokens;
        record.attempt_cost_usd = cost_usd;
        record.attempt_tokens = tokens;
        record.manual_settlement = Some(BatchManualSettlement {
            attempt,
            agent_id: agent_id.to_owned(),
            cost_usd,
            tokens,
            source: source.to_owned(),
            stopped_confirmed: true,
            observed,
            settled_at_ms: now_ms(),
        });
        record.updated_at_ms = now_ms();
        self.save_item(batch_id, &record)
    }
    /// Confirms one ambiguous delivery against its receipt; retry requires a separate run.
    pub fn review_delivery(
        &self,
        batch_id: &str,
        index: usize,
        receipt_id: &str,
        decision: &str,
    ) -> Result<(), BatchError> {
        self.review_delivery_inner(batch_id, index, receipt_id, decision, None)
    }

    /// Reviews a manually settled delivery bound to its attempt.
    pub fn review_manual_delivery(
        &self,
        batch_id: &str,
        index: usize,
        attempt: u32,
        receipt_id: &str,
        decision: &str,
    ) -> Result<(), BatchError> {
        self.review_delivery_inner(batch_id, index, receipt_id, decision, Some(attempt))
    }

    fn review_delivery_inner(
        &self,
        batch_id: &str,
        index: usize,
        receipt_id: &str,
        decision: &str,
        expected_attempt: Option<u32>,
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
            || expected_attempt.is_some_and(|attempt| attempt != record.attempts)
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
        if let Some(receipt) = record
            .receipt
            .as_ref()
            .filter(|receipt| receipt.validate().is_ok())
        {
            if (record.attempt_cost_usd - receipt.cost_usd).abs() > 1e-9
                || record.attempt_tokens != receipt.tokens
            {
                return Err(BatchError::State(
                    "回执与记录费用不一致，请先人工核对账单".into(),
                ));
            }
        } else if expected_attempt != Some(record.attempts)
            || !super::accounting::manual_accounting_valid(&record)
        {
            return Err(BatchError::State(
                "缺少已核实的费用；请先人工核对账单".into(),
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
            record.source_review_pending = true;
            record.source_prior_needs_review = record.prior_needs_review;
            record.source_prior_review_reason = record.review_reason.clone();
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
    /// Confirms a single source review for a later, separate retry.
    pub fn retry_reviewed_source(
        &self,
        batch_id: &str,
        index: usize,
        receipt_id: &str,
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
        if !record.source_review_pending || record.result.is_none() || !record.needs_review {
            return Err(BatchError::State("没有可确认的来源复核结果".into()));
        }
        let receipt = record
            .receipt
            .as_ref()
            .filter(|receipt| receipt.id == receipt_id && !receipt.external_write)
            .ok_or_else(|| BatchError::State("回执已变化、缺失或涉及外部写入".into()))?;
        receipt.validate().map_err(BatchError::State)?;
        if (record.attempt_cost_usd - receipt.cost_usd).abs() > 1e-9
            || record.attempt_tokens != receipt.tokens
        {
            return Err(BatchError::State(
                "回执与记录费用不一致，请先人工核对账单".into(),
            ));
        }
        record.status = BatchItemStatus::Failed;
        record.source_review_pending = false;
        record.needs_review =
            record.source_prior_needs_review || record.source_prior_review_reason.is_some();
        record.review_reason = record.source_prior_review_reason.take();
        record.source_prior_needs_review = false;
        record.error = Some("用户确认补跑，旧结果待归档".into());
        record.updated_at_ms = now_ms();
        self.save_item(batch_id, &record)
    }
}
