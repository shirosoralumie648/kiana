use std::cell::Cell;
use std::collections::BTreeMap;

use kiana_ai::ToolCall;
use kiana_session::work_d0::intent::{GoalContract, IntentChange, IntentEdit, VersionedClause};
use kiana_session::work_d0::observation::Observation;
use kiana_session::work_d0::{
    ClauseId, ConfirmationRef, Digest, EvidenceRef, IntentRevision, ObservationId, WorkUid,
    canonical_json_string,
};
use kiana_session::work_d1::types::{PathScope, StepId};
use kiana_session::work_d2::invalidation::{
    CommittedEdit, CompiledViewId, DispatchEvidence, DispatchEvidenceError, IntentDependent,
    InvalidationError, PlanInputId, RestoredObservation, ReverseDeps, check_dispatch_evidence,
    invalidation_delta,
};
use kiana_session::work_d2::strategies::{
    ArchivePlaceholder, ArchiveStrategyError, DeterministicTraceAdmission, SchAction, SchDelta,
    SchError, SchReplayItem, SchSession, SchStamp, SchVisibilityChange, StrategyArchive,
    SummaryKind, ToolExchange, ToolResultPayload, TraceHook, TraceMode, TracePlugin, TraceProposal,
    TraceReview, apply_c1_masking, apply_c2_refold, apply_c3_delta, apply_c3_delta_json,
    refold_boundary, replay_bounded, restore_archived_observation,
};
use kiana_session::work_d2::{
    ContextEpoch, ContextStrategy, DependencyChange, EvidenceRevision, InvalidReason,
};
use tokio_util::sync::CancellationToken;

fn clause(value: &str) -> ClauseId {
    ClauseId::new(value).unwrap()
}

fn observation(value: &str) -> ObservationId {
    ObservationId::new(value).unwrap()
}

fn commit(work: &WorkUid, contract: &mut GoalContract, edit: IntentEdit) -> CommittedEdit {
    let change = IntentChange {
        expected: contract.revision(),
        confirmation: ConfirmationRef(format!("confirm-{}", contract.revision().0)),
        edit,
    };
    let revision = contract.apply_change(change.clone()).unwrap();
    CommittedEdit {
        work: work.clone(),
        change,
        revision,
    }
}

fn current(work: &WorkUid, id: &ObservationId) -> Observation {
    Observation {
        id: id.clone(),
        work: work.clone(),
        deps: Vec::new(),
        raw: EvidenceRef {
            id: id.as_str().to_owned(),
            work: work.clone(),
            sha256: Digest::from_bytes(b"fresh"),
            byte_len: 5,
            media_type: None,
        },
        archive: None,
        historical: false,
    }
}

#[test]
fn work_d2_invalidation_intent_edit_reverse_index_consistency_and_dispatch_gate() {
    let work = WorkUid("work".into());
    let foreign = WorkUid("foreign".into());
    let mut contract = GoalContract::default();
    let mut index = ReverseDeps::new(work.clone(), &contract, ContextEpoch(0));
    let a = clause("a");
    let b = clause("b");
    let untouched = clause("untouched");
    let stable_id = observation("stable");
    let removed_id = observation("removed");
    let plan = PlanInputId(StepId("step".into()));
    let view = CompiledViewId(Digest::from_bytes(b"view"));
    for id in [&a, &b, &untouched] {
        let add = commit(
            &work,
            &mut contract,
            IntentEdit::Add {
                clause: VersionedClause::Clause {
                    id: id.clone(),
                    text: "confirmed clause".into(),
                },
            },
        );
        assert!(invalidation_delta(&index, &add).is_empty());
        let changes = index.apply(&add).unwrap();
        let epoch = changes.recheck_dispatch.unwrap();
        assert_eq!(epoch.reason, InvalidReason::IntentEpochChanged);
        assert_eq!(epoch.epoch, index.intent_epoch());
    }
    assert_eq!(index.intent_epoch(), ContextEpoch(3));
    let scope = PathScope::from_paths(["src"]).unwrap();
    assert_eq!(
        index.check_dispatch_preconditions(&work, IntentRevision(2), &scope),
        Err(DispatchEvidenceError::UnprovenPreconditions)
    );
    assert_eq!(
        index.check_dispatch_preconditions(&work, IntentRevision(3), &PathScope::Unknown),
        Err(DispatchEvidenceError::UnprovenPreconditions)
    );
    assert!(
        index
            .check_dispatch_preconditions(&work, IntentRevision(3), &scope)
            .is_ok()
    );

    let removed = IntentDependent::Observation(removed_id.clone());
    let plan_dep = IntentDependent::PlanInput(plan.clone());
    let view_dep = IntentDependent::CompiledView(view.clone());
    let stable = IntentDependent::Observation(stable_id.clone());
    assert_eq!(
        index.link(&work, clause("uncommitted"), stable.clone()),
        Err(InvalidationError::UnknownClause)
    );
    assert_eq!(
        index.link(&foreign, a.clone(), stable.clone()),
        Err(InvalidationError::CrossWork)
    );
    for dependent in [&removed, &plan_dep, &view_dep] {
        for id in [&a, &b] {
            index.link(&work, id.clone(), dependent.clone()).unwrap();
            assert!(index.dependents(id).unwrap().contains(dependent));
            assert!(index.clauses(dependent).unwrap().contains(id));
        }
    }
    index
        .link(&work, untouched.clone(), stable.clone())
        .unwrap();

    let removed_observation = current(&work, &removed_id);
    let stable_observation = current(&work, &stable_id);
    let mut evidence = BTreeMap::from([
        (
            removed_id.clone(),
            DispatchEvidence::Current(&removed_observation),
        ),
        (
            stable_id.clone(),
            DispatchEvidence::Current(&stable_observation),
        ),
    ]);
    let both = [stable_id.clone(), removed_id.clone()];
    assert!(check_dispatch_evidence(&index, &both, &evidence).is_ok());

    let deletion = commit(
        &work,
        &mut contract,
        IntentEdit::Delete { target: a.clone() },
    );
    let mut cross_work = deletion.clone();
    cross_work.work = foreign.clone();
    assert!(invalidation_delta(&index, &cross_work).is_empty());
    assert_eq!(index.apply(&cross_work), Err(InvalidationError::CrossWork));
    assert_eq!(index.revision(), IntentRevision(3));

    let expected = vec![DependencyChange::Evict {
        observation: removed_id.clone(),
        reason: InvalidReason::IntentClauseDeleted,
    }];
    assert_eq!(invalidation_delta(&index, &deletion), expected);
    let changes = index.apply(&deletion).unwrap();
    assert_eq!(changes.observations, expected);
    assert_eq!(
        changes.invalidated_plan_inputs,
        BTreeMap::from([(plan, InvalidReason::IntentClauseDeleted)])
    );
    assert_eq!(
        changes.invalidated_views,
        BTreeMap::from([(view, InvalidReason::IntentClauseDeleted)])
    );
    assert!(index.dependents(&a).is_none());
    assert!(index.dependents(&b).is_none());
    for dependent in [&removed, &plan_dep, &view_dep] {
        assert!(index.clauses(dependent).is_none());
    }
    assert!(index.dependents(&untouched).unwrap().contains(&stable));
    assert!(index.clauses(&stable).unwrap().contains(&untouched));
    assert_eq!(
        index.link(&work, a, stable.clone()),
        Err(InvalidationError::RetiredClause)
    );
    assert_eq!(
        index.link(&work, b.clone(), removed),
        Err(InvalidationError::EvictedObservation)
    );
    assert_eq!(
        index.apply(&deletion),
        Err(InvalidationError::RevisionMismatch)
    );
    assert_eq!(
        check_dispatch_evidence(&index, &both, &evidence),
        Err(DispatchEvidenceError::StaleOrMissing {
            work: work.clone(),
            observation: removed_id
        })
    );

    let foreign_observation = current(&foreign, &stable_id);
    for unavailable in [
        DispatchEvidence::Unknown,
        DispatchEvidence::Evicted,
        DispatchEvidence::Current(&foreign_observation),
    ] {
        evidence.insert(stable_id.clone(), unavailable);
        assert!(matches!(
            check_dispatch_evidence(&index, &both[..1], &evidence),
            Err(DispatchEvidenceError::StaleOrMissing { .. })
        ));
    }
    evidence.remove(&stable_id);
    assert!(matches!(
        check_dispatch_evidence(&index, &both[..1], &evidence),
        Err(DispatchEvidenceError::StaleOrMissing { .. })
    ));
    evidence.insert(
        stable_id.clone(),
        DispatchEvidence::Current(&stable_observation),
    );
    assert!(check_dispatch_evidence(&index, &both[..1], &evidence).is_ok());

    index.link(&work, b.clone(), stable.clone()).unwrap();
    let tightened = commit(
        &work,
        &mut contract,
        IntentEdit::Replace {
            target: b.clone(),
            next: VersionedClause::MustNot {
                id: clause("new"),
                text: "never dispatch outside src".into(),
            },
        },
    );
    let changes = index.apply(&tightened).unwrap();
    assert_eq!(
        changes.observations,
        vec![DependencyChange::Evict {
            observation: stable_id,
            reason: InvalidReason::IntentClauseReplaced,
        }]
    );
    assert_eq!(changes.recheck_dispatch.unwrap().epoch, ContextEpoch(4));
    assert!(index.clauses(&stable).is_none());
    assert!(index.dependents(&b).is_none());
    assert!(index.dependents(&untouched).is_none());
}

fn exchange(work: &WorkUid, step: usize, payload: &[u8]) -> ToolExchange {
    let call_id = format!("call-{step}");
    ToolExchange {
        work: work.clone(),
        call: ToolCall {
            id: call_id.clone(),
            name: "read".into(),
            ..ToolCall::default()
        },
        tool_call_id: call_id,
        observation_id: observation(&format!("observation-{step}")),
        result: ToolResultPayload::Original(payload.to_vec()),
    }
}

fn placeholder(exchange: &ToolExchange) -> &ArchivePlaceholder {
    match &exchange.result {
        ToolResultPayload::Archived(placeholder) => placeholder,
        ToolResultPayload::Original(_) => panic!("expected an archive placeholder"),
    }
}

#[test]
fn work_d2_historical_restore_is_addressable_but_cannot_satisfy_current_fact_gate() {
    let work = WorkUid("work".into());
    let foreign = WorkUid("foreign".into());
    let mut archive = StrategyArchive::new(work.clone());
    let bytes = b"exact\x00\xff";
    let pair = exchange(&work, 0, bytes);
    let id = pair.observation_id.clone();
    let projected = apply_c1_masking(&mut archive, &[pair], 0).unwrap();
    let restored = restore_archived_observation(&archive, &work, &id, 2, |_| Some(2)).unwrap();
    assert_eq!(restored.work(), &work);
    assert_eq!(restored.observation_id(), &id);
    assert_eq!(restored.bytes(), bytes);
    assert_eq!(restored.tokens(), 2);
    assert!(restored.is_historical());
    assert_eq!(
        restored.archive_id(),
        &placeholder(&projected[0]).archive_id
    );
    assert!(matches!(
        restore_archived_observation(&archive, &foreign, &id, 2, |_| Some(2)),
        Err(ArchiveStrategyError::CrossWork)
    ));
    assert!(matches!(
        restore_archived_observation(&archive, &work, &observation("missing"), 2, |_| Some(2)),
        Err(ArchiveStrategyError::MissingObservation(_))
    ));
    for (limit, count) in [(1, Some(2)), (2, None)] {
        assert!(matches!(
            restore_archived_observation(&archive, &work, &id, limit, |_| count),
            Err(ArchiveStrategyError::RestoreBudget)
        ));
    }

    let index = ReverseDeps::new(work.clone(), &GoalContract::default(), ContextEpoch(0));
    let mut evidence = BTreeMap::from([(id.clone(), DispatchEvidence::Historical(&restored))]);
    assert!(matches!(
        check_dispatch_evidence(&index, std::slice::from_ref(&id), &evidence),
        Err(DispatchEvidenceError::StaleOrMissing { .. })
    ));
    let mut historical = current(&work, &id);
    historical.historical = true;
    evidence.insert(id.clone(), DispatchEvidence::Current(&historical));
    assert!(matches!(
        check_dispatch_evidence(&index, std::slice::from_ref(&id), &evidence),
        Err(DispatchEvidenceError::StaleOrMissing { .. })
    ));
    let fresh_id = observation("fresh");
    let fresh = current(&work, &fresh_id);
    evidence.insert(fresh_id.clone(), DispatchEvidence::Current(&fresh));
    assert!(check_dispatch_evidence(&index, &[fresh_id], &evidence).is_ok());
}

#[test]
fn work_d2_c1_masking_preserves_call_result_pairing_and_c2_refold_boundary_golden_2_3_5_6_9() {
    let work = WorkUid("work".into());
    let mut archive = StrategyArchive::new(work.clone());
    let exchanges: Vec<_> = (0..9)
        .map(|step| exchange(&work, step, if step < 2 { b"same" } else { b"other" }))
        .collect();
    let masked = apply_c1_masking(&mut archive, &exchanges, 3).unwrap();
    assert_eq!(masked.len(), exchanges.len());
    for (after, before) in masked.iter().zip(&exchanges) {
        assert_eq!(after.call, before.call);
        assert_eq!(after.tool_call_id, before.call.id);
        assert_eq!(after.observation_id, before.observation_id);
    }
    assert_eq!(masked[6..], exchanges[6..]);
    assert_eq!(
        placeholder(&masked[0]).summary_kind,
        SummaryKind::MaskedToolResult
    );
    assert_eq!(placeholder(&masked[0]).digest, Digest::from_bytes(b"same"));
    assert_eq!(
        placeholder(&masked[0]).archive_id,
        placeholder(&masked[1]).archive_id
    );
    assert_ne!(
        placeholder(&masked[1]).archive_id,
        placeholder(&masked[2]).archive_id
    );
    assert_eq!(apply_c1_masking(&mut archive, &masked, 3).unwrap(), masked);
    let alias =
        restore_archived_observation(&archive, &work, &exchanges[1].observation_id, 1, |_| {
            Some(1)
        })
        .unwrap();
    assert_eq!(alias.observation_id(), &exchanges[1].observation_id);
    assert_eq!(alias.bytes(), b"same");

    let mut mismatched = exchanges[0].clone();
    mismatched.tool_call_id = "wrong".into();
    assert!(matches!(
        apply_c1_masking(&mut archive, &[mismatched], 0),
        Err(ArchiveStrategyError::InvalidPair)
    ));

    for (steps, boundary) in [(2, 0), (3, 0), (5, 0), (6, 3), (7, 3), (8, 3), (9, 6)] {
        assert_eq!(refold_boundary(steps as u64), boundary as u64);
        let stale = &exchanges[steps - 1].observation_id;
        let refolded = apply_c2_refold(
            &mut archive,
            &exchanges[..steps],
            std::slice::from_ref(stale),
        )
        .unwrap();
        assert_eq!(refolded.boundary, boundary as u64);
        assert!(refolded.stale.contains(stale));
        assert_eq!(refolded.exchanges[boundary..], exchanges[boundary..steps]);
        for (projected, original) in refolded.exchanges[..boundary].iter().zip(&masked) {
            let archived = placeholder(projected);
            assert_eq!(archived.archive_id, placeholder(original).archive_id);
            assert_eq!(archived.summary_kind, SummaryKind::RefoldedObservation);
        }
    }
    let oldest_recent = &exchanges[3].observation_id;
    assert!(
        apply_c2_refold(
            &mut archive,
            &exchanges[..6],
            std::slice::from_ref(oldest_recent)
        )
        .is_ok()
    );
    assert!(matches!(
        apply_c2_refold(
            &mut archive,
            &exchanges[..6],
            std::slice::from_ref(&exchanges[2].observation_id)
        ),
        Err(ArchiveStrategyError::InvalidStale(_))
    ));
    assert!(matches!(
        apply_c2_refold(
            &mut archive,
            &exchanges[..6],
            &[oldest_recent.clone(), oldest_recent.clone()]
        ),
        Err(ArchiveStrategyError::InvalidStale(_))
    ));
}

struct TraceProbe {
    calls: Cell<u32>,
    tokens: Cell<u64>,
    review_cost: u64,
    proposal: ObservationId,
}

#[async_trait::async_trait(?Send)]
impl TracePlugin for TraceProbe {
    async fn review(
        &self,
        candidates: &[&RestoredObservation],
        _token_budget: u64,
        _cancel: &CancellationToken,
    ) -> Option<TraceReview> {
        self.calls.set(self.calls.get() + 1);
        self.tokens.set(self.tokens.get() + self.review_cost);
        assert_eq!(candidates.len(), 1);
        Some(TraceReview {
            proposals: vec![TraceProposal {
                observation_id: self.proposal.clone(),
                rationale: "review the archived observation".into(),
            }],
            tokens: self.review_cost,
        })
    }
}

#[tokio::test]
async fn work_d2_c3_sch_blocks_illegal_or_cross_work_delta_degrades_to_c1_preserving_pending_and_trace_zero_calls()
 {
    let work = WorkUid("work".into());
    let pending = observation("z-pending");
    let second_pending = observation("z-second-pending");
    let safety = observation("y-safety");
    let ordinary = observation("a-ordinary");
    let stamp = SchStamp {
        work: work.clone(),
        intent_revision: IntentRevision(1),
        evidence_revision: EvidenceRevision(1),
    };
    let mut session = SchSession::new(
        stamp.clone(),
        [
            SchReplayItem {
                observation_id: ordinary.clone(),
                pending: false,
                safety_critical: false,
            },
            SchReplayItem {
                observation_id: pending.clone(),
                pending: true,
                safety_critical: false,
            },
            SchReplayItem {
                observation_id: safety.clone(),
                pending: false,
                safety_critical: true,
            },
            SchReplayItem {
                observation_id: second_pending.clone(),
                pending: true,
                safety_critical: false,
            },
        ],
        3,
        5,
    )
    .unwrap();
    let action = SchAction {
        stamp: stamp.clone(),
        step: StepId("step".into()),
    };
    let delta = SchDelta {
        stamp: stamp.clone(),
        visibility: vec![SchVisibilityChange::Ack(pending.clone())],
    };
    let json = canonical_json_string(&serde_json::to_value(&delta).unwrap());
    assert_eq!(
        apply_c3_delta_json(&mut session, &json, vec![action.clone()]).unwrap(),
        vec![action.clone()]
    );
    assert!(!session.is_visible(&pending));
    assert_eq!(session.pending().next().unwrap().observation_id, pending);
    let next = SchStamp {
        evidence_revision: EvidenceRevision(2),
        ..stamp.clone()
    };
    let replayed = session.advance_revision(next.clone()).unwrap();
    assert_eq!(replayed, replay_bounded(&session));
    assert_eq!(
        replayed
            .iter()
            .map(|item| &item.observation_id)
            .collect::<Vec<_>>(),
        vec![&pending, &second_pending, &safety]
    );
    assert!(session.is_visible(&pending));

    let next_action = SchAction {
        stamp: next.clone(),
        ..action.clone()
    };
    assert_eq!(
        apply_c3_delta(&mut session, &delta, vec![next_action.clone()]),
        Err(SchError::RevisionMismatch)
    );
    let foreign_delta = SchDelta {
        stamp: SchStamp {
            work: WorkUid("foreign".into()),
            ..next.clone()
        },
        ..delta.clone()
    };
    assert_eq!(
        apply_c3_delta(&mut session, &foreign_delta, vec![next_action.clone()]),
        Err(SchError::CrossWork)
    );
    let unknown = observation("unknown");
    let illegal = SchDelta {
        stamp: next.clone(),
        visibility: vec![
            SchVisibilityChange::Ack(pending.clone()),
            SchVisibilityChange::Ack(unknown.clone()),
        ],
    };
    assert_eq!(
        apply_c3_delta(&mut session, &illegal, vec![next_action.clone()]),
        Err(SchError::UnknownObservation(unknown))
    );
    assert!(session.is_visible(&pending));
    let current = SchDelta {
        stamp: next,
        ..delta
    };
    assert_eq!(
        apply_c3_delta(&mut session, &current, vec![action]),
        Err(SchError::RevisionMismatch)
    );
    assert!(session.is_visible(&pending));
    assert_eq!(session.strategy(), ContextStrategy::C3Sch);
    assert!(apply_c3_delta(&mut session, &current, vec![next_action.clone()]).is_ok());
    assert!(!session.is_visible(&pending));
    assert_eq!(
        apply_c3_delta_json(&mut session, "{", vec![next_action.clone()]),
        Err(SchError::Malformed)
    );
    assert_eq!(session.violations(), 5);
    assert_eq!(session.strategy(), ContextStrategy::C1Masking);
    assert_eq!(
        session
            .pending()
            .map(|item| &item.observation_id)
            .collect::<Vec<_>>(),
        vec![&pending, &second_pending]
    );
    assert!(session.is_visible(&pending));
    assert_eq!(
        apply_c3_delta(&mut session, &current, vec![next_action]),
        Err(SchError::Degraded)
    );

    let mut archive = StrategyArchive::new(work.clone());
    let pair = exchange(&work, 0, b"candidate");
    let id = pair.observation_id.clone();
    apply_c1_masking(&mut archive, &[pair], 0).unwrap();
    let candidates = [restore_archived_observation(&archive, &work, &id, 1, |_| Some(1)).unwrap()];
    let admission = || DeterministicTraceAdmission::new(&work, &candidates, 1);
    let plugin = TraceProbe {
        calls: Cell::new(0),
        tokens: Cell::new(0),
        review_cost: 2,
        proposal: id,
    };
    let cancel = CancellationToken::new();
    let disabled = TraceHook::default();
    assert_eq!(disabled.mode, TraceMode::Disabled);
    let result = disabled.review(admission(), Some(&plugin), &cancel).await;
    assert_eq!(result.admission.candidates(), &[&candidates[0]]);
    assert_eq!(result.review, None);
    assert_eq!((plugin.calls.get(), plugin.tokens.get()), (0, 0));

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let enabled = TraceHook {
        mode: TraceMode::Plugin { token_budget: 2 },
    };
    let result = enabled.review(admission(), Some(&plugin), &cancelled).await;
    assert_eq!(result.admission.candidates(), &[&candidates[0]]);
    assert_eq!(result.review, None);
    assert_eq!(plugin.calls.get(), 0);
    let insufficient = TraceHook {
        mode: TraceMode::Plugin { token_budget: 1 },
    };
    let result = insufficient
        .review(admission(), Some(&plugin), &cancel)
        .await;
    assert_eq!(result.admission.candidates(), &[&candidates[0]]);
    assert_eq!(result.review, None);
    let result = enabled.review(admission(), Some(&plugin), &cancel).await;
    assert_eq!(result.admission.candidates(), &[&candidates[0]]);
    assert_eq!(result.review.unwrap().tokens, 2);
}
