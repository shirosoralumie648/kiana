//! 将一次性审批投影到 D0 的 Work 写线。先提交 journal，再更新本地决定和消费状态。

use std::collections::BTreeMap;

use serde_json::{Value, json};
use uuid::Uuid;

use kiana_session::subagent::work::RunId;
use kiana_session::work_d0::ledger::{LedgerChange, LedgerRequest, WorkWriter};
use kiana_session::work_d0::{
    CommitError, CommitReceipt, WorkRevision, WorkUid, canonical_json_digest, canonical_json_string,
};

use super::{
    ApprovalBindingV3, ApprovalId, ApprovalToken, Deadline, Decision, DecisionSeq, DenyReason,
    ExecutionPermit,
};

/// 控制面可见的最小审批卡片。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalSummary {
    pub approval_id: ApprovalId,
    pub work: WorkUid,
    pub run: RunId,
    pub decision_seq: DecisionSeq,
    pub expires_at: Deadline,
    pub summary: &'static str,
}

/// 决定收据。内部令牌从宿主接口取出，排除在调试和序列化输出之外。
#[derive(Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionReceipt {
    pub approval_id: ApprovalId,
    pub decision_seq: DecisionSeq,
    pub decision: Decision,
    #[serde(skip)]
    pub commit: CommitReceipt,
    #[serde(skip)]
    token: Option<ApprovalToken>,
}

impl std::fmt::Debug for DecisionReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecisionReceipt")
            .field("approval_id", &self.approval_id)
            .field("decision_seq", &self.decision_seq)
            .field("decision", &self.decision)
            .finish()
    }
}

impl DecisionReceipt {
    /// 将批准产生的能力转交给宿主执行路径。
    pub fn into_token(self) -> Option<ApprovalToken> {
        self.token
    }
}

/// 宿主在执行前取得的当前绑定、运行状态和 WP04 结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionView {
    pub binding: ApprovalBindingV3,
    pub run_active: bool,
    pub run_cancelled: bool,
    pub wp04_denied: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApprovalV3Error {
    #[error("approval does not exist")]
    NotFound,
    #[error("approval decision sequence changed")]
    SequenceConflict,
    #[error("approval already has a terminal decision")]
    AlreadyDecided,
    #[error("approval decision sequence is exhausted")]
    SequenceExhausted,
    #[error("approval deadline has passed")]
    Expired,
    #[error("approval binding does not match the Work request")]
    InvalidBinding,
    #[error("approval run is inactive")]
    RunInactive,
    #[error("approval ledger commit failed")]
    Commit(#[from] CommitError),
}

impl ApprovalV3Error {
    fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::SequenceConflict => "sequence_conflict",
            Self::AlreadyDecided => "already_decided",
            Self::SequenceExhausted => "sequence_exhausted",
            Self::Expired => "token_expired",
            Self::InvalidBinding => "invalid_binding",
            Self::RunInactive => "run_inactive",
            Self::Commit(CommitError::RevisionConflict { .. }) => "revision_conflict",
            Self::Commit(_) => "commit_failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AdmissionError {
    #[error("execution admission denied: {0:?}")]
    Denied(DenyReason),
    #[error("approval token is invalid")]
    InvalidToken,
    #[error("execution admission ledger commit failed")]
    Commit(#[from] CommitError),
}

impl AdmissionError {
    fn audit_reason(&self) -> Value {
        match self {
            Self::Denied(reason) => json!(reason),
            Self::InvalidToken => json!({ "code": "invalid_token" }),
            Self::Commit(CommitError::RevisionConflict { .. }) => {
                json!({ "code": "revision_conflict" })
            }
            Self::Commit(_) => json!({ "code": "commit_failed" }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordState {
    Pending,
    Approved,
    Closed,
    Consumed,
}

struct ApprovalRecord {
    request: LedgerRequest,
    binding: ApprovalBindingV3,
    expires_at: Deadline,
    decision_seq: DecisionSeq,
    state: RecordState,
}

impl ApprovalRecord {
    fn summary(&self, approval_id: ApprovalId) -> PendingApprovalSummary {
        PendingApprovalSummary {
            approval_id,
            work: self.binding.work.clone(),
            run: self.binding.run.clone(),
            decision_seq: self.decision_seq,
            expires_at: self.expires_at,
            summary: "Local action requires one-time approval",
        }
    }
}

/// 单个宿主的审批投影。Work 修订 CAS 约束成功写入，失败尝试进入本地脱敏审计。
#[derive(Default)]
pub struct ApprovalStoreV3 {
    records: BTreeMap<ApprovalId, ApprovalRecord>,
    grants: BTreeMap<ApprovalId, ApprovalId>,
    work_fences: BTreeMap<WorkUid, CommitReceipt>,
    audit: Vec<String>,
}

impl ApprovalStoreV3 {
    pub fn new() -> Self {
        Self::default()
    }

    /// 返回规范 JSON 审计记录，包含成功提交与未推进 Work 修订的拒绝。
    pub fn audit_log(&self) -> &[String] {
        &self.audit
    }

    /// 查询仍可决定的卡片，供只收到 Ask ID 的控制面读取。
    pub fn pending_summary(&self, id: &ApprovalId) -> Option<PendingApprovalSummary> {
        let record = self.records.get(id)?;
        (record.state == RecordState::Pending).then(|| record.summary(id.clone()))
    }

    /// 提交 Pending，随后才把可见审批 ID 交给控制面。
    pub fn begin_approval(
        &mut self,
        writer: &mut dyn WorkWriter,
        expected_rev: WorkRevision,
        request: LedgerRequest,
        binding: ApprovalBindingV3,
        expires_at: Deadline,
    ) -> Result<PendingApprovalSummary, ApprovalV3Error> {
        let result = self.begin(writer, expected_rev, request, binding, expires_at);
        if let Err(error) = &result {
            self.audit.push(canonical_json_string(&json!({
                "kind": "work_d4.approval_request_rejected",
                "reason": { "code": error.code() },
            })));
        }
        result
    }

    fn begin(
        &mut self,
        writer: &mut dyn WorkWriter,
        expected_rev: WorkRevision,
        request: LedgerRequest,
        binding: ApprovalBindingV3,
        expires_at: Deadline,
    ) -> Result<PendingApprovalSummary, ApprovalV3Error> {
        if binding.work != request.work_uid
            || binding.run != binding.attempt.run
            || expected_rev != request.expected
        {
            return Err(ApprovalV3Error::InvalidBinding);
        }
        if let Some(fence) = self.work_fences.get(&binding.work)
            && fence.revision == expected_rev
            && fence.active_run.as_ref() != Some(&binding.run)
        {
            return Err(ApprovalV3Error::RunInactive);
        }

        let approval_id = fresh_id();
        let decision_seq = DecisionSeq(1);
        let event = json!({
            "kind": "work_d4.approval_requested",
            "approvalId": approval_id,
            "decisionSeq": decision_seq,
            "runDigest": canonical_json_digest(&json!(binding.run)),
            "bindingDigest": binding_digest(&binding),
            "expiresAtMs": expires_at.0.to_string(),
        });
        let receipt = self.commit(writer, request.clone(), &event)?;
        // D0 的收据提供该修订对应的 Run。无活动 Run 时没有可决定的 Pending 投影。
        if receipt.active_run.as_ref() != Some(&binding.run) {
            return Err(ApprovalV3Error::RunInactive);
        }

        let record = ApprovalRecord {
            request,
            binding,
            expires_at,
            decision_seq,
            state: RecordState::Pending,
        };
        let summary = record.summary(approval_id.clone());
        self.records.insert(approval_id, record);
        Ok(summary)
    }

    fn commit(
        &mut self,
        writer: &mut dyn WorkWriter,
        request: LedgerRequest,
        event: &Value,
    ) -> Result<CommitReceipt, CommitError> {
        let event = canonical_json_string(event);
        let receipt = writer.commit(
            request.expected,
            LedgerChange::RecordAuditEvent {
                request,
                event: event.clone(),
            },
        )?;
        self.work_fences
            .insert(receipt.work_uid.clone(), receipt.clone());
        self.audit.push(event);
        Ok(receipt)
    }

    fn current_request(&self, record: &ApprovalRecord) -> LedgerRequest {
        let mut request = record.request.clone();
        request.expected = self.work_fences[&request.work_uid].revision;
        request
    }

    fn run_active(&self, record: &ApprovalRecord) -> bool {
        self.work_fences[&record.binding.work].active_run.as_ref() == Some(&record.binding.run)
    }

    pub(super) fn audit_admission_denial(&mut self, reason: &DenyReason) {
        self.audit.push(canonical_json_string(&json!({
            "kind": "work_d4.local_admission_rejected",
            "reason": reason,
        })));
    }
}

/// 对 Pending 的序号做 CAS，提交唯一终态。只有成功的 ApproveOnce 能创建令牌。
pub fn decide(
    store: &mut ApprovalStoreV3,
    writer: &mut dyn WorkWriter,
    id: &ApprovalId,
    expected: DecisionSeq,
    action: Decision,
    now_ms: u64,
) -> Result<DecisionReceipt, ApprovalV3Error> {
    let result = apply_decision(store, writer, id, expected, action, now_ms);
    if let Err(error) = &result {
        let record = store.records.get_key_value(id);
        store.audit.push(canonical_json_string(&json!({
            "kind": "work_d4.approval_decision_rejected",
            "approvalId": record.map(|(id, _)| id),
            "decision": action,
            "expectedSeq": expected.0.to_string(),
            "decisionSeq": record.map(|(_, record)| record.decision_seq),
            "reason": { "code": error.code() },
            "nowMs": now_ms.to_string(),
            "expiresAtMs": record.map(|(_, record)| record.expires_at.0.to_string()),
        })));
    }
    result
}

fn apply_decision(
    store: &mut ApprovalStoreV3,
    writer: &mut dyn WorkWriter,
    id: &ApprovalId,
    expected: DecisionSeq,
    action: Decision,
    now_ms: u64,
) -> Result<DecisionReceipt, ApprovalV3Error> {
    let record = store.records.get(id).ok_or(ApprovalV3Error::NotFound)?;
    if record.decision_seq != expected {
        return Err(ApprovalV3Error::SequenceConflict);
    }
    if record.state != RecordState::Pending {
        return Err(ApprovalV3Error::AlreadyDecided);
    }
    let approving = action == Decision::ApproveOnce;
    if approving && now_ms >= record.expires_at.0 {
        return Err(ApprovalV3Error::Expired);
    }
    if approving && !store.run_active(record) {
        return Err(ApprovalV3Error::RunInactive);
    }

    let decision_seq = expected.next().ok_or(ApprovalV3Error::SequenceExhausted)?;
    let binding = record.binding.clone();
    let expires_at = record.expires_at;
    let event = json!({
        "kind": "work_d4.approval_decided",
        "approvalId": id,
        "decisionSeq": decision_seq,
        "decision": action,
        "bindingDigest": binding_digest(&binding),
        "nowMs": now_ms.to_string(),
        "expiresAtMs": expires_at.0.to_string(),
    });
    let commit = store.commit(writer, store.current_request(record), &event)?;

    let record = store.records.get_mut(id).expect("approval exists");
    record.decision_seq = decision_seq;
    record.state = RecordState::Closed;
    let token = if approving {
        // 能力 ID 独立于卡片 ID，避免从公开收据和绑定重构令牌。
        let token_id = fresh_id();
        store.grants.insert(token_id.clone(), id.clone());
        record.state = RecordState::Approved;
        Some(ApprovalToken {
            id: token_id,
            binding,
            decision_seq,
            expires_at,
        })
    } else {
        None
    };
    Ok(DecisionReceipt {
        approval_id: id.clone(),
        decision_seq,
        decision: action,
        commit,
        token,
    })
}

/// 复核内部令牌和当前上下文，先原子提交消费水位与 effect key，再签发许可。
pub fn consume(
    store: &mut ApprovalStoreV3,
    writer: &mut dyn WorkWriter,
    token: ApprovalToken,
    current: &ActionView,
    now_ms: u64,
) -> Result<ExecutionPermit, AdmissionError> {
    let result = apply_consumption(store, writer, &token, current, now_ms);
    if let Err(error) = &result {
        let approval = store.grants.get(&token.id);
        let record = approval.and_then(|id| store.records.get(id));
        let binding_fields = match (error, record) {
            (AdmissionError::Denied(DenyReason::BindingDrift { .. }), Some(record)) => {
                Some(json!({
                    "expected": binding_field_digests(&record.binding),
                    "current": binding_field_digests(&current.binding),
                }))
            }
            _ => None,
        };
        store.audit.push(canonical_json_string(&json!({
            "kind": "work_d4.approval_consumption_rejected",
            "approvalId": approval,
            "decisionSeq": record.map(|record| record.decision_seq),
            "reason": error.audit_reason(),
            "nowMs": now_ms.to_string(),
            "expiresAtMs": record.map(|record| record.expires_at.0.to_string()),
            "runActive": current.run_active && record.is_some_and(|record| store.run_active(record)),
            "runCancelled": current.run_cancelled,
            "alreadyConsumed": record.is_some_and(|record| record.state == RecordState::Consumed),
            "bindingDigest": record.map(|record| binding_digest(&record.binding)),
            "currentBindingDigest": binding_digest(&current.binding),
            "bindingFields": binding_fields,
            "wp04Denied": current.wp04_denied,
        })));
    }
    result
}

fn apply_consumption(
    store: &mut ApprovalStoreV3,
    writer: &mut dyn WorkWriter,
    token: &ApprovalToken,
    current: &ActionView,
    now_ms: u64,
) -> Result<ExecutionPermit, AdmissionError> {
    let id = store
        .grants
        .get(&token.id)
        .ok_or(AdmissionError::InvalidToken)?
        .clone();
    let record = &store.records[&id];
    if token.binding != record.binding
        || token.decision_seq != record.decision_seq
        || token.expires_at != record.expires_at
    {
        return Err(AdmissionError::InvalidToken);
    }

    if !current.run_active || current.run_cancelled || !store.run_active(record) {
        return Err(AdmissionError::Denied(DenyReason::RunInactive));
    }
    if now_ms >= token.expires_at.0 {
        return Err(AdmissionError::Denied(DenyReason::TokenExpired));
    }
    if record.state == RecordState::Consumed {
        return Err(AdmissionError::Denied(DenyReason::TokenAlreadyConsumed));
    }
    if let Some(field) = binding_drift(&token.binding, &current.binding) {
        return Err(AdmissionError::Denied(DenyReason::BindingDrift {
            field: field.into(),
        }));
    }
    if current.wp04_denied {
        return Err(AdmissionError::Denied(wp04_denial()));
    }

    let permit = execution_permit(current.binding.clone(), Some(&id));
    let event = json!({
        "kind": "work_d4.approval_consumed",
        "approvalId": id,
        "decisionSeq": token.decision_seq,
        "bindingDigest": binding_digest(&current.binding),
        "consumedAtMs": now_ms.to_string(),
        "effectKey": permit.effect_key,
    });
    store.commit(writer, store.current_request(record), &event)?;
    store.records.get_mut(&id).expect("approval exists").state = RecordState::Consumed;
    Ok(permit)
}

fn binding_drift(
    expected: &ApprovalBindingV3,
    current: &ApprovalBindingV3,
) -> Option<&'static str> {
    [
        ("work", expected.work != current.work),
        ("run", expected.run != current.run),
        ("attempt", expected.attempt != current.attempt),
        ("action", expected.action != current.action),
        ("scope", expected.scope != current.scope),
        ("profile", expected.profile != current.profile),
        ("policy", expected.policy != current.policy),
        ("authority", expected.authority != current.authority),
        ("intent", expected.intent != current.intent),
    ]
    .into_iter()
    .find_map(|(field, changed)| changed.then_some(field))
}

pub(super) fn wp04_denial() -> DenyReason {
    DenyReason::PolicyDenied {
        message: "Denied by the Work permission policy".into(),
    }
}

pub(super) fn execution_permit(
    binding: ApprovalBindingV3,
    approval_id: Option<&ApprovalId>,
) -> ExecutionPermit {
    let effect_key = canonical_json_digest(&json!({
        "kind": "work_d4.effect",
        "work": binding.work,
        "attempt": {
            "run": binding.attempt.run,
            "step": binding.attempt.step,
            "attempt": binding.attempt.attempt,
            "generation": binding.attempt.generation.0.to_string(),
        },
        "action": binding.action,
        "approvalId": approval_id,
    }));
    ExecutionPermit {
        permit_id: fresh_id().0,
        effect_key: effect_key.0,
        binding,
    }
}

fn binding_digest(binding: &ApprovalBindingV3) -> kiana_session::work_d0::Digest {
    canonical_json_digest(&binding_value(binding))
}

fn binding_field_digests(
    binding: &ApprovalBindingV3,
) -> BTreeMap<String, kiana_session::work_d0::Digest> {
    let Value::Object(fields) = binding_value(binding) else {
        unreachable!("approval binding is serialized as an object");
    };
    fields
        .into_iter()
        .map(|(field, value)| (field, canonical_json_digest(&value)))
        .collect()
}

fn binding_value(binding: &ApprovalBindingV3) -> Value {
    // 以十进制文本保存大整数，避免规范 JSON 的 JS 数值语义合并不同修订。
    let mut value = json!(binding);
    value["policy"] = json!(binding.policy.0.to_string());
    value["intent"] = json!(binding.intent.0.to_string());
    value["attempt"]["generation"] = json!(binding.attempt.generation.0.to_string());
    value
}

fn fresh_id() -> ApprovalId {
    ApprovalId(Uuid::new_v4().to_string())
}
