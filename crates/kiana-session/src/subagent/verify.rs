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
use kiana_ai::types::JsonValue;
use kiana_core::artifact_store::{ARTIFACT_SCHEME, ArtifactError, ArtifactStore};
use serde::{Deserialize, Serialize};

use crate::acceptance::ExecutionRecord;
use crate::receipt::ReceiptContext;

use super::result::{ArtifactRef, ReceiptStatus, ToolReceipt, matches_json_digest, sha256_hex};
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
    pub(crate) prohibitions: Vec<crate::work_d0::control::protection::Finding>,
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
    verify_work_at_agent_dir_with_artifacts(result, agent_dir, None)
}

/// Verify persisted receipts using the host key and an optional session [`ArtifactStore`].
pub fn verify_work_at_agent_dir_with_artifacts(
    result: &WorkResult,
    agent_dir: &Path,
    artifact_store: Option<&ArtifactStore>,
) -> WorkVerification {
    verify_persisted_work(result, agent_dir, None, artifact_store).0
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
    artifact_store: Option<&ArtifactStore>,
) -> (WorkVerification, Vec<ExecutionRecord>, bool) {
    let key = result
        .evidence
        .iter()
        .any(|evidence| evidence.signed_receipt.is_some())
        .then(|| crate::receipt::load_receipt_verifying_key(agent_dir).ok())
        .flatten();
    let mut evidence = Vec::new();
    let mut executions = Vec::new();
    let mut unattested_shell = false;
    let mut current_snapshot = true;
    let mut latest_authenticated = true;
    let mut next_seq = None;
    // Only the final contiguous run of the same authenticated snapshot can prove
    // current tests. An older write or a previous test remains independently
    // verifiable, but cannot supply a pass even if a later edit restores its bytes.
    for item in result.evidence.iter().rev() {
        let authenticated =
            authenticate_evidence(item, result, key.as_ref(), expected, artifact_store);
        if next_seq.is_some_and(|seq| item.seq >= seq) {
            evidence.push(verdict(
                item,
                EvidenceVerdict::Mismatch,
                "receipt sequence is not increasing",
            ));
            continue;
        }
        next_seq = Some(item.seq);
        let (context, key, args, output) = match authenticated {
            Ok(authenticated) => authenticated,
            Err(proof) => {
                unattested_shell |= crate::acceptance::is_shell_tool(&item.tool);
                evidence.push(proof);
                continue;
            }
        };
        let proof = verify_complete_evidence(item, args.as_ref(), output.as_ref());
        if let Some(expected) = expected {
            let known =
                context.workspace_revision.is_some() && expected.workspace_revision.is_some();
            let matches = known && context.workspace_revision == expected.workspace_revision;
            let stale_tip = latest_authenticated && known && !matches;
            latest_authenticated = false;
            current_snapshot &= matches;
            if !current_snapshot {
                evidence.push(if stale_tip {
                    verdict(item, EvidenceVerdict::Mismatch,
                        "receipt workspace revision is stale or does not match the current workspace state")
                } else {
                    verdict(item, EvidenceVerdict::Unverifiable,
                        "authenticated history does not prove the final workspace revision")
                });
                continue;
            }
            if context
                .workspace_revision_before
                .as_ref()
                .is_some_and(|before| Some(before) != context.workspace_revision.as_ref())
            {
                current_snapshot = false;
                evidence.push(verdict(
                    item,
                    EvidenceVerdict::Unverifiable,
                    "workspace changed during shell execution; rerun tests on the final tree",
                ));
                continue;
            }
            if crate::acceptance::is_shell_tool(&item.tool) {
                // A signed non-success still supersedes an earlier pass when
                // the full output is unavailable.
                if let Some(execution) =
                    signed_shell_execution_with_payloads(item, args, output, context, key)
                {
                    executions.push(execution);
                } else {
                    unattested_shell = true;
                }
            }
        }
        evidence.push(proof);
    }
    evidence.reverse();
    executions.reverse();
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
    (verification, executions, unattested_shell)
}

pub(crate) type AuthenticatedEvidence<'a> = (
    &'a ReceiptContext,
    &'a VerifyingKey,
    Option<JsonValue>,
    Option<JsonValue>,
);

pub(crate) fn authenticate_evidence<'a>(
    evidence: &WorkEvidence,
    result: &'a WorkResult,
    key: Option<&'a VerifyingKey>,
    expected: Option<&WorkReceiptExpectation<'_>>,
    artifact_store: Option<&ArtifactStore>,
) -> Result<AuthenticatedEvidence<'a>, EvidenceVerification> {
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
    let resolved_args = resolve_evidence_payload(
        evidence,
        evidence.arguments.as_ref(),
        evidence.args_artifact.as_ref(),
        &evidence.args_sha256,
        "argument",
        artifact_store,
    )?;
    let resolved_output = resolve_evidence_payload(
        evidence,
        evidence.output.as_ref(),
        evidence.output_artifact.as_ref(),
        &evidence.output_sha256,
        "output",
        artifact_store,
    )?;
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
        || expected.is_some_and(|expected| !expected.matches_identity(context))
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
    Ok((context, key, resolved_args, resolved_output))
}

fn resolve_evidence_payload(
    evidence: &WorkEvidence,
    inline: Option<&JsonValue>,
    artifact: Option<&ArtifactRef>,
    expected_digest: &str,
    label: &str,
    artifact_store: Option<&ArtifactStore>,
) -> Result<Option<JsonValue>, EvidenceVerification> {
    if let Some(value) = inline {
        if !matches_json_digest(value, expected_digest) {
            return Err(verdict(
                evidence,
                EvidenceVerdict::Mismatch,
                format!("{label} digest does not match the recorded {label}"),
            ));
        }
        if let Some(art) = artifact
            && art.sha256 != expected_digest
        {
            return Err(verdict(
                evidence,
                EvidenceVerdict::Mismatch,
                format!("{label} artifact digest does not match the recorded {label} digest"),
            ));
        }
        return Ok(Some(value.clone()));
    }
    let Some(art) = artifact else {
        return Ok(None);
    };
    if !is_sha256(&art.sha256) {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Mismatch,
            format!("{label} artifact contains a malformed digest"),
        ));
    }
    if art.sha256 != expected_digest {
        return Err(verdict(
            evidence,
            EvidenceVerdict::Mismatch,
            format!("{label} artifact digest does not match the signed {label} digest"),
        ));
    }
    let Some(store) = artifact_store else {
        return Ok(None);
    };
    let id = art.uri.strip_prefix(ARTIFACT_SCHEME).unwrap_or(&art.uri);
    match store.read(id) {
        Ok(raw) => {
            if raw.len() as u64 != art.byte_len || sha256_hex(raw.as_bytes()) != art.sha256 {
                return Err(verdict(
                    evidence,
                    EvidenceVerdict::Mismatch,
                    format!("{label} artifact content does not match its recorded SHA-256 digest"),
                ));
            }
            let parsed: JsonValue = kiana_json::parse(&raw).map_err(|_| {
                verdict(
                    evidence,
                    EvidenceVerdict::Mismatch,
                    format!("{label} artifact payload is not valid JSON"),
                )
            })?;
            if !matches_json_digest(&parsed, expected_digest) {
                return Err(verdict(
                    evidence,
                    EvidenceVerdict::Mismatch,
                    format!("{label} artifact JSON digest does not match the recorded {label}"),
                ));
            }
            Ok(Some(parsed))
        }
        Err(ArtifactError::PathTraversal(_)) => Err(verdict(
            evidence,
            EvidenceVerdict::Mismatch,
            format!("{label} artifact URI `{}` is invalid", art.uri),
        )),
        Err(_) => Ok(None),
    }
}

impl WorkReceiptExpectation<'_> {
    fn matches_identity(&self, context: &ReceiptContext) -> bool {
        context.work_uid.as_deref() == Some(self.work_uid)
            && context.work_id == Some(self.work_id.0)
            && context.run_id.as_deref() == Some(self.run_id)
            && context.parent_session_id == self.parent_session_id
            && (self.worker_session_ids.is_empty()
                || self.worker_session_ids.contains(&context.child_session_id))
            && self
                .workdir
                .as_ref()
                .is_some_and(|workdir| context.workdir == *workdir)
    }
}

fn verify_complete_evidence(
    evidence: &WorkEvidence,
    resolved_args: Option<&JsonValue>,
    resolved_output: Option<&JsonValue>,
) -> EvidenceVerification {
    if evidence.host_builtin != Some(true) {
        return verdict(
            evidence,
            EvidenceVerdict::Unverifiable,
            "receipt lacks host built-in execution provenance",
        );
    }
    for (raw, artifact, label) in [
        (resolved_args, evidence.args_artifact.as_ref(), "arguments"),
        (resolved_output, evidence.output_artifact.as_ref(), "output"),
    ] {
        if raw.is_none() {
            let detail = match artifact {
                Some(art) => format!(
                    "persisted {label} artifact `{}` could not be loaded from the artifact store",
                    art.uri
                ),
                None => {
                    format!("raw {label} were not persisted; a digest alone cannot be re-checked")
                }
            };
            return verdict(evidence, EvidenceVerdict::Unverifiable, detail);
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
#[allow(dead_code)]
pub(crate) fn evidence_as_execution(
    evidence: &WorkEvidence,
    context: &ReceiptContext,
    key: &VerifyingKey,
) -> Option<ExecutionRecord> {
    evidence.output.as_ref()?;
    signed_shell_execution_with_payloads(
        evidence,
        evidence.arguments.clone(),
        evidence.output.clone(),
        context,
        key,
    )
}

fn signed_shell_execution_with_payloads(
    evidence: &WorkEvidence,
    arguments: Option<JsonValue>,
    output: Option<JsonValue>,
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
        arguments,
        output,
        args_artifact: evidence.args_artifact.clone(),
        output_artifact: evidence.output_artifact.clone(),
        status,
        failure_stage: evidence.failure_stage,
        host_builtin: evidence.host_builtin,
        signed_receipt: Some(evidence.signed_receipt.clone()?),
        seq: evidence.seq,
    };
    ExecutionRecord::from_persisted_receipt(receipt, context, key)
}

mod workbench;
pub(crate) use workbench::workbench_output;
