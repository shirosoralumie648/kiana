//! Work 的离线投影、验收和审计导出。

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use kiana_json::js_object::stringify;
use kiana_session_core::work_protocol::sanitize::sanitize_display;
use serde::Serialize;
use serde_json::{Value, json};

use crate::subagent::result::sha256_hex;
use crate::subagent::work_store::{DurableWorkStore, WorkHeader, WorkLifecycle, WorkRecord};

mod verification;

pub(crate) use verification::verify_record_with_artifacts;

pub use verification::{
    CheckCriterion, CheckExitCode, CheckWorkOutcome, CheckWorkReport, check_work,
    verify_work_header, verify_work_record, work_evidence_id,
};

pub const AUDIT_SCAN_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum WorkOpsError {
    #[error("Work or session not found: {0}")]
    NotFound(String),
    #[error("Session is owned by a live process")]
    Live,
    #[error("Work ledger or environment unavailable: {0}")]
    Unavailable(String),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkListProjectionV1 {
    pub schema_version: u32,
    pub session_id: String,
    pub works: Vec<WorkSummaryV1>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkSummaryV1 {
    pub work_id: i64,
    pub work_uid: String,
    pub objective: String,
    pub state: WorkLifecycle,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub revision: u64,
    pub run_count: usize,
    pub active_run_id: Option<String>,
    pub detached: bool,
    pub reference_only: bool,
    pub forked_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legacy_resumed_from: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkRunSummaryV1 {
    pub run_id: String,
    pub terminal: bool,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub evidence_count: usize,
    pub acceptance_status: Option<String>,
    pub evidence: Vec<Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkDetailV1 {
    pub schema_version: u32,
    #[serde(flatten)]
    pub summary: WorkSummaryV1,
    pub acceptance: Vec<String>,
    pub runs: Vec<WorkRunSummaryV1>,
    pub result: Option<Value>,
}

fn unavailable(error: impl std::fmt::Display) -> WorkOpsError {
    WorkOpsError::Unavailable(error.to_string())
}

fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a regular file",
        ));
    }
    Ok(file)
}

async fn headers(
    store: &DurableWorkStore,
    session_id: &str,
) -> Result<Vec<WorkHeader>, WorkOpsError> {
    let source = store.offline_session_path(session_id);
    match fs::symlink_metadata(&source) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(unavailable("Invalid session directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(WorkOpsError::NotFound(session_id.to_owned()));
        }
        Err(error) => return Err(unavailable(error)),
    }
    // 恢复可能截断尾部，只允许它修改临时副本。
    let lock = match open_regular(&source.join(crate::durable_store::OWNER_LOCK_FILE)) {
        Ok(file) => {
            match file.try_lock_shared() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => return Err(WorkOpsError::Live),
                Err(error) => return Err(unavailable(error)),
            }
            Some(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(unavailable(error)),
    };
    #[cfg(not(unix))]
    match source
        .join(crate::durable_store::OWNER_FILE)
        .symlink_metadata()
    {
        Ok(_) => return Err(WorkOpsError::Live),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(unavailable(error)),
    }
    let copy = tempfile::tempdir().map_err(unavailable)?;
    for entry in fs::read_dir(&source).map_err(unavailable)? {
        let entry = entry.map_err(unavailable)?;
        let name = entry.file_name();
        let Some(filename) = name.to_str() else {
            continue;
        };
        let sidecar = filename
            .strip_prefix("doc-")
            .or_else(|| filename.strip_prefix("task-"));
        if filename != "main.jsonl"
            && !sidecar
                .and_then(|name| name.strip_suffix(".jsonl"))
                .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        {
            continue;
        }
        let mut input = open_regular(&entry.path()).map_err(unavailable)?;
        let mut output = File::create(copy.path().join(name)).map_err(unavailable)?;
        io::copy(&mut input, &mut output).map_err(unavailable)?;
    }
    if lock.is_none() {
        match source
            .join(crate::durable_store::OWNER_LOCK_FILE)
            .symlink_metadata()
        {
            Ok(_) => return Err(WorkOpsError::Live),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(unavailable(error)),
        }
    }
    store
        .offline_headers(session_id, copy.path())
        .await
        .map_err(unavailable)
}

async fn find(
    store: &DurableWorkStore,
    session_id: &str,
    id_or_uid: &str,
) -> Result<WorkHeader, WorkOpsError> {
    let id = id_or_uid.parse::<i64>().ok();
    headers(store, session_id)
        .await?
        .into_iter()
        .find(|work| Some(work.work_id.0) == id || work.work_uid == id_or_uid)
        .ok_or_else(|| WorkOpsError::NotFound(id_or_uid.to_owned()))
}

fn summary(work: &WorkHeader) -> WorkSummaryV1 {
    WorkSummaryV1 {
        work_id: work.work_id.0,
        work_uid: work.work_uid.clone(),
        objective: work.objective.clone(),
        state: work.state,
        created_at_ms: work.created_at_ms,
        updated_at_ms: work.updated_at_ms,
        revision: work.revision,
        run_count: work.runs.len(),
        active_run_id: work.active_run_id.as_ref().map(|id| id.0.clone()),
        detached: work.detached,
        reference_only: work.reference_only,
        forked_from: work.forked_from.clone(),
        legacy_resumed_from: work.legacy_resumed_from.map(|id| id.0),
    }
}

fn ordered_runs(work: &WorkHeader) -> Vec<&WorkRecord> {
    let mut runs: Vec<_> = work.runs.values().collect();
    runs.sort_by_key(|run| (run.run_seq, &run.run_id.0));
    runs
}

fn run_summaries(work: &WorkHeader, include_evidence: bool) -> Vec<WorkRunSummaryV1> {
    let mut summaries = Vec::new();
    for run in ordered_runs(work) {
        let result = run.terminal_result();
        let mut evidence = Vec::new();
        if include_evidence && let Some(result) = result {
            for item in &result.evidence {
                evidence.push(json!({
                    "seq": item.seq, "tool": item.tool, "status": item.status,
                    "sha256": item.output_sha256,
                }));
            }
        }
        summaries.push(WorkRunSummaryV1 {
            run_id: run.run_id.0.clone(),
            terminal: run.is_terminal(),
            started_at_ms: result.map_or(run.created_at_ms, |result| result.started_at_ms),
            finished_at_ms: result.map(|result| result.finished_at_ms),
            evidence_count: result.map_or(0, |result| result.evidence.len()),
            acceptance_status: result
                .and_then(|result| result.acceptance.as_ref())
                .map(|record| record.report.status.as_str().to_owned()),
            evidence,
        });
    }
    summaries
}

fn detail(work: &WorkHeader) -> WorkDetailV1 {
    WorkDetailV1 {
        schema_version: 1,
        summary: summary(work),
        acceptance: work.acceptance_criteria.clone(),
        runs: run_summaries(work, true),
        result: work
            .tip_run()
            .and_then(WorkRecord::terminal_result)
            .map(|result| json!({"terminal": result.terminal.status()})),
    }
}

pub async fn list_work_projections(
    store: &DurableWorkStore,
    session_id: &str,
) -> Result<WorkListProjectionV1, WorkOpsError> {
    Ok(WorkListProjectionV1 {
        schema_version: 1,
        session_id: session_id.to_owned(),
        works: headers(store, session_id)
            .await?
            .iter()
            .map(summary)
            .collect(),
    })
}

pub async fn show_work_projection(
    store: &DurableWorkStore,
    session_id: &str,
    id_or_uid: &str,
) -> Result<WorkDetailV1, WorkOpsError> {
    Ok(detail(&find(store, session_id, id_or_uid).await?))
}

struct AuditScan {
    scanned: usize,
    truncated: bool,
}

impl AuditScan {
    fn charge(&mut self, bytes: usize) -> bool {
        let remaining = AUDIT_SCAN_LIMIT - self.scanned;
        self.scanned += bytes.min(remaining);
        self.truncated |= bytes > remaining;
        bytes <= remaining
    }

    fn excerpt(&mut self, value: &Value) -> Option<Value> {
        // 先限定遍历范围，避免为超限证据生成完整 JSON 副本。
        let mut stack = vec![value];
        while let Some(value) = stack.pop() {
            if !self.charge(value.as_str().map_or(1, str::len)) {
                return None;
            }
            match value {
                Value::Array(values) => {
                    if values.len() > AUDIT_SCAN_LIMIT - self.scanned {
                        self.charge(values.len());
                        return None;
                    }
                    stack.extend(values);
                }
                Value::Object(values) => {
                    for (key, value) in values {
                        if !self.charge(key.len()) {
                            return None;
                        }
                        stack.push(value);
                    }
                }
                _ => {}
            }
        }
        let mut excerpt = value.clone();
        sanitize_audit(&mut excerpt);
        if stringify(&excerpt).len() <= 4096 {
            Some(excerpt)
        } else {
            Some(json!({"omitted": "excerpt_too_large"}))
        }
    }
}

static SENSITIVE_KEY: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)authorization|cookie|passw(?:or)?d|secret|api[-_]?key|access[-_]?token|client[-_]?secret|token|credential",
    )
    .expect("valid redaction pattern")
});
static CREDENTIAL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(
        r"(?i)\b(?:sk-[a-z0-9_-]{4,}|gh[pousr]_[a-z0-9_-]+|github_pat_[a-z0-9_-]+|AKIA[A-Z0-9]{16})\b|\bbearer\s+[\w.+/=-]+|-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)|\b(?:authorization|cookie|passw(?:or)?d|secret|api[-_]?key|access[-_]?token|client[-_]?secret|token|credential)\s*[=:]\s*\S+",
    )
    .expect("valid credential pattern")
});

fn env_secrets() -> Vec<String> {
    std::env::vars_os()
        .filter_map(|(key, val)| {
            let key = key.to_string_lossy().to_ascii_uppercase();
            (key.ends_with("_KEY")
                || key.ends_with("_TOKEN")
                || key.ends_with("_PASSWORD")
                || key.ends_with("_SECRET"))
            .then(|| val.into_string().ok())
            .flatten()
        })
        .collect()
}

fn secret_refs(secrets: &[String]) -> Vec<&str> {
    secrets
        .iter()
        .map(String::as_str)
        .filter(|val| val.len() >= 8)
        .collect()
}

fn sanitize_audit(value: &mut Value) {
    let secrets = env_secrets();
    let secret_refs = secret_refs(&secrets);
    sanitize_display(value, &secret_refs);
    scrub_audit(value);
}

/// 脱敏一次运行回执：保留 schema 键（例如 `totalTokens`），只替换值里的密钥、
/// 凭据样式文本、绝对路径和本机用户名。
pub(crate) fn sanitize_run_receipt(value: &mut Value) {
    let secrets = env_secrets();
    let secret_refs = secret_refs(&secrets);
    sanitize_display(value, &secret_refs);
    scrub_receipt_values(value);
    let terms = identity_terms();
    if !terms.is_empty() {
        scrub_identity(value, &terms);
    }
}

fn is_windows_drive_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1) == Some(&b':')
        && matches!(bytes.get(2), Some(b'\\' | b'/'))
}

fn scrub_audit(value: &mut Value) {
    match value {
        Value::String(text) => *text = scrub_audit_text(text),
        Value::Array(values) => values.iter_mut().for_each(scrub_audit),
        Value::Object(values) => {
            values.retain(|key, _| !SENSITIVE_KEY.is_match(key) && !CREDENTIAL.is_match(key));
            values.values_mut().for_each(scrub_audit);
        }
        _ => {}
    }
}

fn scrub_audit_text(text: &str) -> String {
    if Path::new(text).is_absolute() || is_windows_drive_path(text) {
        "[path]".to_owned()
    } else {
        CREDENTIAL.replace_all(text, "[redacted]").into_owned()
    }
}

fn scrub_receipt_values(value: &mut Value) {
    match value {
        Value::String(text) => *text = scrub_receipt_text(text),
        Value::Array(items) => items.iter_mut().for_each(scrub_receipt_values),
        Value::Object(values) => values.values_mut().for_each(scrub_receipt_values),
        _ => {}
    }
}

fn scrub_receipt_text(text: &str) -> String {
    if let Some(rest) = text.strip_prefix("artifact:") {
        let scrubbed = scrub_audit_text(rest);
        return format!("artifact:{scrubbed}");
    }
    scrub_audit_text(text)
}

fn identity_terms() -> Vec<String> {
    let mut terms = Vec::new();
    for key in ["USER", "USERNAME"] {
        if let Ok(value) = std::env::var(key) {
            push_identity_term(&mut terms, &value);
        }
    }
    for key in ["HOME", "USERPROFILE"] {
        let Ok(value) = std::env::var(key) else {
            continue;
        };
        let Some(name) = Path::new(&value).file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        push_identity_term(&mut terms, name);
    }
    terms.sort();
    terms.dedup();
    terms.sort_by_key(|term| std::cmp::Reverse(term.chars().count()));
    terms
}

fn push_identity_term(terms: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if value.chars().count() >= 2 {
        terms.push(value.to_owned());
    }
}

fn scrub_identity(value: &mut Value, terms: &[String]) {
    match value {
        Value::String(text) => *text = replace_identity_terms(text, terms),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| scrub_identity(item, terms)),
        Value::Object(values) => values
            .values_mut()
            .for_each(|item| scrub_identity(item, terms)),
        _ => {}
    }
}

fn replace_identity_terms(text: &str, terms: &[String]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    'outer: while !rest.is_empty() {
        for term in terms {
            if rest.starts_with(term.as_str()) {
                out.push_str("[user]");
                rest = &rest[term.len()..];
                continue 'outer;
            }
        }
        let ch = rest.chars().next().expect("nonempty text");
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

/// 按 WP24 纯字典序（UTF-8 / Unicode 码位序，不做 JS 数组索引重排）序列化 JSON，
/// 与 `scripts/check_work_audit.py` 的 `json.dumps(..., sort_keys=True, separators=(",", ":"), ensure_ascii=False)` 逐字节对齐。
pub fn canonical_lexical_json(value: &Value) -> String {
    enum Task<'a> {
        Val(&'a Value),
        Key(&'a str),
        Raw(&'static str),
    }

    let mut out = String::new();
    let mut stack = vec![Task::Val(value)];
    while let Some(task) = stack.pop() {
        match task {
            Task::Raw(text) => out.push_str(text),
            Task::Key(key) => {
                out.push_str(&kiana_json::js_string::js_quote(key));
                out.push(':');
            }
            Task::Val(Value::Null) => out.push_str("null"),
            Task::Val(Value::Bool(true)) => out.push_str("true"),
            Task::Val(Value::Bool(false)) => out.push_str("false"),
            Task::Val(Value::Number(num)) => {
                if let Some(i) = num.as_i64() {
                    out.push_str(&i.to_string());
                } else if let Some(u) = num.as_u64() {
                    out.push_str(&u.to_string());
                } else if let Some(f) = num.as_f64().filter(|f| f.is_finite()) {
                    out.push_str(&kiana_json::js_num::format_js_number(f));
                } else {
                    out.push_str("null");
                }
            }
            Task::Val(Value::String(text)) => {
                out.push_str(&kiana_json::js_string::js_quote(text));
            }
            Task::Val(Value::Array(items)) => {
                out.push('[');
                stack.push(Task::Raw("]"));
                for (index, item) in items.iter().enumerate().rev() {
                    stack.push(Task::Val(item));
                    if index > 0 {
                        stack.push(Task::Raw(","));
                    }
                }
            }
            Task::Val(Value::Object(map)) => {
                out.push('{');
                stack.push(Task::Raw("}"));
                let mut pairs: Vec<(&String, &Value)> = map.iter().collect();
                pairs.sort_by_key(|(key, _)| *key);
                for (index, (key, val)) in pairs.into_iter().enumerate().rev() {
                    stack.push(Task::Val(val));
                    stack.push(Task::Key(key.as_str()));
                    if index > 0 {
                        stack.push(Task::Raw(","));
                    }
                }
            }
        }
    }
    out
}

fn canonical_payload(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<_, _> = map.into_iter().collect();
            Value::Object(
                sorted
                    .into_iter()
                    .map(|(key, value)| (key, canonical_payload(value)))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(values.into_iter().map(canonical_payload).collect()),
        other => other,
    }
}

fn belongs_to_work(data: &Value, work: &WorkHeader) -> bool {
    if let Some(uid) = data["workUid"].as_str() {
        return uid == work.work_uid;
    }
    data["workId"]
        .as_i64()
        .or_else(|| data["workId"].as_str()?.parse().ok())
        == Some(work.work_id.0)
}

fn metadata(data: &Value, fields: &[&str]) -> Value {
    Value::Object(
        fields
            .iter()
            .filter_map(|field| {
                data.get(*field)
                    .filter(|value| !value.is_object() && !value.is_array())
                    .map(|value| ((*field).to_owned(), value.clone()))
            })
            .collect(),
    )
}

fn transcript_records(
    transcript: Option<&Path>,
    work: &WorkHeader,
    scan: &mut AuditScan,
) -> Result<Value, WorkOpsError> {
    let mut bytes = Vec::new();
    let mut approvals = BTreeMap::new();
    let mut decisions = Vec::new();
    let mut verification = Vec::new();
    if let Some(proof) = &work.control.acceptance.proof {
        verification.push(json!({
            "runId": proof.run_id,
            "verdict": proof.verdict,
            "criteriaHash": proof.criteria_hash,
            "workspaceRevision": proof.workspace_revision,
            "evidenceVerified": proof.evidence_refs.len(),
            "evidenceMismatches": proof.evidence_mismatches,
            "evidenceUnverifiable": proof.evidence_unverifiable,
            "decidedAtMs": proof.decided_at_ms,
        }));
    }
    let mut user_acceptance = Vec::new();
    let mut skipped = 0;
    let mut truncated = false;
    if let Some(path) = transcript {
        let file = open_regular(path).map_err(unavailable)?;
        let remaining = AUDIT_SCAN_LIMIT - scan.scanned;
        truncated = file.metadata().map_err(unavailable)?.len() > remaining as u64;
        file.take(remaining as u64)
            .read_to_end(&mut bytes)
            .map_err(unavailable)?;
        scan.charge(bytes.len());
        scan.truncated |= truncated;
    }
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        if truncated && !line.ends_with(b"\n") {
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(line) else {
            skipped += 1;
            continue;
        };
        let data = &entry["data"];
        let request_id = data["approvalId"]
            .as_str()
            .or_else(|| data["requestId"].as_str());
        match entry["customType"].as_str() {
            Some("kiana.approval.request") if belongs_to_work(data, work) => {
                if let Some(id) = request_id {
                    approvals.insert(
                        id.to_owned(),
                        json!({
                            "requestId": id, "kind": data.get("kind").unwrap_or(&data["tool"]),
                            "createdAtMs": data["createdAtMs"], "decision": null,
                            "decidedAtMs": null, "reason": data["reason"],
                        }),
                    );
                }
            }
            Some("kiana.approval.decision") => {
                if let Some(id) = request_id {
                    decisions.push((
                        id.to_owned(),
                        metadata(data, &["decision", "decidedAtMs", "reason"]),
                    ));
                }
            }
            Some("kiana.work.verification") if belongs_to_work(data, work) => {
                verification.push(metadata(
                    data,
                    &[
                        "runId",
                        "verdict",
                        "criteriaHash",
                        "workspaceRevision",
                        "evidenceVerified",
                        "evidenceMismatches",
                        "evidenceUnverifiable",
                        "decidedAtMs",
                    ],
                ))
            }
            Some("kiana.work.user_acceptance") if belongs_to_work(data, work) => user_acceptance
                .push(metadata(
                    data,
                    &[
                        "runId",
                        "decision",
                        "criteriaHash",
                        "workspaceRevision",
                        "reason",
                        "decidedAtMs",
                    ],
                )),
            _ => {}
        }
    }
    decisions.sort_by_key(|(_, decision)| decision["decidedAtMs"].as_u64());
    for (id, decision) in decisions {
        if let Some(request) = approvals.get_mut(&id)
            && request["decision"].is_null()
        {
            for field in ["decision", "decidedAtMs", "reason"] {
                if let Some(value) = decision.get(field) {
                    request[field] = value.clone();
                }
            }
        }
    }
    let mut approvals: Vec<_> = approvals.into_values().collect();
    approvals.sort_by(|left, right| {
        (left["createdAtMs"].as_u64(), left["requestId"].as_str())
            .cmp(&(right["createdAtMs"].as_u64(), right["requestId"].as_str()))
    });
    for records in [&mut verification, &mut user_acceptance] {
        records.sort_by(|left, right| {
            (left["decidedAtMs"].as_u64(), left["runId"].as_str())
                .cmp(&(right["decidedAtMs"].as_u64(), right["runId"].as_str()))
        });
    }
    Ok(json!({
        "approvals": approvals, "verification": verification, "userAcceptance": user_acceptance,
        "transcript": {"truncated": truncated, "scannedBytes": bytes.len(), "skippedLines": skipped},
    }))
}

pub async fn export_work_audit(
    store: &DurableWorkStore,
    session_id: &str,
    id_or_uid: &str,
    transcript: Option<&Path>,
) -> Result<String, WorkOpsError> {
    let work = find(store, session_id, id_or_uid).await?;
    let mut scan = AuditScan {
        scanned: 0,
        truncated: false,
    };
    let mut payload = transcript_records(transcript, &work, &mut scan)?;
    let mut evidence = Vec::new();
    let mut acceptance = Vec::new();
    let mut isolation = Vec::new();
    let mut reconciliation = work.reconciliation.clone();
    reconciliation.sort_by(|left, right| {
        (left.resolved_at_ms, &left.run_id.0).cmp(&(right.resolved_at_ms, &right.run_id.0))
    });
    for run in ordered_runs(&work) {
        if let Some(result) = run.terminal_result() {
            if let Some(record) = &result.acceptance {
                acceptance.push(json!({"runId": run.run_id.0, "policy": record.policy,
                    "status": record.report.status, "leaves": record.report.leaves}));
            }
            if let Some(record) = &result.isolation {
                isolation.push(json!({"runId": run.run_id.0, "backend": record.backend,
                    "retained": record.retained}));
            }
            for item in &result.evidence {
                let (arguments, output) = if scan.scanned >= AUDIT_SCAN_LIMIT {
                    scan.truncated = true;
                    (None, None)
                } else {
                    let arguments = item
                        .arguments
                        .as_ref()
                        .and_then(|value| scan.excerpt(value));
                    let output = item.output.as_ref().and_then(|value| scan.excerpt(value));
                    (arguments, output)
                };
                evidence.push(
                    json!({"runId": run.run_id.0, "seq": item.seq, "tool": item.tool,
                    "status": item.status, "argumentsSha256": item.args_sha256,
                    "outputSha256": item.output_sha256, "arguments": arguments, "output": output}),
                );
            }
        }
    }
    payload["work"] = json!(summary(&work));
    payload["criteria"] = json!(work.acceptance_criteria);
    payload["runs"] = json!(run_summaries(&work, false));
    payload["acceptance"] = json!(acceptance);
    payload["reconciliation"] = json!(reconciliation);
    payload["isolation"] = json!(isolation);
    payload["evidence"] =
        json!({"excerpts": evidence, "truncated": scan.truncated, "scannedBytes": scan.scanned});
    sanitize_audit(&mut payload);
    let payload = canonical_payload(payload);
    let digest = sha256_hex(canonical_lexical_json(&payload).as_bytes());
    Ok(canonical_lexical_json(
        &json!({"bundleVersion": 1, "digest": digest, "payload": payload}),
    ))
}

pub fn verify_work_audit_bundle(bundle: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(bundle) else {
        return false;
    };
    value.as_object().is_some_and(|object| object.len() == 3)
        && value["bundleVersion"].as_u64() == Some(1)
        && value["payload"].is_object()
        && value["digest"].as_str().is_some_and(|digest| {
            digest == sha256_hex(canonical_lexical_json(&value["payload"]).as_bytes())
        })
}

pub fn write_audit_bundle_atomic(path: &Path, bundle: &str, force: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if fs::symlink_metadata(parent)?.is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Refusing a symlink parent directory",
        ));
    }
    let inspect = || match path.symlink_metadata() {
        Ok(metadata) if metadata.is_file() && force => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Audit target exists or is not a regular file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
    inspect()?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    temporary.write_all(bundle.as_bytes())?;
    temporary.as_file().sync_all()?;
    inspect()?;
    if force {
        temporary.persist(path)?;
    } else {
        temporary.persist_noclobber(path)?;
    }
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod audit_private_key_tests {
    #[test]
    fn removes_multiline_pem_body_and_preserves_adjacent_text() {
        let mut value = serde_json::json!(
            "before -----BEGIN RSA PRIVATE KEY-----\nfirst\nsecond\n-----END RSA PRIVATE KEY----- after"
        );
        super::sanitize_audit(&mut value);
        assert_eq!(value, "before [redacted] after");
    }
}
