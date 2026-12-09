use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use kiana_ai::types::Tool;
use kiana_evals::work_d1::WorkspaceDigest;
use kiana_evals::work_d2::compiler::{
    AttestationError, CapacityLimits, CompileError, CompileInput, ContextCompilerAdapter,
    EpochState, Fact, FinalizedContext, HistoryItem, PrefixInput, ProviderCodec, ProviderEnvelope,
    Scoped, StrategyHistory, Turn, compile, verify_send_attestation,
};
use kiana_evals::work_d2::concord::{
    ArchivedSources, ConcordState, FileState, ReconcileError, ReconcileMetrics, ReconciledView,
    TrustedFileSnapshot, apply_reconcile_atomically, reconcile,
};
use kiana_evals::work_d2::{
    AuthorityDigest, CompletionCap, ContextEpoch, ContextStrategy, DependencyChange,
    EffectiveThinking, EvidenceRevision, InputStamp, InvalidReason, ModelTierProfile,
    PhysicalEndpointId,
};
use kiana_session::work_d0::extensions as d0;
use kiana_session::work_d0::intent::{GoalContract, IntentChange, IntentEdit, VersionedClause};
use kiana_session::work_d0::observation::{LineRange, Observation, SourceDep, WorkPath};
use kiana_session::work_d0::{
    ClauseId, ConfirmationRef, Digest, EvidenceRef, ObservationId, WorkRevision, WorkUid,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

struct Fixture {
    root: tempfile::TempDir,
    work: WorkUid,
    workspace: WorkspaceDigest,
    authority: AuthorityDigest,
    endpoint: PhysicalEndpointId,
}

impl Fixture {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
            work: WorkUid::new("active-work").unwrap(),
            workspace: WorkspaceDigest::from_bytes(b"workspace"),
            authority: AuthorityDigest::from_bytes(b"read-only"),
            endpoint: PhysicalEndpointId::new("test-endpoint").unwrap(),
        }
    }

    fn path(&self, path: &str) -> WorkPath {
        WorkPath::normalize(self.root.path(), Path::new(path)).unwrap()
    }

    fn snapshot<'a>(
        &'a self,
        files: &'a BTreeMap<WorkPath, FileState<'a>>,
    ) -> TrustedFileSnapshot<'a> {
        TrustedFileSnapshot {
            work: &self.work,
            workspace: &self.workspace,
            authority: &self.authority,
            files,
        }
    }

    fn scoped<T>(&self, value: T) -> Scoped<T> {
        Scoped {
            work: self.work.clone(),
            dependencies: Vec::new(),
            value,
        }
    }

    fn prefix<'a>(
        &'a self,
        system_prefix: &'a str,
        objective: &'a str,
        goal: &'a GoalContract,
        authorized_tools: &'a [Tool],
    ) -> PrefixInput<'a> {
        PrefixInput {
            work: &self.work,
            authority: &self.authority,
            system_prefix,
            authorized_tools,
            objective,
            goal,
        }
    }

    fn profile(&self, context_window: u64, completion: CompletionCap) -> ModelTierProfile {
        ModelTierProfile {
            endpoint: self.endpoint.clone(),
            thinking: EffectiveThinking::Low,
            admitted: BTreeSet::from([ContextStrategy::C1Masking]),
            context_window,
            completion,
            max_thinking_reserve: 30,
            min_visible_output: 20,
        }
    }

    fn input<'a>(
        &'a self,
        prefix: &'a EpochState,
        evidence: &'a ReconciledView,
        required_evidence: &'a BTreeSet<ObservationId>,
    ) -> CompileInput<'a> {
        CompileInput {
            prefix,
            evidence,
            endpoint: &self.endpoint,
            profile: None,
            fallback_limits: None,
            requested_strategy: ContextStrategy::C1Masking,
            facts: &[],
            history: &[],
            strategy_history: None,
            recent_turns: &[],
            current_user_input: "",
            unresolved_failures: &[],
            pending_items: &[],
            attachments: &[],
            required_evidence,
        }
    }
}

// 测试使用完整规范字节长度作为计量单位，额外的 17 个单位模拟端点消息框架。
struct Codec {
    known: bool,
}

impl ProviderCodec for Codec {
    fn render(&self, envelope: &ProviderEnvelope<'_>) -> Result<String, CompileError> {
        let rendered = envelope.canonical_json();
        assert!(rendered.starts_with(&format!("{{\"zoneA\":{},", envelope.zone_a_bytes())));
        Ok(rendered)
    }

    fn input_tokens(&self, rendered: &str) -> Option<u64> {
        self.known.then_some(rendered.len() as u64 + 17)
    }
}

const CODEC: Codec = Codec { known: true };

fn id(value: &str) -> ObservationId {
    ObservationId::new(value).unwrap()
}

fn observation(work: &WorkUid, name: &str, deps: Vec<SourceDep>) -> Observation {
    Observation {
        id: id(name),
        work: work.clone(),
        deps,
        raw: EvidenceRef {
            id: format!("raw-{name}"),
            work: work.clone(),
            sha256: Digest::from_bytes(name.as_bytes()),
            byte_len: name.len() as u64,
            media_type: None,
        },
        archive: None,
        historical: false,
    }
}

fn dep(path: WorkPath, old: &[u8], range: LineRange) -> SourceDep {
    SourceDep {
        path,
        sha256: Digest::from_bytes(old),
        range,
    }
}

fn lines(start: u32, end: u32) -> LineRange {
    LineRange::new(start, end).unwrap()
}

fn tool(name: &str) -> Tool {
    Tool {
        name: name.into(),
        description: format!("tool description {name}"),
        parameters: json!({"type": "object", "properties": {"test": {"type": "string"}}}),
        constrained_sampling: None,
    }
}

fn add_clause(goal: &mut GoalContract, clause: VersionedClause, confirmation: &str) {
    goal.apply_change(IntentChange {
        expected: goal.revision(),
        confirmation: ConfirmationRef::new(confirmation).unwrap(),
        edit: IntentEdit::Add { clause },
    })
    .unwrap();
}

fn rendered(context: &FinalizedContext) -> String {
    context
        .with_attestation(&context.context().stamp, str::to_owned)
        .unwrap()
}

fn wire(context: &FinalizedContext) -> Value {
    serde_json::from_str(&rendered(context)).unwrap()
}

#[test]
fn work_d2_compiler_same_epoch_prefix_byte_identical_no_cross_work_canary_and_attestation_blocks_send()
 {
    let fixture = Fixture::new();
    let other = WorkUid::new("other-work").unwrap();
    let revoked = fixture.path("private.rs");
    let mut state = ConcordState::new(
        fixture.work.clone(),
        EvidenceRevision(5),
        9,
        [
            observation(&fixture.work, "live", vec![]),
            observation(
                &fixture.work,
                "revoked",
                vec![dep(revoked.clone(), b"secret", LineRange::WholeFile)],
            ),
            observation(&other, "cross-work-canary-observation", vec![]),
        ],
    )
    .unwrap();
    let files = BTreeMap::from([(revoked, FileState::PermissionRevoked)]);
    let evidence = apply_reconcile_atomically(
        &mut state,
        &ArchivedSources::new(),
        fixture.snapshot(&files),
    )
    .unwrap();

    let mut goal = GoalContract::default();
    let objective = "  Objective with \"quotes\" \n and 中文  ";
    let must = "  retain this  ";
    let must_not = "  never rewrite\n this constraint  ";
    add_clause(
        &mut goal,
        VersionedClause::Clause {
            id: ClauseId::new("must").unwrap(),
            text: must.into(),
        },
        "must-confirmation",
    );
    add_clause(
        &mut goal,
        VersionedClause::MustNot {
            id: ClauseId::new("must-not").unwrap(),
            text: must_not.into(),
        },
        "must-not-confirmation",
    );
    let tools = [tool("z_search"), tool("a_read")];
    let mut epoch = EpochState::new(
        ContextEpoch(7),
        fixture.prefix("fixed system", objective, &goal, &tools),
    )
    .unwrap();
    let prefix_bytes = epoch.prefix_bytes().to_owned();
    let first_user = "  first input\n verbatim 中文  ";
    let next_user = "\tsecond input\n  ";
    let profile = fixture.profile(20_000, CompletionCap::Independent(80));
    let required = BTreeSet::from([id("live")]);
    let archived_tool = fixture.scoped(HistoryItem::ToolExchange {
        call_id: "tool-call-1".into(),
        tool: "a_read".into(),
        arguments: json!({"name": "safe.txt"}),
        result: json!({"data": "old raw payload"}),
        archive: id("live"),
    });
    let foreign_turn = Scoped {
        work: other.clone(),
        dependencies: vec![],
        value: HistoryItem::Turn(Turn::Assistant("cross-work-canary-history".into())),
    };
    let stale_turn = Scoped {
        dependencies: vec![id("revoked")],
        ..fixture.scoped(HistoryItem::Turn(Turn::Assistant(
            "stale raw payload".into(),
        )))
    };
    let history = [archived_tool, foreign_turn.clone()];
    let recent = [foreign_turn, stale_turn];
    let attachments = [
        Scoped {
            work: other.clone(),
            dependencies: vec![],
            value: "cross-work-canary-attachment".into(),
        },
        fixture.scoped("owned Work attachment".into()),
    ];
    let pending = [fixture.scoped("pending item".into())];
    let failures = [fixture.scoped("unresolved failure".into())];
    let mut facts: Vec<_> = (0..35)
        .rev()
        .map(|number| {
            fixture.scoped(Fact::ModifiedPath(
                fixture.path(&format!("path-{number:02}")),
            ))
        })
        .collect();
    facts.extend([
        Scoped {
            work: other,
            dependencies: vec![],
            value: Fact::FailedAttempt("cross-work-canary-fact".into()),
        },
        fixture.scoped(Fact::ExitCode {
            attempt: "attempt-a".into(),
            code: 7,
        }),
        fixture.scoped(Fact::FailedAttempt("attempt-a".into())),
        fixture.scoped(Fact::VerificationVersion("verification-v2".into())),
    ]);
    let candidate = [fixture.scoped(HistoryItem::Turn(Turn::Assistant(
        "admitted candidate history".into(),
    )))];
    let cancel = CancellationToken::new();
    let fallback_limits = CapacityLimits::from(&profile);
    let compile_turn = |epoch: &EpochState, current_user_input: &str, profile| {
        compile(
            &CompileInput {
                profile,
                fallback_limits: Some(fallback_limits),
                requested_strategy: ContextStrategy::C2ReFold,
                strategy_history: Some(StrategyHistory {
                    strategy: ContextStrategy::C2ReFold,
                    entries: &candidate,
                    fold_boundary: Some(3),
                }),
                facts: &facts,
                history: &history,
                recent_turns: &recent,
                current_user_input,
                unresolved_failures: &failures,
                pending_items: &pending,
                attachments: &attachments,
                ..fixture.input(epoch, &evidence, &required)
            },
            &CODEC,
            &cancel,
        )
        .unwrap()
    };

    let first = compile_turn(&epoch, first_user, Some(&profile));
    let reversed = [tools[1].clone(), tools[0].clone()];
    assert_eq!(
        epoch
            .update(fixture.prefix("fixed system", objective, &goal, &reversed))
            .unwrap(),
        ContextEpoch(7),
    );
    let next = compile_turn(&epoch, next_user, None);
    assert_eq!(epoch.prefix_bytes(), prefix_bytes);
    assert_eq!(first.context().prefix_digest, next.context().prefix_digest);
    assert_eq!(
        first.context().prefix_digest,
        Digest::from_bytes(prefix_bytes.as_bytes())
    );
    assert_eq!(first.context().strategy, ContextStrategy::C1Masking);
    assert_eq!(next.context().strategy, ContextStrategy::C1Masking);
    assert_ne!(
        first.context().envelope_digest,
        next.context().envelope_digest
    );
    for response in [&first, &next] {
        let encoded = rendered(response);
        assert!(encoded.starts_with(&format!("{{\"zoneA\":{prefix_bytes},")));
        assert!(!encoded.contains("cross-work-canary"));
        assert!(!encoded.contains("stale raw payload"));
        assert!(!encoded.contains("old raw payload"));
        assert!(!encoded.contains("admitted candidate history"));
        assert_eq!(
            response.context().envelope_digest,
            Digest::from_bytes(encoded.as_bytes())
        );
        assert_eq!(response.context().included, [id("live")]);
        assert_eq!(response.context().excluded, [id("revoked")]);
    }
    let first_wire = wire(&first);
    assert_eq!(first_wire["zoneA"]["tools"][0]["name"], "a_read");
    assert_eq!(first_wire["zoneA"]["tools"][1]["name"], "z_search");
    assert_eq!(first_wire["zoneA"]["goal"]["objective"], objective);
    assert_eq!(first_wire["zoneA"]["goal"]["must"][0]["text"], must);
    assert_eq!(first_wire["zoneA"]["goal"]["mustNot"][0]["text"], must_not);
    assert_eq!(first_wire["zoneB"]["modifiedPaths"]["items"][0], "path-00");
    assert_eq!(first_wire["zoneB"]["modifiedPaths"]["cursor"], 32);
    assert_eq!(first_wire["zoneB"]["modifiedPaths"]["omitted"], 3);
    assert_eq!(
        first_wire["zoneB"]["exitCodes"]["items"][0],
        json!(["attempt-a", 7])
    );
    assert_eq!(
        first_wire["zoneB"]["failedAttempts"]["items"][0],
        "attempt-a"
    );
    assert_eq!(
        first_wire["zoneB"]["verificationVersions"]["items"][0],
        "verification-v2"
    );
    assert_eq!(first_wire["zoneC"]["entries"][0]["callId"], "tool-call-1");
    assert_eq!(
        first_wire["zoneC"]["entries"][0]["result"]["kind"],
        "archived"
    );
    assert_eq!(
        first_wire["zoneD"]["suppressed"]["revoked"],
        "permission_revoked"
    );
    assert_eq!(first_wire["zoneD"]["currentUserInput"], first_user);
    assert_eq!(wire(&next)["zoneD"]["currentUserInput"], next_user);
    assert_eq!(
        first_wire["zoneD"]["unresolvedFailures"][0],
        "unresolved failure"
    );
    assert_eq!(first_wire["zoneD"]["pendingItems"][0], "pending item");
    assert_eq!(first_wire["workAttachments"][0], "owned Work attachment");

    let mut admitted = profile.clone();
    admitted.admitted.insert(ContextStrategy::C2ReFold);
    let selected = compile_turn(&epoch, next_user, Some(&admitted));
    assert_eq!(selected.context().strategy, ContextStrategy::C2ReFold);
    assert_eq!(selected.context().fold_boundary, Some(3));
    assert!(rendered(&selected).contains("admitted candidate history"));
    let mut wrong_endpoint = admitted.clone();
    wrong_endpoint.endpoint = PhysicalEndpointId::new("different-endpoint").unwrap();
    let selected = compile_turn(&epoch, next_user, Some(&wrong_endpoint));
    assert_eq!(selected.context().strategy, ContextStrategy::C1Masking);

    let stamp = InputStamp {
        work: fixture.work.clone(),
        intent: goal.revision(),
        evidence: state.revision(),
        workspace: fixture.workspace.clone(),
        epoch: epoch.epoch(),
        authority: fixture.authority.clone(),
    };
    type ChangeStamp = fn(&mut InputStamp);
    let fields: [(&str, ChangeStamp); 6] = [
        ("work", |stamp| stamp.work.0.push('2')),
        ("intent", |stamp| stamp.intent.0 += 1),
        ("evidence", |stamp| stamp.evidence.0 += 1),
        ("workspace", |stamp| {
            stamp.workspace = WorkspaceDigest::from_bytes(b"new")
        }),
        ("epoch", |stamp| stamp.epoch.0 += 1),
        ("authority", |stamp| {
            stamp.authority = AuthorityDigest::from_bytes(b"new")
        }),
    ];
    let sends = Cell::new(0);
    let dispatches = Cell::new(0);
    for (field, change) in fields {
        let mut current = stamp.clone();
        change(&mut current);
        let expected = Err(AttestationError::Mismatch { field });
        assert_eq!(verify_send_attestation(next.context(), &current), expected);
        assert_eq!(
            next.with_attestation(&current, |_| sends.set(sends.get() + 1)),
            expected
        );
        assert_eq!(
            next.with_attestation(&current, |_| dispatches.set(dispatches.get() + 1)),
            expected
        );
    }
    assert_eq!(sends.get(), 0);
    assert_eq!(dispatches.get(), 0);
    next.with_attestation(&stamp, |_| sends.set(sends.get() + 1))
        .unwrap();
    assert_eq!(sends.get(), 1);

    let adapter = ContextCompilerAdapter {
        input: CompileInput {
            profile: Some(&profile),
            ..fixture.input(&epoch, &evidence, &required)
        },
        work_revision: WorkRevision(19),
        codec: &CODEC,
    };
    let handle = d0::CompileInput {
        work: &fixture.work,
        intent_revision: goal.revision(),
        work_revision: WorkRevision(19),
        observation_ids: &[id("revoked"), id("live"), id("live")],
        token_budget: 20_000,
    };
    let projected = d0::ContextCompiler::compile(&adapter, handle, &cancel).unwrap();
    assert_eq!(projected.included, [id("live")]);
    assert_eq!(projected.excluded, [id("revoked")]);
    assert!(matches!(
        d0::ContextCompiler::compile(
            &adapter,
            d0::CompileInput {
                token_budget: 1,
                ..handle
            },
            &cancel,
        ),
        Err(d0::CompileError::BudgetExceeded { limit: 1, .. }),
    ));
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert_eq!(
        d0::ContextCompiler::compile(&adapter, handle, &cancelled),
        Err(d0::CompileError::Cancelled)
    );

    let new_authority = AuthorityDigest::from_bytes(b"new permissions");
    assert_eq!(
        epoch
            .update(PrefixInput {
                authority: &new_authority,
                ..fixture.prefix("fixed system", objective, &goal, &tools)
            })
            .unwrap(),
        ContextEpoch(8)
    );
    assert_eq!(
        epoch
            .update(PrefixInput {
                authority: &new_authority,
                ..fixture.prefix("updated system", objective, &goal, &tools)
            })
            .unwrap(),
        ContextEpoch(9)
    );
    add_clause(
        &mut goal,
        VersionedClause::Clause {
            id: ClauseId::new("new-clause").unwrap(),
            text: "confirmed update".into(),
        },
        "new-confirmation",
    );
    assert_eq!(
        epoch
            .update(PrefixInput {
                authority: &new_authority,
                ..fixture.prefix("updated system", objective, &goal, &tools)
            })
            .unwrap(),
        ContextEpoch(10)
    );
}

#[test]
fn work_d2_compiler_enforces_independent_and_shared_completion_caps_with_zero_overflow_send() {
    let fixture = Fixture::new();
    let cancel = CancellationToken::new();
    let goal = GoalContract::default();
    let tools = [tool("fixture_tool")];
    let prefix = EpochState::new(
        ContextEpoch(1),
        fixture.prefix("system instructions", "preserve every byte", &goal, &tools),
    )
    .unwrap();
    let state = ConcordState::new(fixture.work.clone(), EvidenceRevision(3), 4, []).unwrap();
    let evidence = reconcile(
        state.scoped_evidence(&ArchivedSources::new()),
        fixture.snapshot(&BTreeMap::new()),
    )
    .unwrap();
    let attachments = [fixture.scoped("required attachment bytes".into())];
    let required = BTreeSet::new();
    let current = "  required user input\n \"quoted\"  ";
    let run = |profile: &ModelTierProfile, codec: &dyn ProviderCodec| {
        compile(
            &CompileInput {
                profile: Some(profile),
                current_user_input: current,
                attachments: &attachments,
                ..fixture.input(&prefix, &evidence, &required)
            },
            codec,
            &cancel,
        )
    };
    let mut profile = fixture.profile(20_000, CompletionCap::Independent(50));
    let baseline = run(&profile, &CODEC).unwrap();
    let used = baseline.input_tokens();
    assert_eq!(used, rendered(&baseline).len() as u64 + 17);
    let payload = wire(&baseline);
    assert_eq!(
        payload["replyReserve"],
        json!({"thinking": 30, "visible": 20})
    );
    assert_eq!(payload["workAttachments"][0], "required attachment bytes");
    assert_eq!(payload["zoneA"]["tools"][0]["name"], "fixture_tool");
    profile.context_window = used;
    assert!(run(&profile, &CODEC).is_ok());

    let sends = Cell::new(0);
    for (window, cap) in [
        (used, CompletionCap::Independent(49)),
        (used, CompletionCap::Independent(29)),
        (used, CompletionCap::Independent(0)),
        (used - 1, CompletionCap::Independent(50)),
        (used + 50, CompletionCap::Shared(used + 49)),
        (used + 49, CompletionCap::Shared(used + 50)),
        (used + 50, CompletionCap::Shared(0)),
    ] {
        profile.context_window = window;
        profile.completion = cap;
        let attempt = run(&profile, &CODEC).map(|compiled| {
            compiled
                .with_attestation(&compiled.context().stamp, |_| sends.set(sends.get() + 1))
                .unwrap();
        });
        assert!(matches!(
            attempt,
            Err(CompileError::CapacityExceeded { .. })
        ));
    }
    assert_eq!(sends.get(), 0);
    profile.context_window = used + 50;
    profile.completion = CompletionCap::Shared(used + 50);
    assert!(run(&profile, &CODEC).is_ok());
    let unknown = run(&profile, &Codec { known: false }).map(|compiled| {
        compiled
            .with_attestation(&compiled.context().stamp, |_| sends.set(sends.get() + 1))
            .unwrap();
    });
    assert_eq!(unknown, Err(CompileError::UnknownMetering));
    assert_eq!(sends.get(), 0);

    let state = ConcordState::new(
        fixture.work.clone(),
        EvidenceRevision(3),
        4,
        [observation(&fixture.work, "required-observation", vec![])],
    )
    .unwrap();
    let evidence = reconcile(
        state.scoped_evidence(&ArchivedSources::new()),
        fixture.snapshot(&BTreeMap::new()),
    )
    .unwrap();
    let required = BTreeSet::from([id("required-observation")]);
    let history = [fixture.scoped(HistoryItem::Turn(Turn::Assistant("history".repeat(4000))))];
    profile.context_window = used + 1_000;
    profile.completion = CompletionCap::Shared(used + 1_000);
    let input = CompileInput {
        profile: Some(&profile),
        current_user_input: current,
        attachments: &attachments,
        history: &history,
        ..fixture.input(&prefix, &evidence, &required)
    };
    let compiled = compile(&input, &CODEC, &cancel).unwrap();
    let payload = wire(&compiled);
    assert_eq!(payload["zoneC"]["entries"], json!([]));
    assert_eq!(payload["zoneD"]["currentUserInput"], current);
    assert_eq!(payload["workAttachments"][0], "required attachment bytes");
    assert_eq!(compiled.context().included, [id("required-observation")]);
    let missing_required = BTreeSet::from([id("missing-required")]);
    let error = compile(
        &CompileInput {
            required_evidence: &missing_required,
            ..input
        },
        &CODEC,
        &cancel,
    )
    .unwrap_err();
    assert_eq!(
        error,
        CompileError::RequiredEvidenceUnavailable(id("missing-required"))
    );
}

#[test]
fn work_d2_concord_evicts_edited_deleted_ambiguous_revoked_and_restamps_shifted_lines() {
    let fixture = Fixture::new();
    let mut files = BTreeMap::new();
    let mut archives = ArchivedSources::new();
    let mut observations = Vec::new();
    let cases: [(&str, &[u8], FileState<'_>, LineRange); 8] = [
        (
            "edited",
            b"head\ntarget\ntail\n",
            FileState::Present(b"head\nchange\ntail\n"),
            lines(2, 3),
        ),
        ("deleted", b"deleted\n", FileState::Deleted, lines(1, 2)),
        (
            "ambiguous",
            b"head\ntarget\ntail\n",
            FileState::Present(b"one\ntarget\ntwo\ntarget\n"),
            lines(2, 3),
        ),
        (
            "revoked",
            b"revoked\n",
            FileState::PermissionRevoked,
            lines(1, 2),
        ),
        (
            "shifted",
            b"head\ntarget\nsecond\ntail\n",
            FileState::Present(b"insert\nhead\nmore\ntarget\nsecond\nnew tail\n"),
            lines(2, 4),
        ),
        (
            "whole",
            b"old\n",
            FileState::Present(b"new\n"),
            LineRange::WholeFile,
        ),
        (
            "bounds",
            b"head\nsecond\ntarget\n",
            FileState::Present(b"head\n"),
            lines(3, 4),
        ),
        (
            "edited-copy",
            b"head\ntarget\nmiddle\ntarget\ntail\n",
            FileState::Present(b"head\nchange\nmiddle\ntarget\ntail\n"),
            lines(2, 3),
        ),
    ];
    for (name, old, current, range) in cases {
        let path = fixture.path(name);
        let dep = dep(path.clone(), old, range);
        if matches!(current, FileState::Present(_)) && range != LineRange::WholeFile {
            archives.insert((path.clone(), dep.sha256.clone()), old);
        }
        files.insert(path, current);
        observations.push(observation(&fixture.work, name, vec![dep]));
    }
    let shifted_original = observations
        .iter()
        .find(|obs| obs.id == id("shifted"))
        .unwrap()
        .clone();
    let revoked_dep = observations
        .iter()
        .find(|obs| obs.id == id("revoked"))
        .unwrap()
        .deps[0]
        .clone();
    observations.push(observation(
        &fixture.work,
        "also-revoked",
        vec![shifted_original.deps[0].clone(), revoked_dep],
    ));
    observations.push(observation(
        &WorkUid::new("different-work").unwrap(),
        "cross-work-canary",
        vec![dep(fixture.path("outside"), b"x", LineRange::WholeFile)],
    ));
    let mut state =
        ConcordState::new(fixture.work.clone(), EvidenceRevision(11), 19, observations).unwrap();
    let output =
        apply_reconcile_atomically(&mut state, &archives, fixture.snapshot(&files)).unwrap();
    let expected = BTreeMap::from([
        (id("also-revoked"), InvalidReason::PermissionRevoked),
        (id("ambiguous"), InvalidReason::RelocationAmbiguous),
        (id("bounds"), InvalidReason::RangeOutOfBounds),
        (id("deleted"), InvalidReason::FileDeleted),
        (id("edited"), InvalidReason::LinesModified),
        (id("edited-copy"), InvalidReason::LinesModified),
        (id("revoked"), InvalidReason::PermissionRevoked),
        (id("whole"), InvalidReason::UnknownRangeModified),
    ]);
    assert_eq!(output.evicted(), &expected);
    for (observation, reason) in expected {
        assert!(output.changes().contains(&DependencyChange::Evict {
            observation,
            reason
        }));
    }
    assert_eq!(output.active().len(), 1);
    let shifted = &output.active()[&id("shifted")];
    assert_eq!(shifted.raw, shifted_original.raw);
    assert_eq!(
        shifted.deps,
        [dep(
            fixture.path("shifted"),
            b"insert\nhead\nmore\ntarget\nsecond\nnew tail\n",
            lines(4, 6)
        )]
    );
    assert!(output.changes().contains(&DependencyChange::Restamp {
        observation: shifted.id.clone(),
        dep: shifted.deps[0].clone(),
    }));
    assert_eq!(output.changes().len(), 9);
    assert_eq!(
        output.metrics(&BTreeSet::from([id("shifted")])),
        ReconcileMetrics {
            stale_interceptions: 8,
            false_invalidations: 0
        }
    );
    assert_eq!(output.revision(), EvidenceRevision(12));
    assert_eq!(output.index_cursor(), 20);
    assert_eq!(state.evicted(), output.evicted());
    assert_eq!(state.active(), output.active());
    assert_eq!(state.last_changes(), output.changes());
    assert_eq!(state.revision(), output.revision());
    assert_eq!(state.index_cursor(), output.index_cursor());
}

#[test]
fn work_d2_concord_unrelated_edit_zero_false_invalidation_and_atomic_revision_bump() {
    let fixture = Fixture::new();
    let edited_path = fixture.path("edited-elsewhere");
    let stable_path = fixture.path("unchanged");
    let old = &b"old\r\n\xffexact\r\nlast\r\n"[..];
    let changed = &b"new\r\n\xffexact\r\nlast\r\nmore"[..];
    let stable = &b"same\n"[..];
    let edited_dep = dep(edited_path.clone(), old, lines(2, 3));
    let stable_dep = dep(stable_path.clone(), stable, LineRange::WholeFile);
    let observations = [
        observation(
            &fixture.work,
            "a-protected",
            vec![edited_dep.clone(), stable_dep.clone()],
        ),
        observation(&fixture.work, "z-missing", vec![stable_dep.clone()]),
    ];
    let mut state = ConcordState::new(
        fixture.work.clone(),
        EvidenceRevision(17),
        29,
        observations.clone(),
    )
    .unwrap();
    let before = state.clone();
    let files = BTreeMap::from([
        (edited_path.clone(), FileState::Present(changed)),
        (stable_path.clone(), FileState::Present(stable)),
    ]);
    let archived = ArchivedSources::from([((edited_path.clone(), edited_dep.sha256.clone()), old)]);
    let plan = reconcile(state.scoped_evidence(&archived), fixture.snapshot(&files)).unwrap();
    assert_eq!(state, before);
    assert!(matches!(
        apply_reconcile_atomically(
            &mut state,
            &ArchivedSources::new(),
            fixture.snapshot(&files),
        ),
        Err(ReconcileError::MissingArchivedSource { .. })
    ));
    assert_eq!(state, before);

    let rollback = BTreeMap::from([
        (edited_path.clone(), FileState::PermissionRevoked),
        (stable_path.clone(), FileState::Present(b"altered")),
    ]);
    let cursor_state = ConcordState::new(
        fixture.work.clone(),
        EvidenceRevision(17),
        u64::MAX,
        observations.clone(),
    )
    .unwrap();
    let mut cursor_overflow = cursor_state.clone();
    assert!(matches!(
        apply_reconcile_atomically(&mut cursor_overflow, &archived, fixture.snapshot(&rollback)),
        Err(ReconcileError::CursorOverflow)
    ));
    assert_eq!(cursor_overflow, cursor_state);
    let late_observations = [
        observations[0].clone(),
        observation(
            &fixture.work,
            "z-missing",
            vec![dep(fixture.path("missing"), stable, LineRange::WholeFile)],
        ),
    ];
    let late_before = ConcordState::new(
        fixture.work.clone(),
        EvidenceRevision(17),
        29,
        late_observations,
    )
    .unwrap();
    let mut late_state = late_before.clone();
    assert!(matches!(
        apply_reconcile_atomically(&mut late_state, &archived, fixture.snapshot(&files)),
        Err(ReconcileError::MissingFile(path)) if path == fixture.path("missing")
    ));
    assert_eq!(late_state, late_before);

    let committed =
        apply_reconcile_atomically(&mut state, &archived, fixture.snapshot(&files)).unwrap();
    assert_eq!(plan, committed);
    assert_eq!(state.revision(), EvidenceRevision(18));
    assert_eq!(state.index_cursor(), 30);
    assert_eq!(state.last_changes(), committed.changes());
    assert!(state.evicted().is_empty());
    assert_eq!(state.active()[&id("z-missing")], observations[1]);
    let protected = &state.active()[&id("a-protected")];
    assert_eq!(
        protected.deps,
        [dep(edited_path, changed, lines(2, 3)), stable_dep]
    );
    assert_eq!(protected.raw, observations[0].raw);
    assert_eq!(
        committed.metrics(&BTreeSet::from([id("a-protected"), id("z-missing")])),
        ReconcileMetrics::default()
    );
    let before_retry = state.clone();
    let retry = apply_reconcile_atomically(
        &mut state,
        &ArchivedSources::new(),
        fixture.snapshot(&files),
    )
    .unwrap();
    assert!(retry.changes().is_empty());
    assert_eq!(state, before_retry);
}
