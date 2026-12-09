use std::collections::BTreeMap;
use std::fs;

use kiana_ai::utils::estimate::estimate_text_tokens;
use kiana_evals::work_pm_v2::peek::{
    MAX_PEEK_BYTES, MAX_PEEK_SOURCE_LINES, PeekError, PeekTurn, VerifyPeekReceipt,
};
use kiana_evals::work_pm_v2::workbench_clm::{
    AttestationError, LockedFact, SubtaskState, WorkbenchError, ZoneAInput, ZoneBBudget, ZoneBItem,
};
use kiana_evals::work_pm_v2::{PmRole, PmV2FeatureGate, WorkbenchClm};
use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::{DYNAMIC_BOUNDARY, PromptMode};
use kiana_session::agent_definition::AgentModel;
use kiana_session::subagent::{CanonicalToolId, IsolationMode};
use kiana_session::work_d0::intent::{GoalContract, IntentChange, IntentEdit, VersionedClause};
use kiana_session::work_d0::{ClauseId, ConfirmationRef, Digest, WorkRevision, WorkUid};

const MODE: PmV2FeatureGate = PmV2FeatureGate::M1WorkbenchClm;
const MUST_NOT: &str = "不得改变公开接口。\n```\nKeep caller behavior.";

fn freeze(objective: &str, budget: ZoneBBudget) -> Result<WorkbenchClm, WorkbenchError> {
    let mut goal = GoalContract::default();
    goal.apply_change(IntentChange {
        expected: goal.revision(),
        confirmation: ConfirmationRef("user-approved".to_owned()),
        edit: IntentEdit::Add {
            clause: VersionedClause::MustNot {
                id: ClauseId("keep-interface".to_owned()),
                text: MUST_NOT.to_owned(),
            },
        },
    })
    .unwrap();
    WorkbenchClm::freeze(
        ZoneAInput {
            work: &WorkUid("work-a".to_owned()),
            objective,
            goal: &goal,
            hard_constraints: &["keep public entry points".to_owned()],
            locked_facts: &BTreeMap::from([(
                "base".to_owned(),
                LockedFact {
                    statement: "the baseline met the contract".to_owned(),
                    receipt: Digest::from_bytes(b"base receipt"),
                },
            )]),
            decision_hashes: &BTreeMap::from([(
                "scope".to_owned(),
                Digest::from_bytes(b"decision"),
            )]),
        },
        budget,
    )
}

#[test]
fn roles_share_the_engine_and_expose_only_their_respective_capabilities() {
    use IsolationMode::{Shared, Worktree};
    use PermissionMode::{ReadOnly, Workspace};
    use PmRole::{Builder, MasterPm, Scout, Verifier};
    use PromptMode::{AgentPrecision, IndependentVerifier, WorkMasterPm};

    let default = PmV2FeatureGate::default();
    assert_eq!(default, PmV2FeatureGate::M0Only);
    assert!(!PmV2FeatureGate::Off.m0_enabled());
    assert!(default.m0_enabled());
    assert!(MODE.m0_enabled());
    let cases: [(_, _, _, _, _, &[_], &[_]); 4] = [
        (
            MasterPm,
            "master-pm",
            ReadOnly,
            Shared,
            WorkMasterPm,
            &[
                "spawn_agent",
                "peek_source",
                "peek_artifact",
                "edit_workbench",
            ],
            &[
                "read",
                "bash",
                "write",
                "edit",
                "apply_patch",
                "run_verification",
            ],
        ),
        (
            Scout,
            "scout",
            ReadOnly,
            Shared,
            AgentPrecision,
            &["read", "find", "grep", "ls", "bash"],
            &[
                "write",
                "edit",
                "apply_patch",
                "spawn_agent",
                "peek_artifact",
            ],
        ),
        (
            Builder,
            "builder",
            Workspace,
            Worktree,
            AgentPrecision,
            &["read", "edit", "write", "apply_patch", "bash"],
            &[
                "spawn_agent",
                "record_verdict",
                "run_verification",
                "peek_source",
            ],
        ),
        (
            Verifier,
            "verifier",
            ReadOnly,
            Shared,
            IndependentVerifier,
            &["read", "grep", "run_verification", "record_verdict"],
            &[
                "write",
                "edit",
                "apply_patch",
                "bash",
                "spawn_agent",
                "peek_source",
            ],
        ),
    ];
    let mut assignments = Vec::new();
    for (role, name, mode, isolation, prompt_mode, allows, denies) in cases {
        assert!(PmV2FeatureGate::Off.role_definition(role).is_none());
        assert!(default.role_definition(role).is_none());
        let definition = MODE.role_definition(role).unwrap();
        assert_eq!(definition.name, name);
        assert_eq!(definition.model, AgentModel::Inherit);
        assert_eq!(definition.permission_mode, Some(mode));
        assert_eq!(definition.isolation, isolation);
        let (prefix, suffix) = definition.prompt.split_once(DYNAMIC_BOUNDARY).unwrap();
        assert!(prefix.contains(prompt_mode.contract()));
        assert!(prefix.contains("<truth_and_cockpit>"));
        assert!(suffix.contains("<role_template>"));
        assert!(suffix.contains(&definition.description));
        assert!(!assignments.contains(&definition.description));
        assignments.push(definition.description.clone());
        for &name in allows {
            assert!(definition.allows_tool(&CanonicalToolId::parse(name), name));
        }
        for &name in denies
            .iter()
            .chain(["mcp__untrusted__read", "unlisted_tool"].iter())
        {
            assert!(!definition.allows_tool(&CanonicalToolId::parse(name), name));
        }
    }
}

#[test]
fn contract_prefix_is_verbatim_and_dispatch_checks_hash_revision_and_mode() {
    let mut workbench = freeze("maintain compatibility", ZoneBBudget::default()).unwrap();
    let revision = WorkRevision(7);
    let first = workbench.compile(revision, MODE).unwrap();
    let frozen = workbench.zone_a().to_owned();
    assert!(frozen.contains(MUST_NOT));
    assert!(frozen.contains("keep public entry points"));
    assert!(frozen.contains("the baseline met the contract"));
    assert!(frozen.contains(Digest::from_bytes(b"decision").as_str()));
    assert_eq!(
        first.attestation().zone_a_hash,
        Digest::from_bytes(frozen.as_bytes())
    );
    assert!(first.markdown().starts_with(&frozen));

    assert!(workbench.upsert_item(
        "task-1",
        ZoneBItem::Subtask {
            state: SubtaskState::Running,
            summary: "audit callers".to_owned(),
        }
    ));
    let second = workbench.compile(revision, MODE).unwrap();
    assert!(second.markdown().starts_with(&frozen));
    assert_ne!(first.markdown(), second.markdown());
    assert_eq!(first.attestation(), second.attestation());
    assert_eq!(
        second
            .with_attestation(&workbench, revision, MODE, str::to_owned)
            .unwrap(),
        second.markdown()
    );
    assert_eq!(
        second.with_attestation(&workbench, WorkRevision(8), MODE, |_| panic!(
            "stale dispatch"
        )),
        Err::<(), _>(AttestationError::LedgerRevision),
    );
    assert_eq!(
        workbench.verify_attestation(second.attestation(), revision, PmV2FeatureGate::M0Only),
        Err(AttestationError::CompilationMode),
    );
    let new_contract = freeze("new objective", ZoneBBudget::default()).unwrap();
    assert_eq!(
        new_contract.verify_attestation(second.attestation(), revision, MODE),
        Err(AttestationError::ZoneAHash),
    );
    assert!(matches!(
        workbench.compile(revision, PmV2FeatureGate::Off),
        Err(WorkbenchError::ModeDisabled),
    ));
}

#[test]
fn rolling_zone_respects_character_and_token_limits_and_retires_old_text() {
    for budget in [
        ZoneBBudget {
            max_chars: 110,
            max_tokens: 100,
        },
        ZoneBBudget {
            max_chars: 200,
            max_tokens: 34,
        },
    ] {
        let mut workbench = freeze("budget test", budget).unwrap();
        let mut repeated = workbench.clone();
        for id in ["first", "second", "last"] {
            let row = ZoneBItem::Artifact {
                pointer: "receipt/证据/example.txt".to_owned(),
            };
            assert!(workbench.upsert_item(id, row.clone()));
            assert!(repeated.upsert_item(id, row));
        }
        let zone_b = workbench.render_zone_b();
        assert_eq!(zone_b, repeated.render_zone_b());
        assert!(zone_b.chars().count() <= budget.max_chars);
        assert!(estimate_text_tokens(&zone_b) <= budget.max_tokens);
        assert!(zone_b.contains("last"));
        assert!(!zone_b.contains("first"));
        assert!(!workbench.upsert_item(
            "last",
            ZoneBItem::Artifact {
                pointer: "证".repeat(300)
            }
        ));
        assert_eq!(zone_b, workbench.render_zone_b());
        assert!(workbench.deprecate_item("last"));
        assert!(!workbench.render_zone_b().contains("last"));
    }

    let mut workbench = freeze("evidence test", ZoneBBudget::default()).unwrap();
    let receipt = Digest::from_bytes(b"verification");
    assert!(workbench.upsert_item(
        "fact",
        ZoneBItem::Observation {
            summary: "former observation".to_owned(),
            receipt: receipt.clone(),
        }
    ));
    assert!(workbench.upsert_item(
        "finding",
        ZoneBItem::Finding {
            summary: "untested idea".to_owned(),
            falsification: "a contract check fails".to_owned(),
        }
    ));
    let before = workbench.render_zone_b();
    assert!(before.contains("[OBSERVED]"));
    assert!(before.contains("[HYPOTHESIS]"));
    assert!(before.contains("a contract check fails"));
    assert!(workbench.evict_stale("fact"));
    assert!(workbench.refute_item("finding", receipt));
    let after = workbench.render_zone_b();
    assert!(after.contains("[EVICTED_STALE]"));
    assert!(after.contains("[VERIFIER_REFUTATION]"));
    assert!(!after.contains("former observation"));
    assert!(!after.contains("untested idea"));
}

#[test]
fn source_peek_is_inclusive_bounded_and_shares_the_turn_quota() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("source.rs"),
        "first\nsecond\n第三\nfourth\n",
    )
    .unwrap();
    fs::write(root.path().join("many.rs"), "line\n".repeat(200)).unwrap();
    fs::write(root.path().join("wide.rs"), "界".repeat(MAX_PEEK_BYTES)).unwrap();
    let mut turn = PeekTurn::new(root.path()).unwrap();
    let slice = turn.peek_source("source.rs", 2, 3).unwrap();
    assert_eq!(slice.text, "second\n第三\n");
    assert_eq!(slice.start_line, 2);
    assert_eq!(slice.end_line, Some(3));
    assert!(!slice.truncated);
    let many = turn.peek_source("many.rs", 1, 200).unwrap();
    assert_eq!(many.text.lines().count(), MAX_PEEK_SOURCE_LINES);
    assert!(many.truncated);
    assert!(matches!(
        turn.peek_artifact("file", "source.rs", 0, 8),
        Err(PeekError::TurnLimitReached)
    ));

    let mut next_turn = PeekTurn::new(root.path()).unwrap();
    let wide = next_turn.peek_source("wide.rs", 1, 1).unwrap();
    assert!(wide.truncated);
    assert!(wide.text.len() <= MAX_PEEK_BYTES);
    assert!(!wide.text.is_empty());
    assert!(wide.text.chars().all(|character| character == '界'));
    assert!(matches!(
        next_turn.peek_source("source.rs", 0, 2),
        Err(PeekError::InvalidLineRange)
    ));
}

#[test]
fn artifact_peek_reads_bounded_segments_and_verifies_the_receipt() {
    let root = tempfile::tempdir().unwrap();
    let path = "artifact.bin";
    let content: Vec<_> = (0..6_000).map(|index| (index % 251) as u8).collect();
    fs::write(root.path().join(path), &content).unwrap();
    let mut turn = PeekTurn::new(root.path()).unwrap();
    let segment = turn
        .peek_artifact("receipt-17", path, 9, usize::MAX)
        .unwrap();
    assert_eq!(segment.bytes, content[9..9 + MAX_PEEK_BYTES]);
    assert!(segment.truncated);
    assert_eq!(segment.receipt.artifact_id, "receipt-17");
    assert_eq!(segment.receipt.path, std::path::Path::new(path));
    assert_eq!(segment.receipt.offset, 9);
    assert_eq!(segment.receipt.length, MAX_PEEK_BYTES);
    assert!(segment.receipt.verify(&segment.bytes));
    let mut forged = segment.receipt.clone();
    forged.offset = 10;
    assert!(!forged.verify(&segment.bytes));
    let mut modified = segment.bytes;
    modified[0] ^= 1;
    assert!(!segment.receipt.verify(&modified));
    let tail = turn.peek_artifact("receipt-17", path, 5_998, 4).unwrap();
    assert_eq!(tail.bytes, content[5_998..]);
    assert!(!tail.truncated);
    assert!(tail.receipt.verify(&tail.bytes));
}

#[test]
fn peeks_reject_parent_components_absolute_paths_and_directories() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("fixture");
    fs::write(&outside_file, "outside").unwrap();
    fs::create_dir(root.path().join("dir")).unwrap();
    let mut turn = PeekTurn::new(root.path()).unwrap();
    assert!(matches!(
        turn.peek_source("dir/../fixture", 1, 1),
        Err(PeekError::UnsafePath(_))
    ));
    assert!(matches!(
        turn.peek_artifact("receipt", &outside_file, 0, 8),
        Err(PeekError::UnsafePath(_))
    ));
    let mut next_turn = PeekTurn::new(root.path()).unwrap();
    assert!(matches!(
        next_turn.peek_source("dir", 1, 1),
        Err(PeekError::NotRegularFile(_))
    ));
    assert!(matches!(
        next_turn.peek_artifact("receipt", "../fixture", 0, 8),
        Err(PeekError::UnsafePath(_))
    ));
}

#[cfg(unix)]
#[test]
fn both_peek_routes_reject_symlinks_that_leave_the_workspace() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_file = outside.path().join("fixture");
    fs::write(&outside_file, "outside").unwrap();
    symlink(outside.path(), root.path().join("linked-dir")).unwrap();
    symlink(&outside_file, root.path().join("linked-file")).unwrap();
    let mut turn = PeekTurn::new(root.path()).unwrap();
    assert!(matches!(
        turn.peek_source("linked-dir/fixture", 1, 1),
        Err(PeekError::UnsafePath(_))
    ));
    assert!(matches!(
        turn.peek_artifact("receipt", "linked-file", 0, 8),
        Err(PeekError::UnsafePath(_))
    ));
}
