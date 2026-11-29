use std::cell::Cell;
use std::collections::BTreeMap;

use kiana_permissions::{PermissionRule, RuleDecision};
use kiana_session::subagent::work::RunId;
use kiana_session::work_d0::ledger::{
    DurableWorkLedgerV3, LedgerChange, LedgerEvent, LedgerRequest, LedgerSnapshot,
    RunTerminalOutcome, RunTerminalProjection, WorkWriter,
};
use kiana_session::work_d0::{ConversationId, Digest, IntentRevision, WorkRevision, WorkUid};
use kiana_session::work_d1::{AttemptKey, AttemptNo, Generation, StepId};
use kiana_session::work_d4::approval_v3::{ActionView, AdmissionError};
use kiana_session::work_d4::egress::{
    CapabilityIsolation, EgressChannel, EgressDecision, EgressDestination, EgressGate, EgressGrant,
    EgressReason, EgressRequest,
};
use kiana_session::work_d4::recovery::{
    ApprovalRecoveryEngine, EffectJournal, EffectOutcome, EffectReconciler,
    EffectReconciliationClass, EffectState, RecoveryError, TargetEffectState,
};
use kiana_session::work_d4::{
    ActionDigest, ApprovalBindingV3, ApprovalToken, AuthorityDigestV4, Deadline, Decision,
    DenyReason, PolicyRevision, ProfileDigest, ScopeDigest,
};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

fn binding(run: &str, generation: u64) -> ApprovalBindingV3 {
    let run = RunId::new(run);
    ApprovalBindingV3 {
        work: WorkUid("work".into()),
        run: run.clone(),
        attempt: AttemptKey {
            run,
            step: StepId("step".into()),
            attempt: AttemptNo(1),
            generation: Generation(generation),
        },
        action: ActionDigest::from_bytes(b"payload-should-stay-private"),
        scope: ScopeDigest::from_bytes(b"scope"),
        profile: ProfileDigest::from_bytes(b"profile"),
        policy: PolicyRevision(1),
        authority: AuthorityDigestV4::from_bytes(b"authority"),
        intent: IntentRevision(1),
    }
}

fn destination(url: &str, scope: &str) -> EgressDestination {
    EgressDestination::from_http_url(url, scope).unwrap()
}

fn egress_request(channel: EgressChannel) -> EgressRequest {
    let binding = binding("run-1", 1);
    EgressRequest {
        work: binding.work,
        run: binding.run,
        attempt: binding.attempt,
        channel,
        destination: destination("https://example.test/upload/private-marker", "workspace"),
        policy_revision: binding.policy,
        isolation: CapabilityIsolation::Enforced,
    }
}

fn grant(request: &EgressRequest, path: &str) -> EgressGrant {
    let mut destination = request.destination.clone();
    destination.path_prefix = Some(path.into());
    EgressGrant {
        work: request.work.clone(),
        run: request.run.clone(),
        attempt: request.attempt.clone(),
        channel: request.channel.clone(),
        data_scope: destination.data_scope.clone(),
        destination,
        policy_revision: request.policy_revision,
        expires_at_ms: 100,
    }
}

#[test]
fn work_d4_ac04_default_deny_blocks_shell_worker_mcp_and_local_grant_escalation() {
    let local = [
        PermissionRule::tool("*", RuleDecision::Allow),
        PermissionRule::path("/workspace", RuleDecision::Allow),
    ];
    let mut gate = EgressGate::default();
    for channel in [
        EgressChannel::HttpNetwork,
        EgressChannel::ShellCommand,
        EgressChannel::SubprocessWorker,
        EgressChannel::McpServer {
            server_name: "unapproved-server".into(),
        },
    ] {
        let request = egress_request(channel.clone());
        assert_eq!(
            gate.admit(&request, &local, &[], 1),
            EgressDecision::Denied(EgressReason::NoCurrentGrant)
        );
        assert!(
            gate.execute(&request, &local, &[], 1, |_| {
                panic!("unauthorized destination received data");
            })
            .is_err()
        );

        if matches!(
            channel,
            EgressChannel::ShellCommand | EgressChannel::SubprocessWorker
        ) {
            let grants = [grant(&request, "/upload")];
            let mut unconstrained = request.clone();
            unconstrained.isolation = CapabilityIsolation::Unconstrained;
            assert_eq!(
                gate.admit(&unconstrained, &local, &grants, 1),
                EgressDecision::Denied(EgressReason::UnconstrainedCapability)
            );
            assert!(
                gate.execute(&unconstrained, &local, &grants, 1, |_| {
                    panic!("unconstrained execution started");
                })
                .is_err()
            );
        }
    }

    let http = egress_request(EgressChannel::HttpNetwork);
    let grants = [grant(&http, "/upload")];
    let mut invalid = [
        http.clone(),
        http.clone(),
        http.clone(),
        http.clone(),
        http.clone(),
        http.clone(),
    ];
    invalid[0].work = WorkUid("other-work".into());
    invalid[1].run = RunId::new("other-run");
    invalid[1].attempt.run = invalid[1].run.clone();
    invalid[2].attempt.generation = Generation(2);
    invalid[3].policy_revision = PolicyRevision(2);
    invalid[4].destination = destination("https://example.test/uploader", "workspace");
    invalid[5].destination.data_scope = "other-scope".into();
    for request in invalid {
        assert_eq!(
            gate.admit(&request, &local, &grants, 1),
            EgressDecision::Denied(EgressReason::NoCurrentGrant)
        );
    }
    assert_eq!(
        gate.admit(&http, &local, &grants, 100),
        EgressDecision::Denied(EgressReason::NoCurrentGrant)
    );

    let mcp = egress_request(EgressChannel::McpServer {
        server_name: "registered".into(),
    });
    let mcp_grant = grant(&mcp, "/upload");
    let unknown_mcp = egress_request(EgressChannel::McpServer {
        server_name: "unknown".into(),
    });
    assert_eq!(
        gate.admit(&unknown_mcp, &local, std::slice::from_ref(&mcp_grant), 1),
        EgressDecision::Denied(EgressReason::NoCurrentGrant)
    );
    assert_eq!(
        gate.admit(&mcp, &local, &[mcp_grant], 1),
        EgressDecision::Allowed
    );

    for url in [
        "https:///upload",
        "https://name@example.test/upload",
        "https://example.test:443@example.test/upload",
        "https://example.test\n/upload",
        "https://example.test:0/upload",
        "https://example.test:0443/upload",
        "https://example.test./upload",
        "https://127.1/upload",
        "https://0x7f000001/upload",
        "https://example.test/upload/../private",
        "https://example.test/upload%2fprivate",
        "ftp://example.test/upload",
        "//example.test/upload",
    ] {
        assert!(
            EgressDestination::from_http_url(url, "workspace").is_err(),
            "{url}"
        );
    }
}

#[test]
fn work_d4_ac04_redirect_forces_reauth_with_zero_next_hop_and_authorized_runs_once() {
    let mut request = egress_request(EgressChannel::HttpNetwork);
    request.destination.scheme = "HTTPS".into();
    request.destination.host = "EXAMPLE.TEST".into();
    let grants = [grant(&request, "/upload")];
    let sent = Cell::new(0);
    let redirected = Cell::new(0);
    let mut gate = EgressGate::default();
    let (receipt, ()) = gate
        .execute(&request, &[], &grants, 1, |target| {
            assert_eq!(
                (target.scheme.as_str(), target.host.as_str(), target.port),
                ("https", "example.test", 443)
            );
            sent.set(sent.get() + 1);
        })
        .unwrap();
    assert_eq!(
        gate.execute(&request, &[], &grants, 1, |_| sent.set(sent.get() + 1))
            .unwrap_err(),
        EgressDecision::Denied(EgressReason::AlreadyDispatched)
    );
    assert_eq!(sent.get(), 1);

    for (url, scope) in [
        ("https://elsewhere.test/upload/next", "workspace"),
        ("http://example.test:443/upload/next", "workspace"),
        ("https://example.test:8443/upload/next", "workspace"),
        ("https://example.test/upload/next", "different-scope"),
    ] {
        let mut next = request.clone();
        next.destination = destination(url, scope);
        let all_grants = [grants[0].clone(), grant(&next, "/upload")];
        let expected = EgressDecision::ReauthRequired {
            original: destination("https://example.test/upload/private-marker", "workspace"),
            next_hop: next.destination.clone(),
            reason: EgressReason::RedirectDestinationChanged,
        };
        assert_eq!(
            gate.check_redirect_hop(&receipt, &next, &all_grants, 2),
            expected
        );
        assert_eq!(
            gate.execute_redirect_hop(&receipt, &next, &all_grants, 2, |_| {
                redirected.set(redirected.get() + b"private-body".len());
            })
            .unwrap_err(),
            expected
        );
    }
    assert_eq!(redirected.get(), 0);

    let mut next = request.clone();
    next.destination = destination("https://example.test/upload/next", "workspace");
    assert_eq!(
        gate.check_redirect_hop(&receipt, &next, &[], 2),
        EgressDecision::Denied(EgressReason::NoCurrentGrant)
    );
    assert_eq!(
        gate.check_redirect_hop(&receipt, &next, &grants, 100),
        EgressDecision::Denied(EgressReason::NoCurrentGrant)
    );
    assert_eq!(
        gate.check_redirect_hop(&receipt, &next, &grants, 2),
        EgressDecision::Allowed
    );
    next.destination = destination("https://example.test/uploader", "workspace");
    assert!(matches!(
        gate.check_redirect_hop(&receipt, &next, &grants, 2),
        EgressDecision::ReauthRequired {
            reason: EgressReason::RedirectOutsideGrant,
            ..
        }
    ));
    for entry in gate.audit_log() {
        assert!(!entry.contains("private-marker"));
        assert!(!entry.contains("private-body"));
        assert!(!entry.contains("different-scope"));
        assert!(kiana_json::parse(entry).is_ok());
    }
}

fn ledger_request(binding: &ApprovalBindingV3, revision: WorkRevision) -> LedgerRequest {
    LedgerRequest {
        work_uid: binding.work.clone(),
        caller: ConversationId("owner".into()),
        expected: revision,
    }
}

fn new_run(
    ledger: &mut DurableWorkLedgerV3,
    binding: &ApprovalBindingV3,
    revision: WorkRevision,
) -> WorkRevision {
    let request = ledger_request(binding, revision);
    ledger
        .commit(
            revision,
            LedgerChange::BeginTopLevelRun {
                request,
                run_id: binding.run.clone(),
            },
        )
        .unwrap()
        .revision
}

fn start(ledger: &mut DurableWorkLedgerV3, binding: &ApprovalBindingV3) -> WorkRevision {
    let request = ledger_request(binding, WorkRevision::ZERO);
    let created = ledger
        .commit(
            request.expected,
            LedgerChange::CreateWork {
                owner: request.caller.clone(),
                request,
                detached: false,
            },
        )
        .unwrap();
    new_run(ledger, binding, created.revision)
}

fn snapshot(ledger: &DurableWorkLedgerV3) -> LedgerSnapshot {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(ledger.snapshot())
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

fn grant_approval(
    engine: &mut ApprovalRecoveryEngine<'_>,
    request: LedgerRequest,
    binding: &ApprovalBindingV3,
) -> ApprovalToken {
    let pending = engine
        .begin_approval(request, binding.clone(), Deadline(100))
        .unwrap();
    engine
        .decide(
            &pending.approval_id,
            pending.decision_seq,
            Decision::ApproveOnce,
            1,
        )
        .unwrap()
        .into_token()
        .unwrap()
}

fn audit_events(snapshot: &LedgerSnapshot) -> Vec<Value> {
    snapshot
        .journal
        .iter()
        .filter_map(|entry| {
            let LedgerEvent::Change {
                change: LedgerChange::RecordAuditEvent { event, .. },
            } = &entry.event
            else {
                return None;
            };
            Some(kiana_json::parse(event).unwrap())
        })
        .collect()
}

#[test]
fn work_d4_ac06_interrupt_clears_pending_invalidates_old_token_across_resume() {
    let old = binding("first-run", 1);
    let resumed = binding("resumed-run", 2);
    let mut ledger = DurableWorkLedgerV3::in_process("interrupt");
    let revision = start(&mut ledger, &old);
    let mut lifecycle = ledger.clone();
    let mut engine = ApprovalRecoveryEngine::new(&mut ledger);

    let token = grant_approval(&mut engine, ledger_request(&old, revision), &old);
    let revision = snapshot(&lifecycle).works[&old.work].revision;
    let admitted_token = grant_approval(&mut engine, ledger_request(&old, revision), &old);
    let cancelled_effect = engine
        .consume(
            admitted_token,
            &current(&old),
            2,
            EffectReconciliationClass::ReplayableIdempotent {
                effect_key: "cancelled-effect".into(),
            },
        )
        .unwrap();
    let mut other_attempt = old.clone();
    other_attempt.attempt.attempt = AttemptNo(2);
    let waiting: Vec<_> = [&old, &other_attempt]
        .into_iter()
        .map(|binding| {
            let revision = snapshot(&lifecycle).works[&binding.work].revision;
            engine
                .begin_approval(
                    ledger_request(binding, revision),
                    binding.clone(),
                    Deadline(100),
                )
                .unwrap()
        })
        .collect();

    let cancel = CancellationToken::new();
    let waiter = cancel.child_token();
    let revision = snapshot(&lifecycle).works[&old.work].revision;
    lifecycle
        .commit(
            revision,
            LedgerChange::FinishTopLevelRun {
                request: ledger_request(&old, revision),
                terminal: RunTerminalProjection {
                    run_id: old.run.clone(),
                    outcome: RunTerminalOutcome::Cancelled,
                },
            },
        )
        .unwrap();
    let receipts = engine
        .on_task_interrupt(&old.work, &old.run, &old.attempt, &cancel)
        .unwrap();
    assert!(waiter.is_cancelled());
    assert_eq!(receipts.len(), waiting.len());
    for pending in waiting {
        assert!(engine.pending_summary(&pending.approval_id).is_none());
        assert!(receipts.iter().any(|receipt| {
            receipt.approval_id == pending.approval_id
                && Some(receipt.decision_seq) == pending.decision_seq.next()
                && receipt.decision == Decision::Cancel
        }));
    }
    assert_eq!(
        engine
            .on_task_interrupt(&old.work, &old.run, &old.attempt, &cancel)
            .unwrap()
            .len(),
        0
    );
    assert!(matches!(
        engine.consume(
            token.clone(),
            &current(&old),
            2,
            EffectReconciliationClass::RequiresUserAdjudication
        ),
        Err(RecoveryError::Admission(AdmissionError::Denied(
            DenyReason::RunInactive
        )))
    ));
    assert!(
        engine
            .execute_effect(&cancelled_effect, &current(&old), &cancel, |_, _| {
                panic!("cancelled execution started");
            })
            .is_err()
    );
    let revision = snapshot(&lifecycle).works[&old.work].revision;
    let revision = new_run(&mut lifecycle, &resumed, revision);
    assert!(
        engine
            .consume(
                token,
                &current(&resumed),
                2,
                EffectReconciliationClass::RequiresUserAdjudication
            )
            .is_err()
    );
    let new_token = grant_approval(&mut engine, ledger_request(&resumed, revision), &resumed);
    let key = engine
        .consume(
            new_token,
            &current(&resumed),
            2,
            EffectReconciliationClass::RequiresUserAdjudication,
        )
        .unwrap();
    let executed = Cell::new(0);
    engine
        .execute_effect(
            &key,
            &current(&resumed),
            &CancellationToken::new(),
            |_, _| {
                executed.set(executed.get() + 1);
                EffectOutcome::Applied
            },
        )
        .unwrap();
    assert!(
        engine
            .execute_effect(
                &key,
                &current(&resumed),
                &CancellationToken::new(),
                |_, _| {
                    panic!("consumed execution permit was reused");
                }
            )
            .is_err()
    );
    assert_eq!(executed.get(), 1);
    drop(engine);

    let mut target = Target::default();
    target.effects.insert(
        Digest::from_bytes(b"cancelled-effect").0,
        TargetEffectState::Absent,
    );
    let interrupted = snapshot(&lifecycle);
    let journal = EffectJournal::from_snapshot(&interrupted).unwrap();
    {
        let mut engine = ApprovalRecoveryEngine::new(&mut ledger);
        engine.set_reconciler(&mut target);
        engine.recover_after_crash(&interrupted, &journal).unwrap();
        let effect = engine.journal().get(&cancelled_effect).unwrap();
        assert_eq!(effect.state, EffectState::PendingUserDecision);
        assert_eq!(effect.execution_count, 0);
    }
    assert!(target.replays.is_empty());
}

#[derive(Default)]
struct Target {
    effects: BTreeMap<String, TargetEffectState>,
    probes: BTreeMap<String, u64>,
    replays: BTreeMap<String, u64>,
}

impl EffectReconciler for Target {
    fn probe(&mut self, effect_key: &str) -> TargetEffectState {
        *self.probes.entry(effect_key.into()).or_default() += 1;
        self.effects
            .get(effect_key)
            .copied()
            .unwrap_or(TargetEffectState::Unknown)
    }

    fn replay(&mut self, effect_key: &str) -> EffectOutcome {
        assert_eq!(self.effects[effect_key], TargetEffectState::Absent);
        *self.replays.entry(effect_key.into()).or_default() += 1;
        self.effects
            .insert(effect_key.into(), TargetEffectState::Applied);
        EffectOutcome::Applied
    }
}

#[test]
fn work_d4_ac06_crash_after_consume_reconciles_without_blind_second_execution() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let binding = binding("run-before-crash", u64::MAX);
    let mut ledger = DurableWorkLedgerV3::new(root, "recovery");
    start(&mut ledger, &binding);
    let reader = ledger.clone();
    let next_request =
        |ledger| ledger_request(&binding, snapshot(ledger).works[&binding.work].revision);
    let mut target = Target::default();
    let already_applied = Digest::from_bytes(b"already-applied").0;
    let confirmed_absent = Digest::from_bytes(b"confirmed-absent").0;
    target
        .effects
        .insert(confirmed_absent.clone(), TargetEffectState::Absent);
    let mut audit_keys = Vec::new();
    let mut token_ids = Vec::new();
    let pending_id;
    let unused_token;
    {
        let mut engine = ApprovalRecoveryEngine::new(&mut ledger);
        let cancel = CancellationToken::new();
        for (class, dispatch, expected_state, expected_count) in [
            (
                EffectReconciliationClass::ReplayableIdempotent {
                    effect_key: "already-applied".into(),
                },
                true,
                EffectState::Committed,
                1,
            ),
            (
                EffectReconciliationClass::ReplayableIdempotent {
                    effect_key: "confirmed-absent".into(),
                },
                false,
                EffectState::Committed,
                1,
            ),
            (
                EffectReconciliationClass::RequiresUserAdjudication,
                true,
                EffectState::PendingUserDecision,
                1,
            ),
            (
                EffectReconciliationClass::Compensatable {
                    compensation_id: "registered".into(),
                },
                true,
                EffectState::Compensated,
                1,
            ),
            (
                EffectReconciliationClass::Compensatable {
                    compensation_id: "uncertain".into(),
                },
                true,
                EffectState::PendingUserDecision,
                1,
            ),
        ] {
            let token = grant_approval(&mut engine, next_request(&reader), &binding);
            token_ids.push(token.id.as_str().to_owned());
            let key = engine.consume(token, &current(&binding), 2, class).unwrap();
            let committed = snapshot(&reader);
            assert!(audit_events(&committed).iter().any(|event| {
                event["kind"] == "work_d4.approval_consumed"
                    && event["effect"]["effectKey"] == key
                    && event["effect"]["state"] == "admitted"
            }));
            if dispatch {
                engine
                    .execute_effect(&key, &current(&binding), &cancel, |target_key, _| {
                        target
                            .effects
                            .insert(target_key.into(), TargetEffectState::Applied);
                        EffectOutcome::Unknown
                    })
                    .unwrap();
            }
            audit_keys.push((key, expected_state, expected_count));
        }
        unused_token = grant_approval(&mut engine, next_request(&reader), &binding);
        token_ids.push(unused_token.id.as_str().to_owned());
        pending_id = engine
            .begin_approval(next_request(&reader), binding.clone(), Deadline(100))
            .unwrap();
    }

    let compensated = Cell::new(0);
    let uncertain_compensation = Cell::new(0);
    let mut reopened = DurableWorkLedgerV3::new(root, "recovery");
    let pre_crash = snapshot(&reopened);
    let journal = EffectJournal::from_snapshot(&pre_crash).unwrap();
    {
        let mut engine = ApprovalRecoveryEngine::new(&mut reopened);
        engine.set_reconciler(&mut target);
        engine.register_compensation("registered", |_| {
            compensated.set(compensated.get() + 1);
            EffectOutcome::Applied
        });
        engine.register_compensation("uncertain", |_| {
            uncertain_compensation.set(uncertain_compensation.get() + 1);
            EffectOutcome::Unknown
        });
        engine.recover_after_crash(&pre_crash, &journal).unwrap();
        assert!(engine.pending_summary(&pending_id.approval_id).is_none());
        assert!(matches!(
            engine.consume(
                unused_token,
                &current(&binding),
                3,
                EffectReconciliationClass::RequiresUserAdjudication
            ),
            Err(RecoveryError::Admission(AdmissionError::InvalidToken))
        ));
        for (key, state, count) in &audit_keys {
            let entry = engine.journal().get(key).unwrap();
            assert_eq!((&entry.state, &entry.execution_count), (state, count));
            assert_eq!(entry.attempt.generation, Generation(u64::MAX));
        }

        let recovered = snapshot(&reader);
        let recovered_journal = EffectJournal::from_snapshot(&recovered).unwrap();
        engine
            .recover_after_crash(&recovered, &recovered_journal)
            .unwrap();
        assert_eq!(&recovered_journal, engine.journal());
    }
    assert_eq!(compensated.get(), 1);
    assert_eq!(uncertain_compensation.get(), 1);
    assert_eq!(
        target.probes,
        BTreeMap::from([(already_applied, 1), (confirmed_absent.clone(), 1)])
    );
    assert_eq!(target.replays, BTreeMap::from([(confirmed_absent, 1)]));

    let latest = snapshot(&reopened);
    let audit = audit_events(&latest);
    let expires: Vec<_> = audit
        .iter()
        .filter(|event| {
            event["kind"] == "work_d4.approval_decided" && event["decision"] == "expire"
        })
        .collect();
    assert_eq!(expires.len(), 1);
    assert_eq!(expires[0]["approvalId"], pending_id.approval_id.as_str());
    assert_eq!(
        expires[0]["decisionSeq"].as_u64(),
        pending_id.decision_seq.next().map(|seq| seq.0)
    );
    assert!(
        audit
            .iter()
            .any(|event| event["reason"] == "user_adjudication_required")
    );

    let journal = EffectJournal::from_snapshot(&latest)
        .unwrap()
        .canonical_json();
    assert!(kiana_json::parse(&journal).is_ok());
    for secret in token_ids.iter().map(String::as_str).chain([
        "payload-should-stay-private",
        "already-applied",
        "confirmed-absent",
    ]) {
        assert!(!journal.contains(secret));
        assert!(
            audit
                .iter()
                .all(|event| !kiana_json::stringify(event).contains(secret))
        );
    }
}
