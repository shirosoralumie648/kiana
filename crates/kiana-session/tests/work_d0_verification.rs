use kiana_session::subagent::result::ReceiptStatus;
use kiana_session::subagent::work::{RunId, WorkTerminal};
use kiana_session::work_d0::types::{
    CandidateRevision, ClauseId, Digest, EvidenceRef, IntentRevision, WorkUid,
};
use kiana_session::work_d0::verification::{
    ConflictEvidence, LifecycleProjection, ReceiptProjection, RunTerminalProjection,
    VERIFICATION_SCHEMA_VERSION, VerdictGuardError, VerdictProjection, VerificationGap,
    VerificationOutcome, VerificationRecord, WriteAuthoritySource, encode_verification_record,
    evaluate_acceptance_transition,
};

const WORK: &str = "work-42";
const CANDIDATE: &str = "candidate-7";
const INTENT: IntentRevision = IntentRevision(3);

fn evidence(id: &str, bytes: &[u8], media_type: Option<&str>) -> EvidenceRef {
    EvidenceRef {
        id: id.into(),
        work: WorkUid::new(WORK).unwrap(),
        sha256: Digest::from_bytes(bytes),
        byte_len: bytes.len() as u64,
        media_type: media_type.map(String::from),
    }
}

fn passed() -> VerificationOutcome {
    VerificationOutcome::Passed {
        evidence: evidence("evidence-pass", b"pass", Some("text/plain")),
    }
}

fn failed() -> VerificationOutcome {
    VerificationOutcome::Failed {
        evidence: evidence("evidence-fail", b"fail", None),
    }
}

fn unverifiable() -> VerificationOutcome {
    VerificationOutcome::Unverifiable {
        gap: VerificationGap {
            code: "check_unavailable".into(),
            detail: "Required check \"smoke\" was unavailable.\n原因：环境缺失".into(),
            missing_checks: vec!["smoke".into(), "integration".into()],
        },
    }
}

fn conflict() -> ConflictEvidence {
    ConflictEvidence {
        clause_id: ClauseId::new("stable-order").unwrap(),
        test_id: "result_order".into(),
        intent_revision: INTENT,
        expected_behavior: "Preserve input order".into(),
        observed_behavior: "The test requires sorted output".into(),
        repro_evidence: evidence("evidence-repro", b"conflict", None),
    }
}

fn record(outcome: VerificationOutcome) -> VerificationRecord {
    VerificationRecord {
        schema_version: VERIFICATION_SCHEMA_VERSION,
        work: WorkUid::new(WORK).unwrap(),
        candidate: CandidateRevision::new(CANDIDATE).unwrap(),
        intent: INTENT,
        outcome,
    }
}

fn evaluate(
    record: &VerificationRecord,
    authority: WriteAuthoritySource,
) -> Result<LifecycleProjection, VerdictGuardError> {
    evaluate_acceptance_transition(
        &WorkUid::new(WORK).unwrap(),
        &CandidateRevision::new(CANDIDATE).unwrap(),
        INTENT,
        record,
        authority,
    )
}

#[test]
fn work_d0_verdict_four_outcomes_match_wire_golden_fixtures() {
    let cases = [
        (
            passed(),
            include_str!("fixtures/work_d0_verdict/passed.json"),
        ),
        (
            failed(),
            include_str!("fixtures/work_d0_verdict/failed.json"),
        ),
        (
            unverifiable(),
            include_str!("fixtures/work_d0_verdict/unverifiable.json"),
        ),
        (
            VerificationOutcome::SpecTestConflict {
                conflict: conflict(),
            },
            include_str!("fixtures/work_d0_verdict/spec_test_conflict.json"),
        ),
    ];
    for (outcome, fixture) in cases {
        let record = record(outcome);
        assert_eq!(encode_verification_record(&record).unwrap(), fixture);

        let value = kiana_json::parse(fixture).unwrap();
        let decoded: VerificationRecord = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, record);
        assert_eq!(encode_verification_record(&decoded).unwrap(), fixture);
    }
}

#[test]
fn work_d0_verdict_rejects_missing_evidence_stale_candidate_and_conflict_from_accepted() {
    let independent =
        |record: &VerificationRecord| evaluate(record, WriteAuthoritySource::IndependentVerifier);
    let valid = record(passed());
    assert_eq!(independent(&valid), Ok(LifecycleProjection::Accepted));
    assert!(serde_json::from_str::<VerificationOutcome>(r#"{"kind":"passed"}"#).is_err());

    let valid_evidence = evidence("evidence-pass", b"pass", Some("text/plain"));
    let invalid_evidence = [
        EvidenceRef {
            id: " ".into(),
            ..valid_evidence.clone()
        },
        EvidenceRef {
            sha256: Digest("invalid".into()),
            ..valid_evidence.clone()
        },
        EvidenceRef {
            work: WorkUid::new("another-work").unwrap(),
            ..valid_evidence.clone()
        },
        EvidenceRef {
            byte_len: 0,
            ..valid_evidence
        },
    ];
    for evidence in invalid_evidence {
        assert_eq!(
            independent(&record(VerificationOutcome::Passed { evidence })),
            Err(VerdictGuardError::MissingOrInvalidEvidence)
        );
    }

    let stale_or_mismatched = [
        (
            VerificationRecord {
                candidate: CandidateRevision::new("candidate-6").unwrap(),
                ..valid.clone()
            },
            VerdictGuardError::StaleCandidateRevision,
        ),
        (
            VerificationRecord {
                intent: IntentRevision(2),
                ..valid.clone()
            },
            VerdictGuardError::StaleIntentRevision,
        ),
        (
            VerificationRecord {
                work: WorkUid::new("another-work").unwrap(),
                ..valid.clone()
            },
            VerdictGuardError::WorkMismatch,
        ),
        (
            VerificationRecord {
                schema_version: 0,
                ..valid
            },
            VerdictGuardError::UnsupportedSchema(0),
        ),
    ];
    for (record, error) in stale_or_mismatched {
        assert_eq!(independent(&record), Err(error));
    }

    assert_eq!(
        independent(&record(failed())),
        Ok(LifecycleProjection::Rejected)
    );
    assert_eq!(
        independent(&record(unverifiable())),
        Err(VerdictGuardError::Unverifiable)
    );
    assert_eq!(
        independent(&record(VerificationOutcome::SpecTestConflict {
            conflict: conflict(),
        })),
        Ok(LifecycleProjection::ConflictEscalated)
    );
    assert_eq!(
        independent(&record(VerificationOutcome::SpecTestConflict {
            conflict: ConflictEvidence {
                intent_revision: IntentRevision(2),
                ..conflict()
            },
        })),
        Err(VerdictGuardError::StaleIntentRevision)
    );
    let mut missing_repro = conflict();
    missing_repro.repro_evidence.byte_len = 0;
    assert_eq!(
        independent(&record(VerificationOutcome::SpecTestConflict {
            conflict: missing_repro,
        })),
        Err(VerdictGuardError::MissingOrInvalidEvidence)
    );
}

#[test]
fn work_d0_verdict_write_authority_blocks_summary_model_claim_and_run_completion() {
    let passed = record(passed());
    for source in [
        WriteAuthoritySource::ModelSelfClaim,
        WriteAuthoritySource::SummaryOrRetrieval,
        WriteAuthoritySource::RunCompletion,
    ] {
        assert_eq!(
            evaluate(&passed, source),
            Err(VerdictGuardError::UnauthorizedWriter)
        );
    }

    let decision_id = "decision-42".to_string();
    let force = WriteAuthoritySource::UserForceAccept {
        decision_id: decision_id.clone(),
    };
    for record in [passed, record(failed()), record(unverifiable())] {
        assert_eq!(
            evaluate(&record, force.clone()),
            Ok(LifecycleProjection::UserAcceptedUnverified {
                decision_id: decision_id.clone(),
            })
        );
    }
    assert_eq!(
        evaluate(
            &record(VerificationOutcome::SpecTestConflict {
                conflict: conflict(),
            }),
            force.clone(),
        ),
        Err(VerdictGuardError::SpecTestConflict)
    );
    let mut stale = record(unverifiable());
    stale.intent = IntentRevision(2);
    assert_eq!(
        evaluate(&stale, force),
        Err(VerdictGuardError::StaleIntentRevision)
    );
    assert_eq!(
        evaluate(
            &record(unverifiable()),
            WriteAuthoritySource::UserForceAccept {
                decision_id: " ".into(),
            },
        ),
        Err(VerdictGuardError::MissingUserDecision)
    );
}

#[test]
fn work_d0_verdict_four_projections_remain_independent() {
    let run_terminal = RunTerminalProjection {
        run_id: RunId::new("run-1"),
        terminal: WorkTerminal::Success { output: None },
    };
    let receipt = ReceiptProjection {
        run_id: run_terminal.run_id.clone(),
        tool_call_id: "call-1".into(),
        status: ReceiptStatus::Succeeded,
    };
    let verdict = VerdictProjection {
        record: record(failed()),
    };
    let lifecycle = evaluate(&verdict.record, WriteAuthoritySource::IndependentVerifier);

    assert!(matches!(
        run_terminal.terminal,
        WorkTerminal::Success { .. }
    ));
    assert_eq!(receipt.status, ReceiptStatus::Succeeded);
    assert!(matches!(
        verdict.record.outcome,
        VerificationOutcome::Failed { .. }
    ));
    assert_eq!(lifecycle, Ok(LifecycleProjection::Rejected));

    let unresolved = VerdictProjection {
        record: record(unverifiable()),
    };
    assert!(matches!(
        unresolved.record.outcome,
        VerificationOutcome::Unverifiable { .. }
    ));
    assert_eq!(
        evaluate(
            &unresolved.record,
            WriteAuthoritySource::IndependentVerifier
        ),
        Err(VerdictGuardError::Unverifiable)
    );
}

#[test]
fn work_d0_verdict_wire_preserves_safe_integers_and_rejects_rounding() {
    let max_safe = (1 << 53) - 1;
    let mut valid_conflict = conflict();
    valid_conflict.intent_revision = IntentRevision(max_safe);
    valid_conflict.repro_evidence.byte_len = max_safe;
    let mut valid_record = record(VerificationOutcome::SpecTestConflict {
        conflict: valid_conflict.clone(),
    });
    valid_record.intent = IntentRevision(max_safe);
    let encoded = encode_verification_record(&valid_record).unwrap();
    let decoded: VerificationRecord =
        serde_json::from_value(kiana_json::parse(&encoded).unwrap()).unwrap();
    assert_eq!(decoded, valid_record);

    let unsafe_intent = VerificationRecord {
        intent: IntentRevision(max_safe + 1),
        ..valid_record.clone()
    };
    assert!(encode_verification_record(&unsafe_intent).is_err());

    let mut unsafe_evidence = valid_conflict.clone();
    unsafe_evidence.repro_evidence.byte_len = u64::MAX;
    let unsafe_conflict = ConflictEvidence {
        intent_revision: IntentRevision(u64::MAX),
        ..valid_conflict
    };
    for conflict in [unsafe_conflict, unsafe_evidence] {
        let invalid = VerificationRecord {
            outcome: VerificationOutcome::SpecTestConflict { conflict },
            ..valid_record.clone()
        };
        assert!(encode_verification_record(&invalid).is_err());
    }
}
