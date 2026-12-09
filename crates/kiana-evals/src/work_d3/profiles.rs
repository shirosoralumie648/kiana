//! 非编码交付的独立核验、人工确认历史和统一状态投影。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use kiana_session::work_d0::types::{
    CandidateRevision, CommitError, Digest, EvidenceRef, WorkUid, canonical_json_digest,
    canonical_json_string,
};
use kiana_session::work_d0::verification::{VerificationGap, VerificationOutcome};

use super::incumbent::MAX_SAFE_INTEGER;
use super::types::{
    AcceptanceProjection, ArtifactManifestDigest, DecisionId, NonCodingProfile, ReceiptId,
    VerificationReceipt, VerificationRequest, VerifierError, VerifierProfileDigest,
};

/// 冻结的字段约束。JSON 对象中未声明约束的必填字段须存在且非空。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FieldConstraint {
    NonEmptyString,
    Boolean,
    IntegerRange { min: i64, max: i64 },
}

impl FieldConstraint {
    fn matches(&self, value: &Value) -> bool {
        match self {
            Self::NonEmptyString => value.as_str().is_some_and(|text| !text.trim().is_empty()),
            Self::Boolean => value.is_boolean(),
            Self::IntegerRange { min, max } => value
                .as_i64()
                .is_some_and(|number| (*min..=*max).contains(&number)),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructuredDeliverableSchema {
    pub fields: BTreeMap<String, FieldConstraint>,
}

impl StructuredDeliverableSchema {
    pub fn digest(&self) -> Digest {
        canonical_json_digest(&json!({
            "schemaVersion": 1,
            "fields": self.fields,
        }))
    }
}

pub struct StructuredDeliverableOracle;

impl StructuredDeliverableOracle {
    pub fn profile_digest(profile: &NonCodingProfile) -> VerifierProfileDigest {
        VerifierProfileDigest::from_canonical_json(&json!({
            "schemaVersion": 1,
            "profile": profile,
        }))
    }

    /// 核验宿主从请求产物中读取的交付数据。自定义约束由宿主提供冻结 schema。
    pub fn evaluate(
        profile: &NonCodingProfile,
        req: &VerificationRequest,
        payload: &Value,
        citations: &[EvidenceRef],
    ) -> Result<VerificationReceipt, VerifierError> {
        Self::evaluate_with_schema(
            profile,
            req,
            payload,
            citations,
            &StructuredDeliverableSchema::default(),
        )
    }

    pub fn evaluate_with_schema(
        profile: &NonCodingProfile,
        req: &VerificationRequest,
        payload: &Value,
        citations: &[EvidenceRef],
        schema: &StructuredDeliverableSchema,
    ) -> Result<VerificationReceipt, VerifierError> {
        let NonCodingProfile::StructuredDeliverable {
            schema_digest,
            required_fields,
            require_source_citations,
        } = profile
        else {
            return Err(VerifierError::InvalidProvenance(
                "structured oracle requires a structured deliverable profile".into(),
            ));
        };
        if req.profile != Self::profile_digest(profile) || *schema_digest != schema.digest() {
            return Err(VerifierError::InvalidProvenance(
                "structured oracle profile or schema digest mismatch".into(),
            ));
        }
        if req.intent.0 > MAX_SAFE_INTEGER
            || required_fields.iter().any(|field| field.trim().is_empty())
            || schema.fields.iter().any(|(field, constraint)| {
                field.trim().is_empty()
                    || matches!(constraint, FieldConstraint::IntegerRange { min, max } if min > max
                        || min.unsigned_abs() > MAX_SAFE_INTEGER || max.unsigned_abs() > MAX_SAFE_INTEGER)
            })
        {
            return Err(VerifierError::InvalidProvenance(
                "structured oracle has invalid frozen inputs".into(),
            ));
        }
        let mut missing_checks = BTreeSet::new();
        if !payload.is_object() {
            missing_checks.insert("payload:object".to_owned());
        }
        for field in required_fields {
            if !payload.get(field).is_some_and(non_empty) {
                missing_checks.insert(format!("field:{field}"));
            }
        }
        for (field, constraint) in &schema.fields {
            if payload
                .get(field)
                .is_some_and(|value| !constraint.matches(value))
            {
                missing_checks.insert(format!("field:{field}"));
            }
        }
        if *require_source_citations {
            if citations.is_empty() {
                missing_checks.insert("source_citations".to_owned());
            }
            for (index, citation) in citations.iter().enumerate() {
                if citation.work != req.work
                    || citation.validate().is_err()
                    || !(1..=MAX_SAFE_INTEGER).contains(&citation.byte_len)
                {
                    missing_checks.insert(format!("citation:{index}"));
                }
            }
        }

        let request = req.digest().map_err(VerifierError::InvalidProvenance)?;
        let missing_checks: Vec<_> = missing_checks.into_iter().collect();
        let bytes = Self::evidence_bytes(req, payload, citations, &missing_checks)?;
        let sha256 = Digest::from_bytes(bytes.as_bytes());
        let evidence = EvidenceRef {
            id: format!("structured-deliverable:{sha256}"),
            work: req.work.clone(),
            sha256,
            byte_len: bytes.len() as u64,
            media_type: Some("application/json".into()),
        };
        evidence
            .validate()
            .map_err(VerifierError::InvalidProvenance)?;
        let outcome = if missing_checks.is_empty() {
            VerificationOutcome::Passed {
                evidence: evidence.clone(),
            }
        } else {
            VerificationOutcome::Unverifiable {
                gap: VerificationGap {
                    code: "structured_deliverable_checks_missing".into(),
                    detail: "Required deliverable checks were missing or invalid.".into(),
                    missing_checks,
                },
            }
        };

        Ok(VerificationReceipt {
            id: ReceiptId(evidence.id.clone()),
            request,
            suite_ran: None,
            outcome,
            evidence,
        })
    }

    /// 重建回执引用的证据字节，供宿主内容寻址归档。
    pub fn evidence_bytes(
        req: &VerificationRequest,
        payload: &Value,
        citations: &[EvidenceRef],
        missing_checks: &[String],
    ) -> Result<String, VerifierError> {
        let request = req.digest().map_err(VerifierError::InvalidProvenance)?;
        Ok(canonical_json_string(&json!({
            "schemaVersion": 1,
            "request": request,
            "payload": payload,
            "citations": citations,
            "missingChecks": missing_checks,
        })))
    }
}

fn non_empty(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualConfirmationRecord {
    pub operator: String,
    pub work: WorkUid,
    pub candidate: CandidateRevision,
    pub candidate_digest: ArtifactManifestDigest,
    pub decision_id: DecisionId,
    pub decided_at_ms: u64,
    pub rationale: String,
}

impl ManualConfirmationRecord {
    pub fn projection(&self) -> AcceptanceProjection {
        AcceptanceProjection::UserAcceptedUnverified {
            decision: self.decision_id.clone(),
        }
    }
}

/// 记录原始确认及撤回的决定 ID，按 Work、候选修订和摘要读取当前确认。
#[derive(Debug, Default)]
pub struct ManualConfirmationLedger {
    records: Vec<ManualConfirmationRecord>,
    revoked: BTreeSet<DecisionId>,
}

impl ManualConfirmationLedger {
    pub fn confirm(
        &mut self,
        record: ManualConfirmationRecord,
    ) -> Result<AcceptanceProjection, CommitError> {
        if record.operator.trim().is_empty()
            || record.work.as_str().trim().is_empty()
            || record.candidate.as_str().trim().is_empty()
            || record.decision_id.as_str().trim().is_empty()
            || record.rationale.trim().is_empty()
            || record.decided_at_ms > MAX_SAFE_INTEGER
            || Digest::parse(record.candidate_digest.as_str()).is_err()
        {
            return Err(CommitError::InvalidChange(
                "manual confirmation fields are invalid".into(),
            ));
        }
        if self
            .records
            .iter()
            .any(|prior| prior.decision_id == record.decision_id)
        {
            return Err(CommitError::InvalidTransition(
                "manual confirmation decision ID is already in use".into(),
            ));
        }
        let projection = record.projection();
        self.records.push(record);
        Ok(projection)
    }

    pub fn revoke(&mut self, decision: &DecisionId) -> Result<(), CommitError> {
        if !self
            .records
            .iter()
            .any(|record| &record.decision_id == decision)
        {
            return Err(CommitError::InvalidTransition(
                "manual confirmation decision does not exist".into(),
            ));
        }
        self.revoked.insert(decision.clone());
        Ok(())
    }

    pub fn history_for<'a>(
        &'a self,
        work: &'a WorkUid,
        candidate: &'a CandidateRevision,
    ) -> impl DoubleEndedIterator<Item = &'a ManualConfirmationRecord> + 'a {
        self.records
            .iter()
            .filter(move |record| &record.work == work && &record.candidate == candidate)
    }

    pub fn projection_for(
        &self,
        work: &WorkUid,
        candidate: &CandidateRevision,
        digest: &ArtifactManifestDigest,
    ) -> Option<AcceptanceProjection> {
        self.history_for(work, candidate)
            .next_back()
            .filter(|record| &record.candidate_digest == digest)
            .filter(|record| !self.revoked.contains(&record.decision_id))
            .map(ManualConfirmationRecord::projection)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectionSurfaceView {
    pub api_status: &'static str,
    pub tui_badge: &'static str,
    pub counts_as_accepted: bool,
    pub counts_in_pass_pow_k: bool,
    pub export_label: &'static str,
}

impl From<&AcceptanceProjection> for ProjectionSurfaceView {
    fn from(projection: &AcceptanceProjection) -> Self {
        let (status, badge) = match projection {
            AcceptanceProjection::Accepted { .. } => ("accepted", "Accepted"),
            AcceptanceProjection::Rejected { .. } => ("rejected", "Rejected"),
            AcceptanceProjection::Unverified { .. } => ("unverified", "Unverified"),
            AcceptanceProjection::SpecTestConflict { .. } => {
                ("spec_test_conflict", "Spec/test conflict")
            }
            AcceptanceProjection::UserAcceptedUnverified { .. } => {
                ("user_accepted_unverified", "User accepted (unverified)")
            }
        };
        let accepted = matches!(projection, AcceptanceProjection::Accepted { .. });
        Self {
            api_status: status,
            tui_badge: badge,
            counts_as_accepted: accepted,
            counts_in_pass_pow_k: accepted,
            export_label: badge,
        }
    }
}
