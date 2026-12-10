//! 持久化 Work 证据的独立复核（ADR-009 / 红队 R-10）。
//!
//! [`verify_work`] 只对**从 durable 账本读回**的 [`WorkResult`] 有意义：evidence 里
//! 的原始参数/输出是运行时打戳时写入的有界副本（
//! [`crate::subagent::result::EVIDENCE_RAW_CAP_BYTES`]）。逐条重算 sha256：
//!
//! - 签名有效、上下文匹配，且原始值可用、哈希一致 → [`EvidenceVerdict::Verified`]；
//! - 签名或哈希不一致、或凭证字段本身畸形 → [`EvidenceVerdict::Mismatch`]；
//! - 签名、验证密钥、上下文或原始值缺失（例如超过上限或来自旧账本）→
//!   [`EvidenceVerdict::Unverifiable`]。
//!
//! 只有 hash 的条目**不会**被当作“已复核”；[`WorkVerification::verified`] 要求至少
//! 一条证据且全部 `Verified`。这与验收报告（`tests_passed:` 等）是两套独立检查：
//! 前者核对“工具确实执行过且输出未被改写”，后者核对“执行结果满足宿主的 criteria”。

use std::path::Path;

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

use crate::acceptance::ExecutionRecord;
use crate::receipt::ReceiptContext;

use super::result::{ReceiptStatus, ToolReceipt, matches_json_digest};
use super::work::{WorkEvidence, WorkId, WorkResult};

/// 单条证据的复核结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceVerdict {
    /// 签名和上下文匹配，原始参数和输出的哈希均可复核。
    Verified,
    /// 凭证畸形，或重算哈希与记录不一致。
    Mismatch,
    /// 缺少验证所需的签名、密钥、上下文、来源或原始值。
    Unverifiable,
}

impl EvidenceVerdict {
    /// 稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Mismatch => "mismatch",
            Self::Unverifiable => "unverifiable",
        }
    }
}

/// 单条证据的复核结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceVerification {
    /// 证据序号。
    pub seq: u64,
    /// 工具名。
    pub tool: String,
    /// 结论。
    pub verdict: EvidenceVerdict,
    /// 稳定、可展示的说明。
    pub detail: String,
}

/// 一次 Work 的证据复核汇总。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkVerification {
    /// Work 身份。
    pub work_id: WorkId,
    /// 本次执行身份。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// 账本里的终态状态字符串（证据复核不改变终态）。
    pub terminal: String,
    /// 逐条结果，顺序与证据一致。
    pub evidence: Vec<EvidenceVerification>,
    /// 至少一条证据且全部 `Verified`。
    pub verified: bool,
    /// 哈希不一致的条数。
    pub mismatches: usize,
    /// 无法复核的条数。
    pub unverifiable: usize,
}

impl WorkVerification {
    /// 是否所有证据都通过复核。
    pub fn all_verified(&self) -> bool {
        self.verified
    }
}

/// 统一 Verification Gate 的三态结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkVerdict {
    /// 证据、冻结规则与 workspace revision 全部通过。
    Accepted,
    /// 确定性失败（失败 Run、证据被篡改、criterion 不成立）。
    Rejected,
    /// 证据不足或无法判定；不得写 Accepted。
    Unverified,
}

impl WorkVerdict {
    /// 稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Unverified => "unverified",
        }
    }
}

/// 一次独立验证的完整结论（用于 CLI/RPC/SDK 与审计条目）。
#[derive(Debug, Clone, PartialEq)]
pub struct WorkAcceptanceDecision {
    /// Work 身份。
    pub work_id: WorkId,
    /// 被验证的 Run（最新终态 Run）。
    pub run_id: Option<String>,
    /// 三态结论。
    pub verdict: WorkVerdict,
    /// 创建/提交时冻结的 criteria。
    pub criteria: Vec<String>,
    /// criteria 的规范化 sha256。
    pub criteria_hash: String,
    /// 实际工作区的 revision（`git:<sha>`，dirty 时带 `+dirty`）；无法确定时 `None`。
    pub workspace_revision: Option<String>,
    /// 证据复核统计。
    pub evidence_verified: usize,
    /// 哈希不一致的条数。
    pub evidence_mismatches: usize,
    /// 无法复核的条数。
    pub evidence_unverifiable: usize,
    /// 人类可读的判定理由（稳定、有界）。
    pub reasons: Vec<String>,
}

/// 复核一条持久化 WorkResult 的全部证据。
///
/// 调用方应传入从 [`super::WorkStore::load`] 读回的 `WorkResult`；把运行中仍在
/// 构造的结果传进来不会额外获得可信度——可信度来自运行时打戳 + 落盘后回读。
pub fn verify_work(result: &WorkResult) -> WorkVerification {
    verify_work_at_agent_dir(result, &kiana_core::config::get_agent_dir())
}

/// Verify persisted receipts using the host key from the configured agent directory.
pub fn verify_work_at_agent_dir(result: &WorkResult, agent_dir: &Path) -> WorkVerification {
    verify_persisted_work(result, agent_dir, None).0
}

/// Expected identity from the Work header and its selected workspace.
pub(crate) struct WorkReceiptExpectation<'a> {
    pub(crate) work_uid: &'a str,
    pub(crate) work_id: WorkId,
    pub(crate) run_id: &'a str,
    pub(crate) parent_session_id: &'a str,
    pub(crate) worker_session_ids: &'a [String],
    pub(crate) workdir: Option<String>,
    pub(crate) workspace_revision: Option<String>,
}

pub(crate) fn verify_persisted_work(
    result: &WorkResult,
    agent_dir: &Path,
    expected: Option<&WorkReceiptExpectation<'_>>,
) -> (WorkVerification, Vec<Option<ExecutionRecord>>) {
    let key = result
        .evidence
        .iter()
        .any(|evidence| evidence.signed_receipt.is_some())
        .then(|| crate::receipt::load_receipt_verifying_key(agent_dir).ok())
        .flatten();
    let mut evidence = Vec::new();
    let mut executions = Vec::new();
    for item in &result.evidence {
        let (proof, execution) = match authenticate_evidence(item, result, key.as_ref(), expected) {
            Ok((context, key)) => {
                let proof = verify_complete_evidence(item);
                let execution = expected.and_then(|_| {
                    if proof.verdict == EvidenceVerdict::Verified {
                        evidence_as_execution(item, context, key)
                    } else if item.output.is_none() {
                        // The authenticated command and status still supersede a previous match.
                        // This execution carries no output and cannot prove that tests passed.
                        signed_shell_execution(item, context, key)
                    } else {
                        None
                    }
                });
                (proof, execution)
            }
            Err(proof) => (proof, None),
        };
        evidence.push(proof);
        if expected.is_some() {
            executions.push(execution);
        }
    }
    let mismatches = evidence
        .iter()
        .filter(|item| item.verdict == EvidenceVerdict::Mismatch)
        .count();
    let unverifiable = evidence
        .iter()
        .filter(|item| item.verdict == EvidenceVerdict::Unverifiable)
        .count();
    let verified = !evidence.is_empty() && mismatches == 0 && unverifiable == 0;
    let verification = WorkVerification {
        work_id: result.work_id,
        run_id: result.run_id.as_ref().map(|run| run.0.clone()),
        terminal: result.terminal.status().to_string(),
        evidence,
        verified,
        mismatches,
        unverifiable,
    };
    (verification, executions)
}

fn authenticate_evidence<'a>(
    evidence: &WorkEvidence,
    result: &'a WorkResult,
    key: Option<&'a VerifyingKey>,
    expected: Option<&WorkReceiptExpectation<'_>>,
) -> Result<(&'a ReceiptContext, &'a VerifyingKey), EvidenceVerification> {
    let Some(receipt) = &evidence.signed_receipt else {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Unverifiable,
            "receipt lacks cryptographic signature",
        ));
    };
    let Some(key) = key else {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Unverifiable,
            "Work receipt verifying key is unavailable",
        ));
    };
    if evidence.seq == 0 || evidence.tool.is_empty() {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Mismatch,
            "receipt is missing its seq or tool name",
        ));
    }
    if !is_sha256(&evidence.args_sha256) || !is_sha256(&evidence.output_sha256) {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Mismatch,
            "receipt contains a malformed digest",
        ));
    }
    for (raw, digest, label) in [
        (&evidence.arguments, &evidence.args_sha256, "argument"),
        (&evidence.output, &evidence.output_sha256, "output"),
    ] {
        if raw
            .as_ref()
            .is_some_and(|value| !matches_json_digest(value, digest))
        {
            return Err(verdict(
                evidence,
                EvidenceVerdict::Mismatch,
                format!("{label} digest does not match the recorded {label}"),
            ));
        }
    }
    let mut scopes = result
        .receipt_scopes
        .iter()
        .filter(|scope| (scope.first_seq..=scope.last_seq).contains(&evidence.seq));
    let Some(scope) = scopes.next() else {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Unverifiable,
            "receipt lacks its recorded Work execution context",
        ));
    };
    if expected.is_some_and(|expected| expected.workdir.is_none()) {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Unverifiable,
            "Work receipt workspace is unavailable",
        ));
    }
    let context = &scope.context;
    if scopes.next().is_some()
        || context.work_id != Some(result.work_id.0)
        || context.run_id.as_deref() != result.run_id.as_ref().map(|run| run.0.as_str())
        || expected.is_some_and(|expected| !expected.matches(context))
    {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Mismatch,
            "receipt context does not match this Work, Run, session or workspace",
        ));
    }
    if !evidence.binding(context).verify(receipt, key) {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Mismatch,
            "receipt signature does not match the evidence and trusted Work receipt key",
        ));
    }
    Ok((context, key))
}

impl WorkReceiptExpectation<'_> {
    fn matches(&self, context: &ReceiptContext) -> bool {
        context.work_uid.as_deref() == Some(self.work_uid)
            && context.work_id == Some(self.work_id.0)
            && context.run_id.as_deref() == Some(self.run_id)
            && context.parent_session_id == self.parent_session_id
            && (self.worker_session_ids.is_empty()
                || self.worker_session_ids.contains(&context.child_session_id))
            && self.workdir.as_ref().is_some_and(|workdir| {
                context.workdir == *workdir && context.workspace_revision == self.workspace_revision
            })
    }
}

fn verify_complete_evidence(evidence: &WorkEvidence) -> EvidenceVerification {
    if evidence.host_builtin != Some(true) {
        return verdict(
            evidence,
            EvidenceVerdict::Unverifiable,
            "receipt lacks host built-in execution provenance",
        );
    }
    for (raw, label) in [
        (&evidence.arguments, "arguments"),
        (&evidence.output, "output"),
    ] {
        if raw.is_none() {
            return verdict(
                evidence,
                EvidenceVerdict::Unverifiable,
                format!("raw {label} were not persisted; a digest alone cannot be re-checked"),
            );
        }
    }
    verdict(
        evidence,
        EvidenceVerdict::Verified,
        "signature, arguments and output match the recorded Work execution",
    )
}

fn verdict(
    evidence: &WorkEvidence,
    verdict: EvidenceVerdict,
    detail: impl Into<String>,
) -> EvidenceVerification {
    EvidenceVerification {
        seq: evidence.seq,
        tool: evidence.tool.clone(),
        verdict,
        detail: detail.into(),
    }
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Reconstruct fully verified shell evidence as an execution without replacing the signature.
pub(crate) fn evidence_as_execution(
    evidence: &WorkEvidence,
    context: &ReceiptContext,
    key: &VerifyingKey,
) -> Option<ExecutionRecord> {
    evidence.output.as_ref()?;
    signed_shell_execution(evidence, context, key)
}

fn signed_shell_execution(
    evidence: &WorkEvidence,
    context: &ReceiptContext,
    key: &VerifyingKey,
) -> Option<ExecutionRecord> {
    if evidence.host_builtin != Some(true) || !crate::acceptance::is_shell_tool(&evidence.tool) {
        return None;
    }
    let status = match evidence.status.as_str() {
        "succeeded" => ReceiptStatus::Succeeded,
        "failed" => ReceiptStatus::Failed,
        "cancelled" => ReceiptStatus::Cancelled,
        "timed_out" => ReceiptStatus::TimedOut,
        "unknown" => ReceiptStatus::Unknown,
        _ => return None,
    };
    let receipt = ToolReceipt {
        tool: evidence.tool.clone(),
        tool_call_id: evidence.tool_call_id.clone()?,
        args_sha256: evidence.args_sha256.clone(),
        output_sha256: evidence.output_sha256.clone(),
        arguments: evidence.arguments.clone(),
        output: evidence.output.clone(),
        status,
        host_builtin: evidence.host_builtin,
        signed_receipt: Some(evidence.signed_receipt.clone()?),
        seq: evidence.seq,
    };
    ExecutionRecord::from_persisted_receipt(receipt, context, key)
}
