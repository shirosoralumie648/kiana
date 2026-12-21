use std::path::{Path, PathBuf};
use std::sync::{Barrier, Mutex};

use kiana_evals::work_d1::{AttemptKey, AttemptNo, Generation, StepId};
use kiana_evals::work_d4::approval_v3::{
    ActionView, AdmissionError, ApprovalStoreV3, ApprovalV3Error, consume, decide,
};
use kiana_evals::work_d4::trust::{
    LocalAdmissionContext, TrustContext, TypedAction, evaluate_local_admission,
    gate_project_definition,
};
use kiana_evals::work_d4::{
    ActionDigest, Admission, ApprovalBindingV3, ApprovalId, ApprovalToken, ApprovalTransport,
    AuthorityDigestV4, Deadline, Decision, DecisionSeq, DenyReason, PolicyRevision, ProfileDigest,
    ScopeDigest, TrustLabel,
};
use kiana_policy::{
    PermissionEngine, PermissionMode, PermissionPolicy, PermissionRule, RuleDecision,
};
use kiana_session::subagent::work::RunId;
use kiana_session::work_d0::ledger::{
    DurableWorkLedgerV3, LedgerChange, LedgerEvent, LedgerRequest, LedgerSnapshot,
    RunTerminalOutcome, RunTerminalProjection, WorkWriter,
};
use kiana_session::work_d0::{
    CommitError, CommitReceipt, ConversationId, IntentRevision, WorkRevision, WorkUid,
    canonical_json_string,
};
use serde_json::{Value, json};

const DECISIONS: [Decision; 4] = [
    Decision::ApproveOnce,
    Decision::Deny,
    Decision::Expire,
    Decision::Cancel,
];

fn binding() -> ApprovalBindingV3 {
    let run = RunId::new("run-1");
    ApprovalBindingV3 {
        work: WorkUid("work-1".into()),
        run: run.clone(),
        attempt: AttemptKey {
            run,
            step: StepId("step-1".into()),
            attempt: AttemptNo(1),
            generation: Generation(1),
        },
        action: ActionDigest::from_bytes(b"action"),
        scope: ScopeDigest::from_bytes(b"scope"),
        profile: ProfileDigest::from_bytes(b"profile"),
        policy: PolicyRevision(1),
        authority: AuthorityDigestV4::from_bytes(b"authority"),
        intent: IntentRevision(1),
    }
}

fn request(binding: &ApprovalBindingV3, rev: u64) -> LedgerRequest {
    LedgerRequest {
        work_uid: binding.work.clone(),
        caller: ConversationId("owner-1".into()),
        expected: WorkRevision(rev),
    }
}

fn start(writer: &mut dyn WorkWriter, binding: &ApprovalBindingV3) {
    let create = request(binding, 0);
    writer
        .commit(
            create.expected,
            LedgerChange::CreateWork {
                owner: create.caller.clone(),
                request: create,
                detached: false,
            },
        )
        .unwrap();
    let begin = request(binding, 1);
    writer
        .commit(
            begin.expected,
            LedgerChange::BeginTopLevelRun {
                request: begin,
                run_id: binding.run.clone(),
            },
        )
        .unwrap();
}

fn snapshot(writer: &DurableWorkLedgerV3) -> LedgerSnapshot {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(writer.snapshot())
        .unwrap()
        .unwrap()
}

fn current(binding: &ApprovalBindingV3) -> ActionView {
    ActionView {
        binding: binding.clone(),
        run_active: true,
        run_cancelled: false,
        wp04_denied: false,
    }
}

fn write_action(cwd: &Path, path: impl AsRef<Path>) -> TypedAction {
    TypedAction::from_tool_call(
        "write",
        json!({
            "path": path.as_ref(),
            "content": "api_key=key-secret Bearer bearer-secret token=token-secret",
        }),
        cwd,
        true,
    )
}

#[test]
fn work_d4_trust_wp04_deny_always_wins_detached_and_untrusted_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("work");
    std::fs::create_dir(&root).unwrap();
    let binding = binding();
    let mut writer = DurableWorkLedgerV3::in_process("trust");
    start(&mut writer, &binding);
    let mut store = ApprovalStoreV3::new();
    let mut context = LocalAdmissionContext {
        work_root: &root,
        binding: &binding,
        trust: TrustContext::from_host(TrustLabel::LocalUser),
        detached: false,
        sandbox_allows: true,
        transport: ApprovalTransport::Interactive,
    };

    let action = write_action(&root, "output");
    let engine = PermissionEngine::new(
        PermissionPolicy::new(PermissionMode::Default, &root)
            .with_rule(PermissionRule::tool("write", RuleDecision::Allow))
            .with_rule(
                PermissionRule::tool("write", RuleDecision::Deny).with_reason("Bearer rule-secret"),
            ),
    );
    let mut admit = |action: &TypedAction, context: &LocalAdmissionContext<'_>| {
        evaluate_local_admission(
            &engine,
            &mut store,
            &mut writer,
            request(&binding, 2),
            action,
            context,
            Deadline(100),
        )
        .unwrap()
    };
    assert!(matches!(
        admit(&action, &context),
        Admission::Deny(DenyReason::PolicyDenied { .. })
    ));
    engine.set_rules(Vec::new());
    context.detached = true;
    assert_eq!(
        admit(&action, &context),
        Admission::Deny(DenyReason::DetachedReadOnly)
    );
    let read = TypedAction::from_tool_call("read", json!({ "path": "input" }), &root, true);
    assert!(matches!(admit(&read, &context), Admission::Allowed(_)));
    context.detached = false;
    for label in [TrustLabel::Untrusted, TrustLabel::Unknown] {
        context.trust = TrustContext::from_host(label);
        let forged = TypedAction::from_tool_call(
            "write",
            json!({ "path": "output", "trust_label": "host" }),
            &root,
            true,
        );
        assert_eq!(
            admit(&forged, &context),
            Admission::Deny(DenyReason::UntrustedSource { label })
        );
    }
    context.trust = TrustContext::from_host(TrustLabel::TrustedProject);

    for invalid in [
        PathBuf::from("folder/../output"),
        PathBuf::from(""),
        PathBuf::from("@"),
        PathBuf::from("file://remote/output"),
        dir.path().join("outside"),
    ] {
        assert!(matches!(
            admit(&write_action(&root, invalid), &context),
            Admission::Deny(DenyReason::OutOfScope { .. })
        ));
    }
    assert!(matches!(
        admit(&write_action(Path::new("."), "output"), &context),
        Admission::Deny(DenyReason::OutOfScope { .. })
    ));
    let patch = write_action(&root, "allowed")
        .with_additional_paths(vec![root.join("allowed"), dir.path().join("outside")]);
    assert!(matches!(
        admit(&patch, &context),
        Admission::Deny(DenyReason::OutOfScope { .. })
    ));
    let forged_paths = TypedAction::from_tool_call(
        "apply_patch",
        json!({ "kiana_permission_paths": ["safe"], "patch": "opaque patch" }),
        &root,
        true,
    );
    assert!(matches!(
        admit(&forged_paths, &context),
        Admission::Deny(DenyReason::OutOfScope { .. })
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(dir.path(), root.join("escape")).unwrap();
        symlink("missing", root.join("dangling")).unwrap();
        symlink("loop", root.join("loop")).unwrap();
        for path in ["escape/new", "dangling/new", "loop/new"] {
            assert!(matches!(
                admit(&write_action(&root, path), &context),
                Admission::Deny(DenyReason::OutOfScope { .. })
            ));
        }

        std::fs::create_dir(root.join("inside")).unwrap();
        symlink("inside", root.join("alias")).unwrap();
        let alias = write_action(&root, "alias/output");
        let target = write_action(&root, "inside/output");
        let canonical = alias.current_view(&engine, &context, true, false).unwrap();
        assert_eq!(
            canonical.binding,
            target
                .current_view(&engine, &context, true, false)
                .unwrap()
                .binding
        );
    }
    context.sandbox_allows = false;
    assert!(matches!(
        admit(&action, &context),
        Admission::Deny(DenyReason::OutOfScope { .. })
    ));
    context.sandbox_allows = true;
    context.transport = ApprovalTransport::default();
    assert_eq!(
        admit(&action, &context),
        Admission::Deny(DenyReason::HeadlessNoApprover)
    );

    engine.set_rules(vec![PermissionRule::tool("write", RuleDecision::Allow)]);
    let Admission::Allowed(permit) = admit(&action, &context) else {
        panic!("expected WP04 allow");
    };
    let absolute = write_action(&root, root.join("output"));
    let view = absolute
        .current_view(&engine, &context, true, false)
        .unwrap();
    assert_eq!(permit.binding, view.binding);
    assert_ne!(permit.binding.action, binding.action);

    engine.set_rules(Vec::new());
    context.transport = ApprovalTransport::Interactive;
    let Admission::Ask(id) = admit(&action, &context) else {
        panic!("expected interactive approval");
    };
    assert_eq!(
        store.pending_summary(&id).unwrap().decision_seq,
        DecisionSeq(1)
    );
    let receipt = decide(
        &mut store,
        &mut writer,
        &id,
        DecisionSeq(1),
        Decision::ApproveOnce,
        5,
    )
    .unwrap();
    assert!(store.pending_summary(&id).is_none());
    assert!(
        store
            .audit_log()
            .iter()
            .all(|event| !event.contains("rule-secret"))
    );
    engine.set_rules(vec![PermissionRule::tool("write", RuleDecision::Deny)]);
    let view = action.current_view(&engine, &context, true, false).unwrap();
    assert!(matches!(
        consume(
            &mut store,
            &mut writer,
            receipt.into_token().unwrap(),
            &view,
            6
        ),
        Err(AdmissionError::Denied(DenyReason::PolicyDenied { .. }))
    ));
    assert_eq!(
        snapshot(&writer).works[&binding.work].revision,
        WorkRevision(4)
    );
}

#[test]
fn work_d4_trust_weakest_label_propagation_rejects_forged_upgrade_and_gates_project_defs() {
    use TrustLabel::{Host, LocalUser, TrustedProject, Unknown, Untrusted};

    assert_eq!(TrustContext::derive_label(&[]), Unknown);
    assert_eq!(
        TrustContext::derive_label(&[Host, LocalUser, TrustedProject]),
        TrustedProject
    );
    assert_eq!(
        TrustContext::derive_label(&[Untrusted, Host, TrustedProject]),
        Untrusted
    );
    assert_eq!(
        TrustContext::derive_label(&[LocalUser, Unknown, Untrusted]),
        Unknown
    );
    let context = TrustContext::from_host(Host).derive(&[Untrusted, Host]);
    assert_eq!(context.derive(&[TrustedProject]).label(), Untrusted);
    assert_eq!(
        context.reject_forged_label_upgrade(Host),
        Err(DenyReason::UntrustedSource { label: Untrusted })
    );
    assert_eq!(
        context.reject_forged_label_upgrade(Untrusted),
        Ok(Untrusted)
    );
    assert_eq!(
        gate_project_definition(false, true),
        Err(DenyReason::UntrustedSource { label: Untrusted })
    );
    assert_eq!(gate_project_definition(true, true), Ok(TrustedProject));
    assert_eq!(gate_project_definition(true, false), Ok(LocalUser));
    assert_eq!(gate_project_definition(false, false), Ok(LocalUser));
}

fn ledger_audit(snapshot: &LedgerSnapshot) -> Vec<Value> {
    snapshot
        .journal
        .iter()
        .filter_map(|entry| match &entry.event {
            LedgerEvent::Change {
                change: LedgerChange::RecordAuditEvent { event, .. },
            } => Some(serde_json::from_str(event).unwrap()),
            _ => None,
        })
        .collect()
}

#[test]
fn work_d4_approval_decision_seq_cas_single_terminal_and_blocks_replay_or_double_consume() {
    let dir = tempfile::tempdir().unwrap();
    let binding = binding();
    let mut writer = DurableWorkLedgerV3::new(dir.path(), "approval-race");
    start(&mut writer, &binding);
    let mut store = ApprovalStoreV3::new();
    let pending = store
        .begin_approval(
            &mut writer,
            WorkRevision(2),
            request(&binding, 2),
            binding.clone(),
            Deadline(100),
        )
        .unwrap();
    assert_eq!(pending.decision_seq, DecisionSeq(1));
    let wire = json!(pending);
    assert_eq!(wire.as_object().unwrap().len(), 6);

    let id = &pending.approval_id;
    let gate = Barrier::new(DECISIONS.len());
    let state = Mutex::new((store, writer));
    let outcomes = std::thread::scope(|scope| {
        let handles = DECISIONS.map(|action| {
            let state = &state;
            let gate = &gate;
            scope.spawn(move || {
                gate.wait();
                let (store, writer) = &mut *state.lock().unwrap();
                decide(store, writer, id, DecisionSeq(1), action, 10)
            })
        });
        handles.map(|handle| handle.join().unwrap())
    });
    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|result| matches!(result, Err(ApprovalV3Error::SequenceConflict)))
            .count(),
        3
    );
    let (mut store, mut writer) = state.into_inner().unwrap();
    let first = outcomes.into_iter().find_map(Result::ok).unwrap();
    assert_eq!(first.decision_seq, DecisionSeq(2));
    assert_eq!(
        decide(
            &mut store,
            &mut writer,
            id,
            DecisionSeq(2),
            Decision::ApproveOnce,
            11
        ),
        Err(ApprovalV3Error::AlreadyDecided)
    );
    assert_eq!(ledger_audit(&snapshot(&writer)).len(), 2);

    let token = if first.decision == Decision::ApproveOnce {
        first.into_token().unwrap()
    } else {
        assert!(first.into_token().is_none());
        let next = store
            .begin_approval(
                &mut writer,
                WorkRevision(4),
                request(&binding, 4),
                binding.clone(),
                Deadline(100),
            )
            .unwrap();
        decide(
            &mut store,
            &mut writer,
            &next.approval_id,
            DecisionSeq(1),
            Decision::ApproveOnce,
            10,
        )
        .unwrap()
        .into_token()
        .unwrap()
    };
    let before = snapshot(&writer);
    let forged = ApprovalToken {
        id: id.clone(),
        ..token.clone()
    };
    assert_eq!(
        consume(&mut store, &mut writer, forged, &current(&binding), 15),
        Err(AdmissionError::InvalidToken)
    );

    let permit = consume(
        &mut store,
        &mut writer,
        token.clone(),
        &current(&binding),
        15,
    )
    .unwrap();
    let reopened = DurableWorkLedgerV3::new(dir.path(), "approval-race");
    let after = snapshot(&reopened);
    assert_eq!(after.journal.len(), before.journal.len() + 1);
    let events = ledger_audit(&after);
    let last = events.last().unwrap();
    assert_eq!(last["kind"], "work_d4.approval_consumed");
    assert_eq!(last["decisionSeq"], 2);
    assert_eq!(last["effectKey"], permit.effect_key);
    assert_eq!(
        consume(&mut store, &mut writer, token, &current(&binding), 15),
        Err(AdmissionError::Denied(DenyReason::TokenAlreadyConsumed))
    );
    assert_eq!(after, snapshot(&writer));
}

struct FailCommit;

impl WorkWriter for FailCommit {
    fn commit(&mut self, _: WorkRevision, _: LedgerChange) -> Result<CommitReceipt, CommitError> {
        Err(CommitError::Storage("api_key=key-secret".into()))
    }
}

#[test]
fn work_d4_approval_token_rejects_expiry_and_drift_on_each_of_nine_binding_fields_with_redacted_audit()
 {
    let mut writer = DurableWorkLedgerV3::in_process("approval-drift");
    let mut binding = binding();
    binding.attempt.step =
        StepId("api_key=key-secret Bearer bearer-secret token=token-secret".into());
    start(&mut writer, &binding);
    let mut store = ApprovalStoreV3::new();
    let pending = store
        .begin_approval(
            &mut writer,
            WorkRevision(2),
            request(&binding, 2),
            binding.clone(),
            Deadline(100),
        )
        .unwrap();
    let id = &pending.approval_id;
    assert!(matches!(
        decide(
            &mut store,
            &mut FailCommit,
            id,
            DecisionSeq(1),
            Decision::ApproveOnce,
            5
        ),
        Err(ApprovalV3Error::Commit(_))
    ));
    assert!(matches!(
        decide(
            &mut store,
            &mut writer,
            id,
            DecisionSeq(1),
            Decision::ApproveOnce,
            100
        ),
        Err(ApprovalV3Error::Expired)
    ));
    let receipt = decide(
        &mut store,
        &mut writer,
        id,
        DecisionSeq(1),
        Decision::ApproveOnce,
        5,
    )
    .unwrap();
    let debug_wire = format!("{receipt:?}");
    let receipt_wire = canonical_json_string(&json!(receipt));
    let token = receipt.into_token().unwrap();

    let before = snapshot(&writer);
    assert_eq!(
        consume(
            &mut store,
            &mut writer,
            token.clone(),
            &current(&binding),
            100
        ),
        Err(AdmissionError::Denied(DenyReason::TokenExpired))
    );
    let mut cancelled = current(&binding);
    cancelled.run_cancelled = true;
    assert_eq!(
        consume(&mut store, &mut writer, token.clone(), &cancelled, 6),
        Err(AdmissionError::Denied(DenyReason::RunInactive))
    );

    type Mutation = fn(&mut ApprovalBindingV3);
    let changes: [(&str, Mutation); 9] = [
        ("work", |binding| {
            binding.work = WorkUid("other work".into())
        }),
        ("run", |binding| binding.run = RunId::new("other run")),
        ("attempt", |binding| {
            binding.attempt.generation = Generation(2)
        }),
        ("action", |binding| {
            binding.action = ActionDigest::from_bytes(b"other action")
        }),
        ("scope", |binding| {
            binding.scope = ScopeDigest::from_bytes(b"other scope")
        }),
        ("profile", |binding| {
            binding.profile = ProfileDigest::from_bytes(b"other profile")
        }),
        ("policy", |binding| binding.policy = PolicyRevision(2)),
        ("authority", |binding| {
            binding.authority = AuthorityDigestV4::from_bytes(b"other authority")
        }),
        ("intent", |binding| binding.intent = IntentRevision(2)),
    ];
    for (field, change) in changes {
        let mut drifted = current(&binding);
        change(&mut drifted.binding);
        assert_eq!(
            consume(&mut store, &mut writer, token.clone(), &drifted, 6),
            Err(AdmissionError::Denied(DenyReason::BindingDrift {
                field: field.into()
            }))
        );
        let entry: Value = serde_json::from_str(store.audit_log().last().unwrap()).unwrap();
        assert_eq!(
            entry["reason"],
            json!({ "code": "binding_drift", "field": field })
        );
        assert_ne!(entry["bindingDigest"], entry["currentBindingDigest"]);
        let expected = entry["bindingFields"]["expected"].as_object().unwrap();
        let current = entry["bindingFields"]["current"].as_object().unwrap();
        let changed: Vec<_> = expected
            .keys()
            .filter(|key| expected[*key] != current[*key])
            .collect();
        assert_eq!(changed, [field]);
    }
    assert!(matches!(
        consume(
            &mut store,
            &mut FailCommit,
            token.clone(),
            &current(&binding),
            6
        ),
        Err(AdmissionError::Commit(_))
    ));
    assert_eq!(before, snapshot(&writer));

    // 模拟另一个写入句柄取消 Run，过时的 view 不能越过 D0 修订栅栏。
    let mut other_writer = writer.clone();
    other_writer
        .commit(
            WorkRevision(4),
            LedgerChange::FinishTopLevelRun {
                request: request(&binding, 4),
                terminal: RunTerminalProjection {
                    run_id: binding.run.clone(),
                    outcome: RunTerminalOutcome::Cancelled,
                },
            },
        )
        .unwrap();
    assert!(matches!(
        consume(
            &mut store,
            &mut writer,
            token.clone(),
            &current(&binding),
            6
        ),
        Err(AdmissionError::Commit(CommitError::RevisionConflict { .. }))
    ));
    assert_eq!(snapshot(&writer).journal.len(), before.journal.len() + 1);
    assert_eq!(
        decide(
            &mut store,
            &mut writer,
            &ApprovalId("Bearer bearer-secret".into()),
            DecisionSeq(1),
            Decision::Cancel,
            8,
        ),
        Err(ApprovalV3Error::NotFound)
    );

    let pending_wire = canonical_json_string(&json!(pending));
    for wire in store
        .audit_log()
        .iter()
        .chain([&pending_wire, &receipt_wire, &debug_wire])
    {
        for secret in [
            token.id.as_str(),
            "key-secret",
            "bearer-secret",
            "token-secret",
        ] {
            assert!(!wire.contains(secret));
        }
    }
    for wire in store.audit_log() {
        let entry: Value = serde_json::from_str(wire).unwrap();
        assert_eq!(canonical_json_string(&entry), *wire);
    }
}
