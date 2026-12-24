use crate::common;

use kiana_config::settings::Settings;
use kiana_memory::{MemoryConfig, MemoryScope, MemoryStore, ScopePaths};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::memory_wiring::MemoryWiringOptions;
use kiana_session::work_d0::control::WorkControlChange;
use kiana_session::work_d0::ledger::{DurableWorkLedgerV3, LedgerChange, LedgerRequest};
use kiana_session::work_d0::{CommitError, ConversationId, WorkRevision, WorkUid};
use kiana_session_core::work_protocol::commands::WorkCommand;
use kiana_session_core::work_protocol::partitions::{MemoryCandidate, MemoryCandidateState};
use serde_json::json;

#[tokio::test]
async fn confirmed_promotion_writes_redacted_memory_and_rejects_untrusted_candidates() {
    common::run(async {
        let state = tempfile::tempdir().unwrap();
        let paths = ScopePaths::at_root(MemoryScope::Project, state.path().join("memory"));
        let mut settings = Settings::default();
        settings
            .extra
            .insert("permissions".into(), json!({"mode":"bypass"}));
        settings.extra.insert(
            "memory".into(),
            json!({"enabled": true, "redactSecrets": false}),
        );
        let harness = common::create_harness(common::HarnessOptions {
            settings: Some(settings),
            memory: Some(MemoryWiringOptions {
                enabled: true,
                root: Some(paths.root.clone()),
                ..Default::default()
            }),
            continuity: Some(ContinuityOptions::new(state.path())),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.settings_manager().set_project_trusted(true);
        let owner = ConversationId(session.session_id());
        let uid = WorkUid("candidate-work".into());
        let ledger =
            DurableWorkLedgerV3::new(session.durable_work_store().unwrap().root(), &owner.0);
        let request = |revision| LedgerRequest {
            work_uid: uid.clone(),
            caller: owner.clone(),
            expected: WorkRevision(revision),
        };
        ledger
            .commit_async(
                WorkRevision::ZERO,
                LedgerChange::CreateWork {
                    request: request(0),
                    owner: owner.clone(),
                    detached: false,
                },
            )
            .await
            .unwrap();
        let secret = "sk-proj-0123456789abcdefghijklmnopqrstuvwxyz";
        for (revision, id, trust_label) in [
            (1, "trusted", "trusted_user"),
            (2, "untrusted", "untrusted_external"),
        ] {
            ledger
                .commit_async(
                    WorkRevision(revision),
                    LedgerChange::ProposeMemoryCandidate {
                        request: request(revision),
                        candidate: MemoryCandidate {
                            candidate_id: id.into(),
                            state: MemoryCandidateState::Proposed.into(),
                            source_refs: vec!["source-ref-1".into()],
                            trust_label: trust_label.into(),
                            summary_ref: format!("Release guide contains API_KEY={secret}"),
                        },
                    },
                )
                .await
                .unwrap();
        }
        let engine = session.work_engine();
        let observed = engine.status_uid(&uid).await.unwrap();
        let promote = |id, confirm| WorkControlChange {
            command: WorkCommand::MemoryCandidatePromote,
            payload: json!({"candidate_id": id, "confirm": confirm}),
            actor: "fixture".into(),
            at_ms: 1,
            command_id: "promote".into(),
            submission: None,
        };
        let store = MemoryStore::open(paths, MemoryConfig::default()).unwrap();
        assert!(
            engine
                .apply_control_record(&observed, promote("trusted", false))
                .await
                .is_err()
        );
        assert!(
            engine
                .apply_control_record(&observed, promote("untrusted", true))
                .await
                .is_err()
        );
        session.settings_manager().set_project_trusted(false);
        assert!(
            engine
                .apply_control_record(&observed, promote("trusted", true))
                .await
                .is_err()
        );
        assert!(store.list_entries().unwrap().is_empty());
        session.settings_manager().set_project_trusted(true);
        let promoted = engine
            .apply_control_record(&observed, promote("trusted", true))
            .await
            .unwrap();
        assert_eq!(
            promoted.current.unwrap().control.candidates["trusted"].state,
            MemoryCandidateState::Promoted.into()
        );
        assert!(matches!(
            engine
                .apply_control_record(&observed, promote("untrusted", true))
                .await,
            Err(CommitError::RevisionConflict { .. })
        ));
        let entries = store.list_entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].body.contains("Release guide"));
        assert!(entries[0].body.contains("source-ref-1"));
        assert!(!entries[0].body.contains(secret));
        harness.cleanup();
    })
    .await;
}
