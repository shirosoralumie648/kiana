use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use super::batch::build_batch;
use super::{
    ClaimOutcome, ConsolidationOperation, ConsolidationPlan, DAY_MS, ExtractionState,
    FileExtractionStore, SessionCandidate, SessionProgress, SkipReason, StateCommit,
    is_after_watermark, plan_extraction,
};
use crate::config::ExtractionConfig;
use crate::entry::{MemoryEntryDraft, MemoryType};
use crate::store::{ManifestEntry, WriteOperation};

fn candidate(id: &str, ms: u64, subagent: bool) -> SessionCandidate {
    SessionCandidate {
        session_id: id.into(),
        path: PathBuf::from(format!("/tmp/{id}.jsonl")),
        modified_at: UNIX_EPOCH + Duration::from_millis(ms),
        modified_ms: ms,
        is_subagent: subagent,
    }
}

#[test]
fn plan_filters_current_subagent_and_too_new() {
    let config = ExtractionConfig::default();
    let state = ExtractionState::default();
    let plan = plan_extraction(
        vec![
            candidate("current", 10_000_000, false),
            candidate("sub", 10_000_000, true),
            candidate("fresh", 40_000_000, false),
            candidate("ok", 10_000_000, false),
        ],
        &state,
        40_000_000,
        Some("current"),
        &config,
    );
    assert_eq!(plan.selected.len(), 1);
    assert_eq!(plan.selected[0].session_id, "ok");
    assert!(
        plan.skipped
            .iter()
            .any(|s| s.session_id == "current" && s.reason == SkipReason::CurrentSession)
    );
    assert!(
        plan.skipped
            .iter()
            .any(|s| s.session_id == "sub" && s.reason == SkipReason::Subagent)
    );
    assert!(
        plan.skipped
            .iter()
            .any(|s| s.session_id == "fresh" && s.reason == SkipReason::TooNew)
    );
}

#[test]
fn watermark_uses_session_tiebreak() {
    let mut state = ExtractionState {
        watermark_ms: 100,
        watermark_session: Some("b".into()),
        ..Default::default()
    };
    assert!(!is_after_watermark(&state, &candidate("a", 100, false)));
    assert!(is_after_watermark(&state, &candidate("c", 100, false)));
    state.watermark_session = None;
    assert!(is_after_watermark(&state, &candidate("a", 100, false)));
}

#[test]
fn new_sessions_get_the_run_slot_before_an_old_retry() {
    let config = ExtractionConfig {
        min_session_age_ms: 0,
        max_sessions_per_run: 1,
        ..ExtractionConfig::default()
    };
    let mut state = ExtractionState::default();
    state.session_progress.insert(
        "bad".into(),
        SessionProgress::Failed {
            modified_ms: 100,
            day: 0,
            attempts: 1,
            previous_success_ms: None,
        },
    );
    let plan = plan_extraction(
        vec![candidate("bad", 100, false), candidate("new", 200, false)],
        &state,
        DAY_MS + 1_000,
        None,
        &config,
    );
    assert_eq!(plan.selected[0].session_id, "new");
    assert_eq!(plan.skipped[0].reason, SkipReason::RunLimit);
}

#[test]
fn failed_revision_preserves_the_previously_processed_version() {
    let config = ExtractionConfig {
        min_session_age_ms: 0,
        ..ExtractionConfig::default()
    };
    let mut state = ExtractionState::default();
    state.session_progress.insert(
        "s".into(),
        SessionProgress::Failed {
            modified_ms: 200,
            day: 0,
            attempts: 1,
            previous_success_ms: Some(100),
        },
    );
    let earlier = plan_extraction(
        vec![candidate("s", 100, false)],
        &state,
        1_000,
        None,
        &config,
    );
    assert!(earlier.selected.is_empty());
    assert_eq!(earlier.skipped[0].reason, SkipReason::BeforeWatermark);
    let changed = plan_extraction(
        vec![candidate("s", 300, false)],
        &state,
        1_000,
        None,
        &config,
    );
    assert_eq!(changed.selected[0].modified_ms, 300);
}

#[test]
fn commit_keeps_the_existing_session_tiebreak_when_none_is_provided() {
    let dir = tempfile::tempdir().unwrap();
    let store = FileExtractionStore::new(
        dir.path().join("state.json"),
        dir.path().join("state.lock"),
        Duration::from_millis(200),
    );
    let ClaimOutcome::Claimed { revision, .. } = store.claim_at(1, "owner", 1_000).unwrap() else {
        panic!("first claim");
    };
    store
        .commit(
            "owner",
            revision,
            2,
            StateCommit {
                watermark_ms: 100,
                watermark_session: Some("b".into()),
                ..StateCommit::default()
            },
        )
        .unwrap();
    let ClaimOutcome::Claimed { revision, .. } = store.claim_at(3, "owner", 1_000).unwrap() else {
        panic!("second claim");
    };
    let state = store
        .commit(
            "owner",
            revision,
            4,
            StateCommit {
                watermark_ms: 100,
                watermark_session: None,
                ..StateCommit::default()
            },
        )
        .unwrap();
    assert_eq!(state.watermark_ms, 100);
    assert_eq!(state.watermark_session.as_deref(), Some("b"));
}

#[test]
fn same_batch_source_key_collision_targets_the_new_unique_id() {
    let existing = vec![ManifestEntry {
        layer: crate::sync_layers::MemoryLayer::ProjectShared,
        id: "deploy-freeze".into(),
        name: "Unrelated".into(),
        description: String::new(),
        mtype: None,
        revision: 1,
        derived_from: Vec::new(),
        source_key: None,
        path: PathBuf::new(),
        relative_path: String::new(),
        mtime: UNIX_EPOCH,
        mtime_ms: 0,
        age_days: 0,
        preference_scope: None,
        aliases: Vec::new(),
        superseded_by: None,
        expires_at_ms: u64::MAX,
    }];
    let draft = |name: &str| MemoryEntryDraft {
        name: name.into(),
        description: "d".into(),
        mtype: MemoryType::User,
        body: "b".into(),
        derived_from: Vec::new(),
        source_key: Some("session:0-1".into()),
    };
    let plan = ConsolidationPlan {
        operations: vec![
            ConsolidationOperation::Upsert(draft("Deploy freeze")),
            ConsolidationOperation::Upsert(draft("Deploy freeze two")),
        ],
        synopsis: String::new(),
        carried_forward: 0,
    };
    let (batch, _) = build_batch(&existing, &plan, &[]);
    assert!(matches!(batch.operations[0], WriteOperation::Add(_)));
    match &batch.operations[1] {
        WriteOperation::Replace { id, .. } => assert_eq!(
            id, "deploy-freeze-2",
            "the second operation must not target the unrelated existing entry"
        ),
        other => panic!("unexpected operation: {other:?}"),
    }
}

#[test]
fn stale_lease_is_taken_over() {
    let dir = tempfile::tempdir().unwrap();
    let state = FileExtractionStore::new(
        dir.path().join("state.json"),
        dir.path().join("state.lock"),
        Duration::from_millis(200),
    );
    let first = state.claim_at(1_000, "a", 5_000).unwrap();
    assert!(matches!(first, ClaimOutcome::Claimed { .. }));
    let busy = state.claim_at(2_000, "b", 5_000).unwrap();
    assert!(matches!(busy, ClaimOutcome::Busy { .. }));
    let takeover = state.claim_at(7_000, "b", 5_000).unwrap();
    assert!(matches!(
        takeover,
        ClaimOutcome::Claimed {
            stale_takeover: true,
            ..
        }
    ));
}
