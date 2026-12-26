//! Complete receipt for one Work run: goal, tickets, executor selection,
//! acceptance, rework and cost. Storage and export use canonical kiana-json.

use std::path::{Path, PathBuf};

use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use serde::{Deserialize, Serialize};

use super::super::{directory, private_bytes, private_directory};
use crate::acceptance::AcceptanceLeaf;
use crate::work_ops::sanitize_run_receipt;

mod validate;
use validate::{
    bundle_from_payload, compute_totals, parse_bundle, validate_payload, validate_receipt,
    validate_run_id,
};

const RECEIPT_VERSION: u32 = 1;
const MAX_RECEIPT_BYTES: u64 = 8 * 1024 * 1024;
const RECEIPTS_DIR: &str = "work-runs";
const RECEIPT_FILE: &str = "work-run.json";

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageStatus {
    Complete,
    Unknown,
    Incomplete,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UsageRecord {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    pub tool_calls: Option<u64>,
    pub turns: Option<u64>,
}

impl UsageRecord {
    fn status(&self) -> UsageStatus {
        let required = [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cache_write_tokens,
            self.total_tokens,
            self.tool_calls,
        ];
        let complete = required.iter().all(Option::is_some) && self.cost_usd.is_some();
        let any = required.iter().any(Option::is_some) || self.cost_usd.is_some();
        if complete {
            UsageStatus::Complete
        } else if any {
            UsageStatus::Incomplete
        } else {
            UsageStatus::Unknown
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Totals {
    pub usage_status: UsageStatus,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    pub tool_calls: Option<u64>,
    pub turns: Option<u64>,
}

impl Totals {
    fn empty(status: UsageStatus) -> Self {
        Self {
            usage_status: status,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            total_tokens: None,
            cost_usd: None,
            tool_calls: None,
            turns: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeliveryRecord {
    pub deliverable: String,
    pub out_of_scope: Vec<String>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TicketChange {
    pub at_ms: u64,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TicketRecord {
    pub id: String,
    pub objective: String,
    pub acceptance_criteria: Vec<String>,
    pub after: Vec<String>,
    pub delivery: Option<DeliveryRecord>,
    pub changes: Vec<TicketChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AttemptRecord {
    pub ticket_id: String,
    pub attempt: u32,
    pub work_id: Option<i64>,
    pub run_id: Option<String>,
    pub executor: String,
    pub model: String,
    pub strength: Option<String>,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
    pub terminal: String,
    pub stop_reason: Option<String>,
    pub usage: UsageRecord,
    pub usage_status: UsageStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SelectionRecord {
    pub ticket_id: String,
    pub candidates: Vec<String>,
    pub chosen: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EvidenceRef {
    pub seq: Option<u64>,
    pub sha256: Option<String>,
    pub artifact: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AcceptanceRecord {
    pub ticket_id: String,
    pub attempt: u32,
    pub criterion: String,
    pub family: String,
    pub checked: bool,
    pub holds: bool,
    pub detail: String,
    pub evidence: Vec<EvidenceRef>,
    pub judged_by: String,
    pub verdict: String,
    pub returned: bool,
    pub return_reason: Option<String>,
}

impl AcceptanceRecord {
    pub fn from_leaf(ticket_id: &str, attempt: u32, leaf: &AcceptanceLeaf) -> Self {
        Self {
            ticket_id: ticket_id.to_owned(),
            attempt,
            criterion: leaf.criterion.clone(),
            family: leaf.family.as_str().to_owned(),
            checked: leaf.checked,
            holds: leaf.holds,
            detail: leaf.detail.clone(),
            evidence: Vec::new(),
            judged_by: "unknown".to_owned(),
            verdict: leaf.status().as_str().to_owned(),
            returned: false,
            return_reason: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EventRecord {
    pub at_ms: u64,
    pub kind: String,
    pub affected_tickets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InterruptionRecord {
    pub at_ms: u64,
    pub question: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Conclusion {
    pub sentence: String,
    pub evidence_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinalReport {
    pub text: String,
    pub conclusions: Vec<Conclusion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunReceipt {
    pub run_id: String,
    pub goal: String,
    pub tickets: Vec<TicketRecord>,
    pub attempts: Vec<AttemptRecord>,
    pub totals: Totals,
    pub selection: Vec<SelectionRecord>,
    pub acceptance: Vec<AcceptanceRecord>,
    pub events: Vec<EventRecord>,
    pub user_interruptions: Vec<InterruptionRecord>,
    pub final_report: Option<FinalReport>,
}

impl RunReceipt {
    fn normalize(&mut self) {
        for attempt in &mut self.attempts {
            attempt.usage_status = attempt.usage.status();
        }
        self.totals = compute_totals(&self.attempts);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunReceiptRecorder {
    receipt: RunReceipt,
}

impl RunReceiptRecorder {
    pub fn new(run_id: impl Into<String>, goal: impl Into<String>) -> Result<Self> {
        let run_id = run_id.into();
        validate_run_id(&run_id)?;
        let goal = goal.into();
        if goal.trim().is_empty() {
            return Err("回执的 goal 不能为空。".into());
        }
        Ok(Self {
            receipt: RunReceipt {
                run_id,
                goal,
                tickets: Vec::new(),
                attempts: Vec::new(),
                totals: Totals::empty(UsageStatus::Unknown),
                selection: Vec::new(),
                acceptance: Vec::new(),
                events: Vec::new(),
                user_interruptions: Vec::new(),
                final_report: None,
            },
        })
    }

    pub fn add_ticket(&mut self, ticket: TicketRecord) {
        self.receipt.tickets.push(ticket);
    }

    pub fn change(&mut self, ticket_id: &str, change: TicketChange) -> Result<()> {
        let ticket = self
            .receipt
            .tickets
            .iter_mut()
            .find(|ticket| ticket.id == ticket_id)
            .ok_or_else(|| format!("回执里没有工单 {ticket_id}。"))?;
        ticket.changes.push(change);
        Ok(())
    }

    pub fn attempt(&mut self, mut attempt: AttemptRecord) {
        attempt.usage_status = attempt.usage.status();
        self.receipt.attempts.push(attempt);
    }

    pub fn selection(&mut self, selection: SelectionRecord) {
        self.receipt.selection.push(selection);
    }

    pub fn acceptance(&mut self, record: AcceptanceRecord) {
        self.receipt.acceptance.push(record);
    }

    pub fn event(&mut self, event: EventRecord) {
        self.receipt.events.push(event);
    }

    pub fn question(&mut self, interruption: InterruptionRecord) {
        self.receipt.user_interruptions.push(interruption);
    }

    pub fn final_report(&mut self, report: FinalReport) {
        self.receipt.final_report = Some(report);
    }

    pub fn write(&self, root: &Path) -> Result<PathBuf> {
        let mut receipt = self.receipt.clone();
        receipt.normalize();
        validate_receipt(&receipt)?;
        let mut payload =
            serde_json::to_value(&receipt).map_err(|error| format!("无法序列化回执：{error}"))?;
        sanitize_run_receipt(&mut payload);
        let sanitized = validate_payload(&payload)?;
        if sanitized.run_id != receipt.run_id {
            return Err("runId 含需要脱敏的内容，无法写入回执。".into());
        }
        let bundle = bundle_from_payload(&payload);
        let base = directory(root);
        private_directory(&base).map_err(|error| format!("无法创建 Personal PM 目录：{error}"))?;
        let runs = base.join(RECEIPTS_DIR);
        private_directory(&runs).map_err(|error| format!("无法创建回执目录：{error}"))?;
        let dir = runs.join(&receipt.run_id);
        private_directory(&dir).map_err(|error| format!("无法创建回执目录：{error}"))?;
        let path = dir.join(RECEIPT_FILE);
        write_atomic(&path, bundle.as_bytes(), AtomicWriteMode::Private)
            .map_err(|error| format!("无法写入回执：{error}"))?;
        Ok(path)
    }

    pub fn read(root: &Path, run_id: &str) -> Result<RunReceipt> {
        let path = receipt_path(root, run_id)?;
        let bundle = read_bundle(&path)?;
        let (_, receipt) = parse_bundle(&bundle)?;
        if receipt.run_id != run_id {
            return Err("回执的 runId 与目录不一致。".into());
        }
        Ok(receipt)
    }

    pub fn export(root: &Path, run_id: &str) -> Result<String> {
        let path = receipt_path(root, run_id)?;
        let bundle = read_bundle(&path)?;
        let (_, receipt) = parse_bundle(&bundle)?;
        if receipt.run_id != run_id {
            return Err("回执的 runId 与目录不一致。".into());
        }
        let mut payload =
            serde_json::to_value(&receipt).map_err(|error| format!("无法序列化回执：{error}"))?;
        sanitize_run_receipt(&mut payload);
        let sanitized = validate_payload(&payload)?;
        if sanitized.run_id != run_id {
            return Err("回执的 runId 含需要脱敏的内容，无法导出。".into());
        }
        Ok(bundle_from_payload(&payload))
    }

    pub fn verify(bundle: &str) -> Result<()> {
        parse_bundle(bundle)?;
        Ok(())
    }
}

fn receipt_path(root: &Path, run_id: &str) -> Result<PathBuf> {
    validate_run_id(run_id)?;
    Ok(directory(root)
        .join(RECEIPTS_DIR)
        .join(run_id)
        .join(RECEIPT_FILE))
}

fn read_bundle(path: &Path) -> Result<String> {
    let bytes =
        private_bytes(path, MAX_RECEIPT_BYTES).map_err(|error| format!("无法读取回执：{error}"))?;
    String::from_utf8(bytes).map_err(|_| "回执不是 UTF-8。".to_owned())
}
