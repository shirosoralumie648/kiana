//! Durable per-batch storage, receipts, recheck, and input-order export.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::BatchError;
use super::manifest::{BatchRow, BatchSpec, resolve_manifest};
pub(super) use super::store_confirmation::{confirm_received, now_ms};

/// Current status of one batch item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchItemStatus {
    Pending,
    Running,
    Received,
    Saved,
    Failed,
    NeedsReconciliation,
}

impl BatchItemStatus {
    /// Stable lower-case name used in status and export text.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Received => "received",
            Self::Saved => "saved",
            Self::Failed => "failed",
            Self::NeedsReconciliation => "needs_reconciliation",
        }
    }
}

/// Citation back to the source location that supports a result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchCitation {
    pub source: String,
    pub location: String,
    #[serde(default)]
    pub quote: Option<String>,
}

/// Accounting and identity receipt returned by a worker attempt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchReceipt {
    pub id: String,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub external_write: bool,
}

impl BatchReceipt {
    /// Rejects empty ids and negative or non-finite costs.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.trim().is_empty() {
            return Err("receipt id is empty".into());
        }
        if !self.cost_usd.is_finite() || self.cost_usd < 0.0 {
            return Err("receipt cost must be a finite non-negative number".into());
        }
        Ok(())
    }
}

/// Evidence retained when a reviewed attempt is retried.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchAttemptEvidence {
    pub receipt: Option<BatchReceipt>,
    pub citations: Vec<BatchCitation>,
    pub cost_usd: f64,
    pub tokens: u64,
}

/// Persisted state of one batch item, stored independently by index.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchItemRecord {
    pub format_version: u32,
    pub index: usize,
    pub id: String,
    pub source: String,
    pub source_path: String,
    pub task: String,
    pub source_version: String,
    pub task_version: String,
    pub input_version: String,
    pub status: BatchItemStatus,
    pub attempts: u32,
    #[serde(default)]
    pub result: Option<Value>,
    /// Distinguishes an explicit null result from an absent result on disk.
    #[serde(default)]
    pub result_is_null: bool,
    #[serde(default)]
    pub prior_review_reason: Option<String>,
    #[serde(default)]
    pub prior_needs_review: bool,
    #[serde(default)]
    pub prior_attempts: Vec<BatchAttemptEvidence>,
    #[serde(default)]
    pub citations: Vec<BatchCitation>,
    #[serde(default)]
    pub receipt: Option<BatchReceipt>,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub attempt_cost_usd: f64,
    #[serde(default)]
    pub attempt_tokens: u64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub needs_review: bool,
    #[serde(default)]
    pub review_reason: Option<String>,
    #[serde(default)]
    pub result_input_version: Option<String>,
    #[serde(default)]
    pub removed: bool,
    #[serde(default)]
    pub updated_at_ms: i64,
}

/// Summary of a recheck against an updated manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRecheck {
    pub review: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub unchanged: usize,
}

/// Per-batch directory layout: `spec.json`, `paused`, and `items/<index>.json`.
#[derive(Debug, Clone)]
pub struct BatchStore {
    root: PathBuf,
}

impl BatchStore {
    /// Creates a store rooted at the given directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn batch_dir(&self, batch_id: &str) -> PathBuf {
        self.root.join(batch_id)
    }

    /// Reserves the batch for one run, or `None` while another one is going.
    pub fn claim(&self, batch_id: &str) -> Option<super::BatchClaim> {
        super::BatchClaim::take(self.batch_dir(batch_id))
    }

    /// Returns whether a run of this batch is going in this process.
    pub fn is_running(&self, batch_id: &str) -> bool {
        super::BatchClaim::held(&self.batch_dir(batch_id))
    }

    fn spec_path(&self, batch_id: &str) -> PathBuf {
        self.batch_dir(batch_id).join("spec.json")
    }

    fn pause_path(&self, batch_id: &str) -> PathBuf {
        self.batch_dir(batch_id).join("paused")
    }

    fn item_path(&self, batch_id: &str, index: usize) -> PathBuf {
        self.batch_dir(batch_id)
            .join("items")
            .join(format!("{index}.json"))
    }

    /// Persists the batch spec with its versioned format marker.
    pub fn save_spec(&self, spec: &BatchSpec) -> Result<(), BatchError> {
        let value =
            serde_json::to_value(spec).map_err(|error| BatchError::State(error.to_string()))?;
        let text = kiana_json::stringify_native_pretty(&value, 2);
        write_atomic(&self.spec_path(&spec.batch_id), &text)
    }

    /// Loads a previously saved batch spec.
    pub fn load_spec(&self, batch_id: &str) -> Result<BatchSpec, BatchError> {
        let path = self.spec_path(batch_id);
        if !path.exists() {
            return Err(BatchError::State(format!("batch {batch_id} was not found")));
        }
        let text = std::fs::read_to_string(&path)?;
        let value = kiana_json::parse_native(&text)
            .map_err(|error| BatchError::State(error.to_string()))?;
        let spec: BatchSpec =
            serde_json::from_value(value).map_err(|error| BatchError::State(error.to_string()))?;
        if spec.format_version != 1 {
            return Err(BatchError::State(format!(
                "unsupported batch format version {}",
                spec.format_version
            )));
        }
        if spec.batch_id != batch_id {
            return Err(BatchError::State(format!(
                "batch id {} does not match directory {batch_id}",
                spec.batch_id
            )));
        }
        Ok(spec)
    }

    /// Saves one item record atomically and independently of the other items.
    pub fn save_item(&self, batch_id: &str, record: &BatchItemRecord) -> Result<(), BatchError> {
        let mut persisted = record.clone();
        persisted.format_version = 2;
        persisted.result_is_null = matches!(record.result, Some(Value::Null));
        let value = serde_json::to_value(&persisted)
            .map_err(|error| BatchError::State(error.to_string()))?;
        let text = kiana_json::stringify_native_pretty(&value, 2);
        let path = self.item_path(batch_id, record.index);
        super::store_migration::backup_v1(&path)?;
        write_atomic(&path, &text)
    }

    fn load_item(
        &self,
        batch_id: &str,
        index: usize,
    ) -> Result<Option<BatchItemRecord>, BatchError> {
        let path = self.item_path(batch_id, index);
        if !path.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)?;
        let value = kiana_json::parse_native(&text)
            .map_err(|error| BatchError::State(error.to_string()))?;
        super::store_migration::validate_wire(&value)?;
        let mut record: BatchItemRecord =
            serde_json::from_value(value).map_err(|error| BatchError::State(error.to_string()))?;
        super::store_migration::normalize(&mut record)?;
        Ok(Some(record))
    }

    /// Loads records aligned to the spec rows, creating pending defaults for new rows.
    pub fn load_items(&self, spec: &BatchSpec) -> Result<Vec<BatchItemRecord>, BatchError> {
        let mut items = Vec::with_capacity(spec.rows.len());
        for row in &spec.rows {
            let record = match self.load_item(&spec.batch_id, row.index)? {
                Some(record) => {
                    if record.id != row.id || record.index != row.index {
                        return Err(BatchError::State(format!(
                            "stored item {} does not match manifest row {} (#{})",
                            record.id, row.id, row.index
                        )));
                    }
                    record
                }
                None => pending_record(row),
            };
            items.push(record);
        }
        Ok(items)
    }

    /// Sets or clears the durable pause flag checked before every dispatch.
    pub fn set_paused(&self, batch_id: &str, paused: bool) -> Result<(), BatchError> {
        let path = self.pause_path(batch_id);
        if paused {
            write_atomic(&path, "1\n")
        } else if path.exists() {
            std::fs::remove_file(path)?;
            Ok(())
        } else {
            Ok(())
        }
    }

    /// Returns whether the durable pause flag is set.
    pub fn is_paused(&self, batch_id: &str) -> Result<bool, BatchError> {
        Ok(self.pause_path(batch_id).exists())
    }

    /// Compares an updated manifest with stored rows and flags stale results for review.
    pub fn recheck(
        &self,
        spec: &BatchSpec,
        manifest_path: &Path,
    ) -> Result<BatchRecheck, BatchError> {
        let (manifest, entries) = resolve_manifest(manifest_path)?;
        let mut rows = spec.rows.clone();
        let mut records = self.load_items(spec)?;
        let positions = rows
            .iter()
            .enumerate()
            .map(|(position, row)| (row.id.clone(), position))
            .collect::<BTreeMap<_, _>>();
        let mut next_index = rows.iter().map(|row| row.index).max().unwrap_or(0) + 1;
        let mut review = Vec::new();
        let mut added = Vec::new();
        let mut unchanged = 0usize;
        let mut seen = std::collections::BTreeSet::new();
        for entry in entries {
            seen.insert(entry.id.clone());
            if let Some(&position) = positions.get(&entry.id) {
                self.update_existing(
                    spec,
                    &mut rows[position],
                    &mut records[position],
                    entry,
                    &mut review,
                    &mut unchanged,
                )?;
            } else {
                let row = BatchRow {
                    index: next_index,
                    id: entry.id.clone(),
                    source: entry.source,
                    source_path: entry.source_path,
                    task: entry.task,
                    source_version: entry.source_version,
                    task_version: entry.task_version,
                    input_version: entry.input_version,
                    missing: entry.missing,
                    removed: false,
                };
                next_index += 1;
                let record = pending_record(&row);
                self.save_item(&spec.batch_id, &record)?;
                added.push(entry.id);
                rows.push(row);
                records.push(record);
            }
        }
        let removed = self.mark_removed(spec, &mut rows, &mut records, &seen)?;
        let updated = BatchSpec {
            format_version: spec.format_version,
            batch_id: spec.batch_id.clone(),
            manifest_path: manifest,
            rows,
            limits: spec.limits.clone(),
        };
        self.save_spec(&updated)?;
        Ok(BatchRecheck {
            review,
            added,
            removed,
            unchanged,
        })
    }

    fn update_existing(
        &self,
        spec: &BatchSpec,
        row: &mut BatchRow,
        record: &mut BatchItemRecord,
        entry: super::manifest::ManifestEntry,
        review: &mut Vec<String>,
        unchanged: &mut usize,
    ) -> Result<(), BatchError> {
        let old_row = row.clone();
        let changed = old_row.source != entry.source
            || old_row.source_path != entry.source_path
            || old_row.task != entry.task
            || old_row.source_version != entry.source_version
            || old_row.task_version != entry.task_version
            || old_row.input_version != entry.input_version;
        if !changed {
            if old_row.removed {
                row.removed = false;
                record.removed = false;
                record.updated_at_ms = now_ms();
                self.save_item(&spec.batch_id, record)?;
            }
            *unchanged += 1;
            return Ok(());
        }
        let mut reasons = Vec::new();
        if old_row.source != entry.source || old_row.source_path != entry.source_path {
            reasons.push("来源");
        }
        if old_row.source_version != entry.source_version {
            reasons.push("材料内容");
        }
        if old_row.task != entry.task || old_row.task_version != entry.task_version {
            reasons.push("任务要求");
        }
        let index = old_row.index;
        *row = BatchRow {
            index,
            id: entry.id.clone(),
            source: entry.source,
            source_path: entry.source_path,
            task: entry.task,
            source_version: entry.source_version,
            task_version: entry.task_version,
            input_version: entry.input_version,
            missing: entry.missing,
            removed: false,
        };
        let old_input_version = record.input_version.clone();
        let has_result = record.result.is_some();
        record.source = row.source.clone();
        record.source_path = row.source_path.clone();
        record.task = row.task.clone();
        record.source_version = row.source_version.clone();
        record.task_version = row.task_version.clone();
        record.input_version = row.input_version.clone();
        record.removed = false;
        if record.status == BatchItemStatus::Pending {
            record.error = None;
        }
        if has_result {
            if record.result_input_version.is_none() {
                record.result_input_version = Some(old_input_version);
            }
            record.needs_review = true;
            record.review_reason = Some(format!(
                "材料或任务要求已改版（{}），旧结果需要复核",
                reasons.join("、")
            ));
            review.push(row.id.clone());
        }
        record.updated_at_ms = now_ms();
        self.save_item(&spec.batch_id, record)?;
        Ok(())
    }

    fn mark_removed(
        &self,
        spec: &BatchSpec,
        rows: &mut [BatchRow],
        records: &mut [BatchItemRecord],
        seen: &std::collections::BTreeSet<String>,
    ) -> Result<Vec<String>, BatchError> {
        let mut removed = Vec::new();
        for (position, row) in rows.iter_mut().enumerate() {
            if row.removed || seen.contains(&row.id) {
                continue;
            }
            row.removed = true;
            records[position].removed = true;
            records[position].updated_at_ms = now_ms();
            self.save_item(&spec.batch_id, &records[position])?;
            removed.push(row.id.clone());
        }
        Ok(removed)
    }

    /// Exports all rows in input order, never in completion order.
    pub fn export_csv(&self, batch_id: &str) -> Result<String, BatchError> {
        let spec = self.load_spec(batch_id)?;
        let records = self.load_items(&spec)?;
        let header = [
            "index",
            "id",
            "source",
            "input_version",
            "source_version",
            "task_version",
            "task",
            "status",
            "attempts",
            "needs_review",
            "result_input_version",
            "result",
            "citations",
            "receipt_id",
            "cost_usd",
            "tokens",
            "error",
            "review_reason",
            "removed",
            "prior_attempts",
        ];
        let mut lines = vec![header.join(",")];
        for (row, record) in spec.rows.iter().zip(records.iter()) {
            if record.id != row.id || record.index != row.index {
                return Err(BatchError::State(format!(
                    "record {} does not match manifest row {}",
                    record.id, row.id
                )));
            }
            let result_text = match &record.result {
                None => String::new(),
                Some(Value::String(text)) => text.clone(),
                Some(value) => kiana_json::stringify_native(value),
            };
            let citations = record
                .citations
                .iter()
                .map(|citation| format!("{}:{}", citation.source, citation.location))
                .collect::<Vec<_>>()
                .join("; ");
            let fields = [
                row.index.to_string(),
                row.id.clone(),
                row.source.clone(),
                row.input_version.clone(),
                row.source_version.clone(),
                row.task_version.clone(),
                row.task.clone(),
                record.status.as_str().to_string(),
                record.attempts.to_string(),
                record.needs_review.to_string(),
                record.result_input_version.clone().unwrap_or_default(),
                result_text,
                citations,
                record
                    .receipt
                    .as_ref()
                    .map_or_else(String::new, |receipt| receipt.id.clone()),
                format!("{:.6}", record.cost_usd),
                record.tokens.to_string(),
                record.error.clone().unwrap_or_default(),
                record.review_reason.clone().unwrap_or_default(),
                (row.removed || record.removed).to_string(),
                kiana_json::stringify_native(
                    &serde_json::to_value(&record.prior_attempts)
                        .map_err(|error| BatchError::State(error.to_string()))?,
                ),
            ];
            lines.push(
                fields
                    .iter()
                    .map(|field| csv_escape(field))
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
        Ok(lines.join("\n") + "\n")
    }
}

fn pending_record(row: &BatchRow) -> BatchItemRecord {
    BatchItemRecord {
        format_version: 1,
        index: row.index,
        id: row.id.clone(),
        source: row.source.clone(),
        source_path: row.source_path.clone(),
        task: row.task.clone(),
        source_version: row.source_version.clone(),
        task_version: row.task_version.clone(),
        input_version: row.input_version.clone(),
        status: BatchItemStatus::Pending,
        attempts: 0,
        result: None,
        result_is_null: false,
        prior_review_reason: None,
        prior_needs_review: false,
        prior_attempts: Vec::new(),
        citations: Vec::new(),
        receipt: None,
        cost_usd: 0.0,
        tokens: 0,
        attempt_cost_usd: 0.0,
        attempt_tokens: 0,
        error: None,
        needs_review: false,
        review_reason: None,
        result_input_version: None,
        removed: row.removed,
        updated_at_ms: now_ms(),
    }
}

fn write_atomic(path: &Path, text: &str) -> Result<(), BatchError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    kiana_core::atomic_file::write_atomic(
        path,
        text.as_bytes(),
        kiana_core::atomic_file::AtomicWriteMode::ProjectShared,
    )?;
    Ok(())
}

fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}
