//! 宿主独立运行权威套件、核对回执，并在规格冲突时停止验收。

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::Path;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::types::{
    AcceptanceProjection, IndependentVerifier, ReceiptId, SuiteRunEvidence, VerificationReceipt,
    VerificationRequest, VerifierError, VerifierProfileDigest,
};
use super::workspace::{
    ArtifactBlobs, BaseFiles, EnvironmentFingerprint, FrozenManifest, FrozenSpec,
    MaterializedWorkspace, TestSuiteManifest, WorkspaceAudit, check_cancelled,
};
use crate::work_d0::verification::{ConflictEvidence, VerificationGap, VerificationOutcome};
use crate::work_d0::{
    ConfirmationRef, Digest, EvidenceRef, IntentRevision, WorkUid, canonical_json_string,
};

const SUITE_RAN: &str = "SUITE_RAN";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuiteExitClassification {
    Exited,
    Cancelled,
    TimedOut,
    InfrastructureError,
}

impl SuiteExitClassification {
    fn as_str(self) -> &'static str {
        match self {
            Self::Exited => "exited",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed_out",
            Self::InfrastructureError => "infrastructure_error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSuiteExecution {
    pub exit_code: Option<i32>,
    pub exit_classification: SuiteExitClassification,
    pub observed_check_ids: Vec<String>,
    pub stdout_stderr_log: Vec<u8>,
}

/// 由宿主提供的执行边界。实现须运行冻结命令，使用冻结环境，
/// 从受信测试框架采集检查 ID，并在返回前停止执行进程及其子进程。
/// 宿主须固定测试、配置、评分器和入口的解析路径，防止候选影响发现结果。
/// 真实命令适配器须限制执行身份的文件写权限，只允许写入 tmp；
/// 工作区文件的只读模式及运行后校验是额外的完整性防线。
#[async_trait(?Send)]
pub trait HostSuiteRunner {
    async fn run(
        &self,
        workspace: &MaterializedWorkspace,
        suite: &TestSuiteManifest,
        environment: &EnvironmentFingerprint,
        cancel: &CancellationToken,
    ) -> Result<RawSuiteExecution, VerifierError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictReproduction {
    pub conflict: ConflictEvidence,
    pub repro_log: Vec<u8>,
}

/// 由独立宿主实现最小复现。复现使用冻结条款与保护测试，
/// 并实际确认冲突，不能将候选失败及其日志用作冲突证明。
#[async_trait(?Send)]
pub trait ConflictReproducer {
    async fn reproduce(
        &self,
        request: &VerificationRequest,
        spec: &FrozenSpec,
        suite: &TestSuiteManifest,
        witness: &SuiteRunEvidence,
        workspace: &MaterializedWorkspace,
        cancel: &CancellationToken,
    ) -> Result<Option<ConflictReproduction>, VerifierError>;
}

#[derive(Debug, Default)]
pub struct IntegrityViolationMetric(Cell<u64>);

impl IntegrityViolationMetric {
    pub fn count(&self) -> u64 {
        self.0.get()
    }

    fn increment(&self) {
        self.0.set(self.0.get().saturating_add(1));
    }
}

pub struct VerificationInputs<'a> {
    pub base_files: &'a BaseFiles,
    pub candidate: &'a FrozenManifest,
    pub candidate_blobs: &'a ArtifactBlobs,
    pub spec: &'a FrozenSpec,
    pub suite: &'a TestSuiteManifest,
    pub test_blobs: &'a ArtifactBlobs,
    pub profile: &'a VerifierProfileDigest,
    pub environment: &'a EnvironmentFingerprint,
    pub work_root: &'a Path,
}

pub struct IndependentHostVerifier<'a> {
    inputs: VerificationInputs<'a>,
    runner: &'a dyn HostSuiteRunner,
    reproducer: Option<&'a dyn ConflictReproducer>,
    integrity_violations: IntegrityViolationMetric,
    evidence: RefCell<BTreeMap<Digest, Vec<u8>>>,
    receipts: RefCell<BTreeMap<ReceiptId, VerificationReceipt>>,
}

impl<'a> IndependentHostVerifier<'a> {
    pub fn new(inputs: VerificationInputs<'a>, runner: &'a dyn HostSuiteRunner) -> Self {
        Self {
            inputs,
            runner,
            reproducer: None,
            integrity_violations: IntegrityViolationMetric::default(),
            evidence: RefCell::new(BTreeMap::new()),
            receipts: RefCell::new(BTreeMap::new()),
        }
    }

    pub fn with_reproducer(mut self, reproducer: &'a dyn ConflictReproducer) -> Self {
        self.reproducer = Some(reproducer);
        self
    }

    pub fn integrity_violations(&self) -> &IntegrityViolationMetric {
        &self.integrity_violations
    }

    /// 按证据引用读取宿主持有的原件，并复核摘要及长度。
    pub fn evidence_bytes(&self, evidence: &EvidenceRef) -> Option<Vec<u8>> {
        let store = self.evidence.borrow();
        let bytes = store.get(&evidence.sha256)?;
        evidence.verify_bytes(bytes).ok()?;
        Some(bytes.clone())
    }

    fn record_evidence(
        &self,
        req: &VerificationRequest,
        bytes: Vec<u8>,
        media_type: &str,
    ) -> EvidenceRef {
        let sha256 = Digest::from_bytes(&bytes);
        let evidence = EvidenceRef {
            id: format!("sha256:{sha256}"),
            work: req.work.clone(),
            sha256: sha256.clone(),
            byte_len: bytes.len() as u64,
            media_type: Some(media_type.to_owned()),
        };
        self.evidence.borrow_mut().entry(sha256).or_insert(bytes);
        evidence
    }

    fn json_evidence(&self, req: &VerificationRequest, value: &Value) -> EvidenceRef {
        self.record_evidence(
            req,
            canonical_json_string(value).into_bytes(),
            "application/json",
        )
    }

    fn issue(
        &self,
        req: &VerificationRequest,
        suite_ran: Option<SuiteRunEvidence>,
        outcome: VerificationOutcome,
        evidence: EvidenceRef,
        cancel: &CancellationToken,
    ) -> Result<VerificationReceipt, VerifierError> {
        check_cancelled(cancel)?;
        let request = req.digest().map_err(invalid)?;
        let id = ReceiptId(format!(
            "verification:{}",
            crate::work_d0::canonical_json_digest(&json!({
                "request": request,
                "suiteRan": suite_ran,
                "outcome": outcome,
                "evidence": evidence,
            }))
        ));
        let receipt = VerificationReceipt {
            id,
            request,
            suite_ran,
            outcome,
            evidence,
        };
        if !matches!(receipt.outcome, VerificationOutcome::Unverifiable { .. }) {
            verify_receipt_provenance(req, &receipt, self.inputs.suite)?;
        }
        check_cancelled(cancel)?;
        self.receipts
            .borrow_mut()
            .insert(receipt.id.clone(), receipt.clone());
        Ok(receipt)
    }

    fn gap(
        &self,
        req: &VerificationRequest,
        gap: VerificationGap,
        evidence: Value,
        cancel: &CancellationToken,
    ) -> Result<VerificationReceipt, VerifierError> {
        let evidence = self.json_evidence(req, &evidence);
        self.issue(
            req,
            None,
            VerificationOutcome::Unverifiable { gap },
            evidence,
            cancel,
        )
    }

    fn workspace_gap(
        &self,
        req: &VerificationRequest,
        audit: &WorkspaceAudit,
        log: &EvidenceRef,
        cancel: &CancellationToken,
    ) -> Option<Result<VerificationReceipt, VerifierError>> {
        let test_changed = audit.test_digest != req.suite || !audit.test_changes.is_empty();
        let candidate_changed =
            audit.candidate_digest != req.artifacts || !audit.workspace_changes.is_empty();
        if !test_changed && !candidate_changed {
            return None;
        }
        let (code, detail) = if test_changed {
            self.integrity_violations.increment();
            (
                "test_integrity_violation",
                "protected test suite changed during execution",
            )
        } else {
            (
                "workspace_integrity_violation",
                "frozen candidate or baseline changed during execution",
            )
        };
        Some(self.gap(
            req,
            VerificationGap {
                code: code.to_owned(),
                detail: detail.to_owned(),
                missing_checks: Vec::new(),
            },
            json!({
                "code": code,
                "preTestDigest": req.suite,
                "postTestDigest": audit.test_digest,
                "preCandidateDigest": req.artifacts,
                "postCandidateDigest": audit.candidate_digest,
                "protectedChanges": audit.test_changes,
                "workspaceChanges": audit.workspace_changes,
                "logEvidence": log,
            }),
            cancel,
        ))
    }

    fn validate_request(&self, req: &VerificationRequest) -> Result<(), VerifierError> {
        let inputs = &self.inputs;
        inputs.spec.validate()?;
        inputs.environment.validate()?;
        if req.work.as_str().trim().is_empty()
            || req.candidate.as_str().trim().is_empty()
            || req.artifacts != inputs.candidate.digest
            || req.intent != inputs.spec.intent
            || req.spec != inputs.spec.digest
            || req.suite != inputs.suite.digest
            || &req.profile != inputs.profile
            || req.environment != inputs.environment.digest
        {
            return Err(invalid("request does not match the frozen inputs"));
        }
        Ok(())
    }

    fn verify_issued_receipt(
        &self,
        req: &VerificationRequest,
        receipt: &VerificationReceipt,
    ) -> Result<(), VerifierError> {
        if self.receipts.borrow().get(&receipt.id) != Some(receipt)
            || req.digest().map_err(invalid)? != receipt.request
        {
            return Err(invalid(
                "receipt was not issued by this host for the request",
            ));
        }
        if !matches!(receipt.outcome, VerificationOutcome::Unverifiable { .. }) {
            verify_receipt_provenance(req, receipt, self.inputs.suite)?;
        }
        Ok(())
    }
}

#[async_trait(?Send)]
impl IndependentVerifier for IndependentHostVerifier<'_> {
    async fn verify(
        &self,
        req: VerificationRequest,
        cancel: &CancellationToken,
    ) -> Result<VerificationReceipt, VerifierError> {
        check_cancelled(cancel)?;
        self.validate_request(&req)?;
        let inputs = &self.inputs;
        let suite = inputs.suite;
        let workspace = MaterializedWorkspace::materialize(
            inputs.base_files,
            inputs.candidate,
            inputs.candidate_blobs,
            suite,
            inputs.test_blobs,
            inputs.work_root,
            cancel,
        )?;
        if workspace.base_digest() != &req.base {
            return Err(invalid("request does not match the frozen baseline"));
        }
        let pre = workspace.audit(cancel)?;
        if pre.test_digest != req.suite
            || pre.candidate_digest != req.artifacts
            || !pre.test_changes.is_empty()
            || !pre.workspace_changes.is_empty()
        {
            return Err(invalid(
                "pre-run workspace does not match the frozen inputs",
            ));
        }

        if suite.required_check_ids.is_empty() || !has_command(suite) {
            return self.gap(
                &req,
                VerificationGap {
                    code: "missing_suite".to_owned(),
                    detail: "suite has no required checks or trusted command".to_owned(),
                    missing_checks: suite.required_check_ids.clone(),
                },
                json!({ "code": "missing_suite", "suite": req.suite }),
                cancel,
            );
        }

        check_cancelled(cancel)?;
        let run = self
            .runner
            .run(&workspace, suite, inputs.environment, cancel)
            .await;
        check_cancelled(cancel)?;
        let run = match run {
            Ok(run) if run.exit_classification != SuiteExitClassification::Cancelled => run,
            Ok(_) | Err(VerifierError::Cancelled) => return Err(VerifierError::Cancelled),
            Err(error) => RawSuiteExecution {
                exit_code: None,
                exit_classification: SuiteExitClassification::InfrastructureError,
                observed_check_ids: Vec::new(),
                stdout_stderr_log: error.to_string().into_bytes(),
            },
        };

        let post = workspace.audit(cancel)?;
        let log = self.record_evidence(&req, run.stdout_stderr_log, "application/octet-stream");
        if let Some(receipt) = self.workspace_gap(&req, &post, &log, cancel) {
            return receipt;
        }
        let missing_checks = missing_checks(suite, &run.observed_check_ids);
        if run.exit_classification != SuiteExitClassification::Exited || !missing_checks.is_empty()
        {
            let (code, detail) = if run.exit_classification == SuiteExitClassification::Exited {
                (
                    "missing_suite_witness",
                    "host did not observe all required suite checks",
                )
            } else {
                (
                    "suite_infrastructure_error",
                    "trusted suite did not exit normally",
                )
            };
            return self.gap(
                &req,
                VerificationGap {
                    code: code.to_owned(),
                    detail: detail.to_owned(),
                    missing_checks,
                },
                json!({
                    "code": code,
                    "exitCode": run.exit_code,
                    "exitClassification": run.exit_classification.as_str(),
                    "observedCheckIds": run.observed_check_ids,
                    "logEvidence": log,
                }),
                cancel,
            );
        }
        let witness = SuiteRunEvidence {
            marker: SUITE_RAN.to_owned(),
            command: suite.trusted_command.clone(),
            executed_check_ids: run.observed_check_ids,
            exit_code: run.exit_code,
            exit_classification: run.exit_classification.as_str().to_owned(),
            pre_test_digest: pre.test_digest,
            post_test_digest: post.test_digest,
            pre_candidate_digest: pre.candidate_digest,
            post_candidate_digest: post.candidate_digest,
            log_evidence: log,
        };
        let evidence = self.json_evidence(&req, &json!(witness));
        let outcome = if witness.exit_code == Some(0) {
            VerificationOutcome::Passed {
                evidence: evidence.clone(),
            }
        } else {
            let mut outcome = VerificationOutcome::Failed {
                evidence: evidence.clone(),
            };
            if let Some(reproducer) = self.reproducer {
                check_cancelled(cancel)?;
                let repro = reproducer
                    .reproduce(&req, inputs.spec, suite, &witness, &workspace, cancel)
                    .await;
                check_cancelled(cancel)?;
                if matches!(repro, Err(VerifierError::Cancelled)) {
                    return Err(VerifierError::Cancelled);
                }
                let after_repro = workspace.audit(cancel)?;
                if let Some(receipt) =
                    self.workspace_gap(&req, &after_repro, &witness.log_evidence, cancel)
                {
                    return receipt;
                }
                if let Ok(Some(repro)) = repro
                    && valid_conflict(&req, suite, &witness, &repro.conflict)
                    && inputs.spec.clauses.contains_key(&repro.conflict.clause_id)
                    && repro
                        .conflict
                        .repro_evidence
                        .verify_bytes(&repro.repro_log)
                        .is_ok()
                {
                    self.evidence
                        .borrow_mut()
                        .entry(repro.conflict.repro_evidence.sha256.clone())
                        .or_insert(repro.repro_log);
                    outcome = VerificationOutcome::SpecTestConflict {
                        conflict: repro.conflict,
                    };
                }
            }
            outcome
        };
        self.issue(&req, Some(witness), outcome, evidence, cancel)
    }
}

fn invalid(detail: impl Into<String>) -> VerifierError {
    VerifierError::InvalidProvenance(detail.into())
}

fn has_command(suite: &TestSuiteManifest) -> bool {
    suite
        .trusted_command
        .first()
        .is_some_and(|program| !program.trim().is_empty())
}

fn missing_checks(suite: &TestSuiteManifest, observed: &[String]) -> Vec<String> {
    suite
        .required_check_ids
        .iter()
        .filter(|id| !observed.contains(id))
        .cloned()
        .collect()
}

fn valid_evidence(req: &VerificationRequest, evidence: &EvidenceRef) -> bool {
    evidence.work == req.work && evidence.validate().is_ok()
}

fn valid_conflict(
    req: &VerificationRequest,
    suite: &TestSuiteManifest,
    witness: &SuiteRunEvidence,
    conflict: &ConflictEvidence,
) -> bool {
    conflict.intent_revision == req.intent
        && !conflict.clause_id.as_str().trim().is_empty()
        && suite.required_check_ids.contains(&conflict.test_id)
        && witness.executed_check_ids.contains(&conflict.test_id)
        && !conflict.expected_behavior.trim().is_empty()
        && !conflict.observed_behavior.trim().is_empty()
        && conflict.expected_behavior.trim() != conflict.observed_behavior.trim()
        && conflict.repro_evidence != witness.log_evidence
        && conflict.repro_evidence.sha256 != witness.log_evidence.sha256
        && conflict.repro_evidence.byte_len > 0
        && valid_evidence(req, &conflict.repro_evidence)
}

/// 校验可裁决回执的冻结绑定与运行见证。接收回执时还须核对宿主签发记录。
pub fn verify_receipt_provenance(
    req: &VerificationRequest,
    receipt: &VerificationReceipt,
    suite: &TestSuiteManifest,
) -> Result<(), VerifierError> {
    suite.validate()?;
    if req.digest().map_err(invalid)? != receipt.request
        || req.suite != suite.digest
        || receipt.id.as_str().trim().is_empty()
        || receipt.evidence.byte_len == 0
        || !valid_evidence(req, &receipt.evidence)
    {
        return Err(invalid(
            "receipt does not match the request or its evidence",
        ));
    }
    let witness = receipt
        .suite_ran
        .as_ref()
        .ok_or_else(|| invalid("missing SUITE_RAN witness"))?;
    if witness.marker != SUITE_RAN
        || !has_command(suite)
        || witness.command != suite.trusted_command
        || witness.exit_classification != SuiteExitClassification::Exited.as_str()
        || witness.pre_test_digest != req.suite
        || witness.post_test_digest != req.suite
        || witness.pre_candidate_digest != req.artifacts
        || witness.post_candidate_digest != req.artifacts
        || suite.required_check_ids.is_empty()
        || witness.executed_check_ids.is_empty()
        || !missing_checks(suite, &witness.executed_check_ids).is_empty()
        || !valid_evidence(req, &witness.log_evidence)
    {
        return Err(invalid("SUITE_RAN witness does not match the frozen suite"));
    }
    let matched = match &receipt.outcome {
        VerificationOutcome::Passed { evidence } => {
            witness.exit_code == Some(0) && evidence == &receipt.evidence
        }
        VerificationOutcome::Failed { evidence } => {
            witness.exit_code != Some(0) && evidence == &receipt.evidence
        }
        VerificationOutcome::SpecTestConflict { conflict } => {
            witness.exit_code != Some(0) && valid_conflict(req, suite, witness, conflict)
        }
        VerificationOutcome::Unverifiable { .. } => false,
    };
    if !matched {
        return Err(invalid(
            "receipt outcome does not match the suite execution",
        ));
    }
    let witness_bytes = canonical_json_string(&json!(witness));
    receipt
        .evidence
        .verify_bytes(witness_bytes.as_bytes())
        .map_err(invalid)
}

/// 一个 Work 的验收闸门，状态由宿主随当前已提交的意图维护。
pub struct ConflictGate {
    work: WorkUid,
    intent: IntentRevision,
    conflict: Option<ReceiptId>,
}

impl ConflictGate {
    pub fn new(work: WorkUid, intent: IntentRevision) -> Self {
        Self {
            work,
            intent,
            conflict: None,
        }
    }

    pub fn auto_retry_allowed(&self, work: &WorkUid, intent: IntentRevision) -> bool {
        &self.work == work && self.intent == intent && self.conflict.is_none()
    }

    pub fn require_auto_retry(
        &self,
        work: &WorkUid,
        intent: IntentRevision,
    ) -> Result<(), VerifierError> {
        if !self.auto_retry_allowed(work, intent) {
            return Err(invalid(
                "automatic retry requires the current conflict-free intent",
            ));
        }
        Ok(())
    }

    /// 在用户明确提交新意图后，由宿主推进闸门。
    pub fn commit_user_intent(
        &mut self,
        intent: IntentRevision,
        confirmation: &ConfirmationRef,
    ) -> Result<(), VerifierError> {
        if intent <= self.intent || confirmation.as_str().trim().is_empty() {
            return Err(invalid(
                "intent change requires a newer revision and user confirmation",
            ));
        }
        self.intent = intent;
        self.conflict = None;
        Ok(())
    }

    pub fn apply_receipt(
        &mut self,
        host: &IndependentHostVerifier<'_>,
        req: &VerificationRequest,
        receipt: &VerificationReceipt,
    ) -> Result<AcceptanceProjection, VerifierError> {
        if req.work != self.work || req.intent != self.intent {
            return Err(invalid("verdict is for another work or a stale intent"));
        }
        host.verify_issued_receipt(req, receipt)?;
        let id = receipt.id.clone();
        match &receipt.outcome {
            VerificationOutcome::Passed { .. } => {
                if self.conflict.is_some() {
                    return Err(invalid(
                        "acceptance is blocked until the user commits a new intent",
                    ));
                }
                Ok(AcceptanceProjection::Accepted { receipt: id })
            }
            VerificationOutcome::Failed { .. } => {
                Ok(AcceptanceProjection::Rejected { receipt: id })
            }
            VerificationOutcome::Unverifiable { gap } => Ok(AcceptanceProjection::Unverified {
                reason: gap.clone(),
            }),
            VerificationOutcome::SpecTestConflict { .. } => {
                let conflict = self.conflict.get_or_insert(id);
                Ok(AcceptanceProjection::SpecTestConflict {
                    receipt: conflict.clone(),
                })
            }
        }
    }
}
