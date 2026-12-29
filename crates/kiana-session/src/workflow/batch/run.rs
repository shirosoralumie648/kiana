//! Batch execution: recovery, pause/budget gating, and per-item persistence.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use futures::stream::{FuturesUnordered, StreamExt};
use tokio_util::sync::CancellationToken;

use super::BatchError;
use super::accounting::accounting_unsettled;
use super::manifest::BatchSpec;
use super::store::{BatchItemRecord, BatchItemStatus, BatchStore, confirm_received, now_ms};
use super::worker::{BatchItem, BatchWorkOutput, BatchWorker, BatchWorkerError};
use crate::subagent::result::sha256_hex;

type ItemFuture =
    Pin<Box<dyn Future<Output = (usize, String, Result<BatchWorkOutput, BatchWorkerError>)>>>;

/// In-memory pause and cancellation control shared with running workers.
#[derive(Clone)]
pub struct BatchControl {
    paused: Rc<Cell<bool>>,
    cancel: CancellationToken,
}

impl BatchControl {
    /// Creates an unpaused, uncancelled control handle.
    pub fn new() -> Self {
        Self::bound_to(CancellationToken::new())
    }

    /// Creates a control handle that ends together with `cancel`.
    pub fn bound_to(cancel: CancellationToken) -> Self {
        Self {
            paused: Rc::new(Cell::new(false)),
            cancel,
        }
    }

    /// Stops dispatching new items while letting in-flight items finish.
    #[cfg(test)]
    pub fn pause(&self) {
        self.paused.set(true);
    }

    /// Returns whether pause was requested.
    pub fn is_paused(&self) -> bool {
        self.paused.get()
    }

    /// Returns the cancellation token passed to workers.
    pub fn token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Returns whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

impl Default for BatchControl {
    fn default() -> Self {
        Self::new()
    }
}

/// Which items a run selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    Pending,
    FailedOnly,
    FailedIndex(usize),
}

/// Why a run stopped dispatching before exhausting its candidate list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchStopReason {
    Paused,
    BudgetExhausted,
    /// At least one attempted item has no settled accounting receipt.
    AccountingUncertain,
    Cancelled,
}

/// Totals and stop reason returned after a run finishes.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchRunReport {
    pub batch_id: String,
    pub dispatched: usize,
    pub saved: usize,
    pub failed: usize,
    pub needs_reconciliation: usize,
    pub pending: usize,
    /// Held back because the source changed after the import.
    pub outdated: usize,
    pub recovered_saved: usize,
    pub recovered_reconciliation: usize,
    pub stop: Option<BatchStopReason>,
    pub spent_cost_usd: f64,
    pub spent_tokens: u64,
}

impl BatchRunReport {
    pub(super) fn empty(batch_id: &str) -> Self {
        Self {
            batch_id: batch_id.to_string(),
            dispatched: 0,
            saved: 0,
            failed: 0,
            needs_reconciliation: 0,
            pending: 0,
            outdated: 0,
            recovered_saved: 0,
            recovered_reconciliation: 0,
            stop: None,
            spent_cost_usd: 0.0,
            spent_tokens: 0,
        }
    }

    fn fill_totals(&mut self, spec: &BatchSpec, records: &[BatchItemRecord]) {
        for (row, record) in spec.rows.iter().zip(records.iter()) {
            if row.removed || record.removed {
                continue;
            }
            match record.status {
                BatchItemStatus::Saved => self.saved += 1,
                BatchItemStatus::Failed => self.failed += 1,
                BatchItemStatus::NeedsReconciliation => self.needs_reconciliation += 1,
                BatchItemStatus::Pending => self.pending += 1,
                BatchItemStatus::Running | BatchItemStatus::Received => {}
            }
        }
        let (cost, tokens) = spent(records);
        self.spent_cost_usd = cost;
        self.spent_tokens = tokens;
    }
}

/// Executes a batch spec against a worker while persisting each item independently.
pub struct BatchRun {
    store: BatchStore,
    spec: BatchSpec,
    worker: Rc<dyn BatchWorker>,
    control: BatchControl,
}

impl BatchRun {
    /// Creates a run for one stored batch spec.
    pub fn new(
        store: BatchStore,
        spec: BatchSpec,
        worker: Rc<dyn BatchWorker>,
        control: BatchControl,
    ) -> Self {
        Self {
            store,
            spec,
            worker,
            control,
        }
    }

    /// Recovers prior state, then runs selected items up to the concurrency and budget limits.
    pub async fn execute(&self, mode: RunMode) -> Result<BatchRunReport, BatchError> {
        let batch_id = self.spec.batch_id.clone();
        let mut records = self.store.load_items(&self.spec)?;
        let mut report = BatchRunReport::empty(&batch_id);
        recover_records(&self.store, &self.spec, &mut records, &mut report)?;
        self.mark_missing(&mut records)?;
        let positions = self
            .spec
            .rows
            .iter()
            .enumerate()
            .map(|(position, row)| (row.index, position))
            .collect::<BTreeMap<_, _>>();
        let candidates = select_candidates(&self.spec, &records, mode);
        let concurrency = self.spec.limits.concurrency.clamp(1, 32);
        let mut pending: FuturesUnordered<ItemFuture> = FuturesUnordered::new();
        let mut next = 0usize;
        let mut stop = None;
        loop {
            while pending.len() < concurrency && stop.is_none() {
                if next >= candidates.len() {
                    break;
                }
                if let Some(reason) =
                    dispatch_gate(&self.control, &self.store, &self.spec, &records)?
                {
                    stop = Some(reason);
                    break;
                }
                let position = candidates[next];
                next += 1;
                if let Some(problem) = source_problem(&self.spec, position) {
                    let record = &mut records[position];
                    record.error = Some(problem);
                    record.updated_at_ms = now_ms();
                    self.store.save_item(&batch_id, record)?;
                    report.outdated += 1;
                    continue;
                }
                let item = self.item(position);
                self.begin_attempt(&batch_id, &mut records[position])?;
                report.dispatched += 1;
                let worker = self.worker.clone();
                let cancel = self.control.token();
                pending.push(Box::pin(async move {
                    let result = worker.run(&item, &cancel).await;
                    (item.index, item.id, result)
                }));
            }
            let Some((index, id, result)) = pending.next().await else {
                break;
            };
            let position = positions
                .get(&index)
                .copied()
                .ok_or_else(|| BatchError::State(format!("unknown batch item index {index}")))?;
            if records[position].id != id {
                return Err(BatchError::State(format!(
                    "item {id} does not match record {}",
                    records[position].id
                )));
            }
            apply_result(&self.store, &batch_id, &mut records[position], result)?;
        }
        report.stop = stop;
        report.fill_totals(&self.spec, &records);
        Ok(report)
    }

    fn item(&self, position: usize) -> BatchItem {
        let row = &self.spec.rows[position];
        BatchItem {
            index: row.index,
            id: row.id.clone(),
            source: row.source.clone(),
            source_path: std::path::PathBuf::from(&row.source_path),
            task: row.task.clone(),
            source_version: row.source_version.clone(),
            task_version: row.task_version.clone(),
            input_version: row.input_version.clone(),
        }
    }

    fn begin_attempt(
        &self,
        batch_id: &str,
        record: &mut BatchItemRecord,
    ) -> Result<(), BatchError> {
        if accounting_unsettled(record) {
            return Err(BatchError::State("费用未结算，不能补跑".into()));
        }
        if record.no_dispatch.is_some()
            || matches!(
                record.error.as_deref(),
                Some("用户确认没有交付；可单项重试" | "用户确认补跑，旧结果待归档")
            )
        {
            record
                .prior_attempts
                .push(super::store::BatchAttemptEvidence {
                    result: record.result.clone(),
                    result_is_null: matches!(record.result, Some(serde_json::Value::Null)),
                    result_input_version: record.result_input_version.clone(),
                    claimed_result_input_version: record.claimed_result_input_version.clone(),
                    result_source_path: record.result_source_path.clone(),
                    result_source_version: record.result_source_version.clone(),
                    receipt: record.receipt.clone(),
                    manual_settlement: record.manual_settlement.clone(),
                    no_dispatch: record.no_dispatch.clone(),
                    citations: record.citations.clone(),
                    cost_usd: record.attempt_cost_usd,
                    tokens: record.attempt_tokens,
                });
            record.citations.clear();
            record.result = None;
            record.result_input_version = None;
            record.claimed_result_input_version = None;
            record.result_source_path = None;
            record.result_source_version = None;
        }
        record.status = BatchItemStatus::Running;
        record.attempts += 1;
        record.attempt_cost_usd = 0.0;
        record.attempt_tokens = 0;
        record.receipt = None;
        record.partial_accounting = None;
        record.manual_settlement = None;
        record.no_dispatch = None;
        record.error = None;
        record.updated_at_ms = now_ms();
        self.store.save_item(batch_id, record)
    }

    fn mark_missing(&self, records: &mut [BatchItemRecord]) -> Result<(), BatchError> {
        for (position, row) in self.spec.rows.iter().enumerate() {
            if row.removed || !row.missing {
                continue;
            }
            let record = &mut records[position];
            if record.status == BatchItemStatus::Pending {
                record.status = BatchItemStatus::Failed;
                record.error = Some(format!("missing source file: {}", row.source_path));
                record.updated_at_ms = now_ms();
                self.store.save_item(&self.spec.batch_id, record)?;
            }
        }
        Ok(())
    }
}

pub(super) fn dispatch_gate(
    control: &BatchControl,
    store: &BatchStore,
    spec: &BatchSpec,
    records: &[BatchItemRecord],
) -> Result<Option<BatchStopReason>, BatchError> {
    if control.is_cancelled() {
        return Ok(Some(BatchStopReason::Cancelled));
    }
    if control.is_paused() || store.is_paused(&spec.batch_id)? {
        return Ok(Some(BatchStopReason::Paused));
    }
    if records.iter().any(|record| accounting_unsettled(record)) {
        return Ok(Some(BatchStopReason::AccountingUncertain));
    }
    let (cost, tokens) = spent(records);
    if budget_exhausted(&spec.limits, cost, tokens) {
        return Ok(Some(BatchStopReason::BudgetExhausted));
    }
    Ok(None)
}

pub(super) fn select_candidates(
    spec: &BatchSpec,
    records: &[BatchItemRecord],
    mode: RunMode,
) -> Vec<usize> {
    spec.rows
        .iter()
        .enumerate()
        .filter_map(|(position, row)| {
            if row.removed || row.missing || records[position].needs_review {
                return None;
            }
            let status = records[position].status;
            let selected = match mode {
                RunMode::Pending => status == BatchItemStatus::Pending,
                RunMode::FailedOnly => status == BatchItemStatus::Failed,
                RunMode::FailedIndex(index) => {
                    row.index == index && status == BatchItemStatus::Failed
                }
            };
            selected.then_some(position)
        })
        .collect()
}

pub(super) fn recover_records(
    store: &BatchStore,
    spec: &BatchSpec,
    records: &mut [BatchItemRecord],
    report: &mut BatchRunReport,
) -> Result<(), BatchError> {
    for record in records.iter_mut() {
        match record.status {
            BatchItemStatus::Running => {
                record.status = BatchItemStatus::NeedsReconciliation;
                record.error = Some(
                    "dispatch outcome unknown after restart; reconcile before retrying".into(),
                );
                record.updated_at_ms = now_ms();
                store.save_item(&spec.batch_id, record)?;
                report.recovered_reconciliation += 1;
            }
            BatchItemStatus::Received => {
                match confirm_received(record) {
                    Ok(()) => report.recovered_saved += 1,
                    Err(error) => {
                        record.status = BatchItemStatus::NeedsReconciliation;
                        record.error = Some(format!("receipt check failed: {error}"));
                        report.recovered_reconciliation += 1;
                    }
                }
                record.updated_at_ms = now_ms();
                store.save_item(&spec.batch_id, record)?;
            }
            BatchItemStatus::Failed
                if record
                    .receipt
                    .as_ref()
                    .is_some_and(|receipt| receipt.external_write) =>
            {
                record.status = BatchItemStatus::NeedsReconciliation;
                record.error =
                    Some("external write outcome unknown; reconcile before retrying".into());
                record.updated_at_ms = now_ms();
                store.save_item(&spec.batch_id, record)?;
                report.recovered_reconciliation += 1;
            }
            _ => {}
        }
    }
    Ok(())
}

/// The preview and the recorded versions describe the source as it was at
/// import. A changed file waits for a recheck instead of running under them.
fn source_problem(spec: &BatchSpec, position: usize) -> Option<String> {
    let row = &spec.rows[position];
    let found = std::fs::read(&row.source_path);
    if found.is_ok_and(|bytes| sha256_hex(&bytes) == row.source_version) {
        return None;
    }
    Some(format!(
        "材料在导入后改过或读不到了：{}。先运行 /work batch recheck {} {} 再跑",
        row.source, spec.batch_id, spec.manifest_path
    ))
}

fn spent(records: &[BatchItemRecord]) -> (f64, u64) {
    let mut cost = 0.0;
    let mut tokens = 0u64;
    for record in records {
        cost += record.cost_usd;
        tokens = tokens.saturating_add(record.tokens);
    }
    (cost, tokens)
}

fn budget_exhausted(limits: &super::manifest::BatchLimits, cost: f64, tokens: u64) -> bool {
    limits.max_cost_usd.is_some_and(|max| cost + 1e-9 >= max)
        || limits.max_tokens.is_some_and(|max| tokens >= max)
}

fn apply_result(
    store: &BatchStore,
    batch_id: &str,
    record: &mut BatchItemRecord,
    result: Result<BatchWorkOutput, BatchWorkerError>,
) -> Result<(), BatchError> {
    match result {
        Ok(output) => apply_success(record, output),
        Err(error) => apply_error(record, error),
    }
    record.updated_at_ms = now_ms();
    store.save_item(batch_id, record)
}

fn apply_success(record: &mut BatchItemRecord, output: BatchWorkOutput) {
    let receipt = output.receipt;
    let observed = output.observed_source_version;
    record.result = Some(output.result);
    record.citations = output.citations;
    record.claimed_result_input_version = None;
    record.source_review_pending = false;
    record.source_prior_needs_review = false;
    record.source_prior_review_reason = None;
    record.result_source_path = observed.as_ref().map(|_| record.source_path.clone());
    record.result_source_version = observed.clone();
    record.result_input_version = observed
        .as_ref()
        .map(|version| sha256_hex(format!("{version}:{}", record.task_version).as_bytes()));
    if let Err(error) = receipt.validate() {
        record.status = BatchItemStatus::NeedsReconciliation;
        record.needs_review = true;
        record.receipt = Some(receipt);
        record.error = Some(format!("invalid receipt: {error}"));
        return;
    }
    record.cost_usd += receipt.cost_usd;
    record.tokens = record.tokens.saturating_add(receipt.tokens);
    record.attempt_cost_usd = receipt.cost_usd;
    record.attempt_tokens = receipt.tokens;
    record.receipt = Some(receipt);
    record.status = BatchItemStatus::Received;
    record.error = None;
    if let Err(error) = confirm_received(record) {
        record.status = BatchItemStatus::NeedsReconciliation;
        record.needs_review = true;
        record.error = Some(format!("receipt check failed: {error}"));
    } else if observed.is_none() {
        record.status = BatchItemStatus::NeedsReconciliation;
        record.needs_review = true;
        record.review_reason = Some("无法确认模型收到的资料版本，请人工核对".into());
        record.source_review_pending = true;
    } else if record.result_input_version.as_deref() != Some(record.input_version.as_str()) {
        record.needs_review = true;
        record.review_reason = Some("模型读取的资料与导入版本不同，请人工核对".into());
        record.source_review_pending = true;
    } else {
        record.needs_review = false;
        record.review_reason = None;
    }
}

fn apply_error(record: &mut BatchItemRecord, error: BatchWorkerError) {
    record.no_dispatch = if !error.external_write
        && !error.delivery_uncertain
        && error.receipt.is_none()
        && error.partial_accounting.is_none()
    {
        error
            .no_dispatch
            .clone()
            .map(|source| super::store::BatchNoDispatchProof {
                attempt: record.attempts,
                source,
                reason: error.message.clone(),
                cost_usd: 0.0,
                tokens: 0,
            })
    } else {
        None
    };
    record.partial_accounting = error.partial_accounting.map(|mut partial| {
        partial.attempt = record.attempts;
        partial
    });
    let receipt = error.receipt;
    let external = error.external_write
        || receipt
            .as_ref()
            .is_some_and(|receipt| receipt.external_write);
    if let Some(receipt) = receipt {
        if receipt.validate().is_ok() {
            record.cost_usd += receipt.cost_usd;
            record.tokens = record.tokens.saturating_add(receipt.tokens);
            record.attempt_cost_usd = receipt.cost_usd;
            record.attempt_tokens = receipt.tokens;
        }
        record.receipt = Some(receipt);
    }
    if error.delivery_uncertain {
        record.citations = error.citations;
        record.status = BatchItemStatus::NeedsReconciliation;
        record.prior_needs_review = record.needs_review;
        record.needs_review = true;
        record.prior_review_reason = record.review_reason.take();
        record.review_reason = Some("执行者没有交付结果，请人工核对".into());
        record.error = Some(error.message);
    } else if external {
        record.status = BatchItemStatus::NeedsReconciliation;
        record.error = Some(format!(
            "{} (external write outcome unknown; reconcile before retrying)",
            error.message
        ));
    } else {
        record.status = BatchItemStatus::Failed;
        record.error = Some(error.message);
    }
}
