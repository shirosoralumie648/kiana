//! AC04 使用内存日志验证扩展提案、宿主提交和事件消费之间的权限边界。

use kiana_session::work_d0::extensions::{
    BudgetError, BudgetGovernor, BudgetPurpose, BudgetRequest, BudgetView, CommittedWorkEvent,
    CompileError, CompileInput, CompiledContext, ContextCompiler, FailureProbe, FailureSeverity,
    FailureSignal, ReservationProposal, RoutingPolicy, RoutingView, StepId, Topology,
    TopologyProposal,
};
use kiana_session::work_d0::{
    CommitReceipt, Digest, IntentRevision, JournalSeq, ObservationId, WorkRevision, WorkUid,
    canonical_json_string,
};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

fn canonical(value: &impl Serialize) -> String {
    canonical_json_string(&serde_json::to_value(value).unwrap())
}

fn digest(value: &impl Serialize) -> Digest {
    Digest::from_bytes(canonical(value).as_bytes())
}

struct StubContextCompiler {
    after_observation: fn(&CancellationToken),
}

impl Default for StubContextCompiler {
    fn default() -> Self {
        Self {
            after_observation: |_| {},
        }
    }
}

impl ContextCompiler for StubContextCompiler {
    fn compile(
        &self,
        input: CompileInput<'_>,
        cancel: &CancellationToken,
    ) -> Result<CompiledContext, CompileError> {
        if cancel.is_cancelled() {
            return Err(CompileError::Cancelled);
        }

        let mut observations = input.observation_ids.to_vec();
        observations.sort_unstable();
        observations.dedup();
        let mut included = Vec::new();
        let mut excluded = Vec::new();
        // 替身为每条观测计一个 token，并按稳定 ID 取舍。
        for observation in observations {
            if (included.len() as u64) < input.token_budget {
                included.push(observation);
            } else {
                excluded.push(observation);
            }
            (self.after_observation)(cancel);
            if cancel.is_cancelled() {
                return Err(CompileError::Cancelled);
            }
        }

        let digest = digest(&(
            input.work,
            input.intent_revision.0.to_string(),
            input.work_revision.0.to_string(),
            &included,
            &excluded,
        ));
        if cancel.is_cancelled() {
            return Err(CompileError::Cancelled);
        }

        Ok(CompiledContext {
            work: input.work.clone(),
            intent_revision: input.intent_revision,
            work_revision: input.work_revision,
            included,
            excluded,
            digest,
        })
    }
}

struct ConservativeRoutingPolicy;

impl RoutingPolicy for ConservativeRoutingPolicy {
    fn propose(&self, view: RoutingView<'_>) -> TopologyProposal {
        let width = view.ready_steps.min(view.compatible_width);
        if width >= 2 && view.estimated_coupling_bps <= 1_000 && view.budget_remaining_tokens >= 20
        {
            TopologyProposal {
                topology: Topology::PmWorkers {
                    requested_slots: 2,
                    reason: "Two compatible steps are ready".into(),
                },
                rationale: "Coupling is low and the budget covers both slots".into(),
            }
        } else {
            TopologyProposal {
                topology: Topology::SingleAgent,
                rationale: "Parallel work requires compatible steps, low coupling, and budget"
                    .into(),
            }
        }
    }
}

struct DeterministicFailureProbe;

impl FailureProbe for DeterministicFailureProbe {
    fn inspect(&self, event: &CommittedWorkEvent) -> Vec<FailureSignal> {
        if event.kind() != "stepFailed" {
            return Vec::new();
        }

        let code = "stepFailed";
        vec![FailureSignal {
            code: code.into(),
            severity: FailureSeverity::Error,
            trigger_key: digest(&(event.work(), event.journal_seq().0.to_string(), code)),
            evidence_seq: event.journal_seq(),
            summary: event.detail().into(),
        }]
    }
}

struct CappedBudgetGovernor;

impl BudgetGovernor for CappedBudgetGovernor {
    fn quote(
        &self,
        view: BudgetView<'_>,
        ask: BudgetRequest,
    ) -> Result<ReservationProposal, BudgetError> {
        if ask.tokens == 0 && ask.cost_micros == 0 && ask.wall_clock_ms == 0 {
            return Err(BudgetError::InvalidRequest);
        }
        if ask.tokens > view.remaining_tokens {
            return Err(BudgetError::InsufficientTokens);
        }
        if ask.cost_micros > view.remaining_cost_micros {
            return Err(BudgetError::InsufficientCost);
        }
        if view.remaining_wall_clock_ms == 0 || ask.wall_clock_ms > view.remaining_wall_clock_ms {
            return Err(BudgetError::DeadlineExceeded);
        }
        let spendable_tokens = view
            .remaining_tokens
            .saturating_sub(view.verification_reserve_tokens);
        if ask.purpose == BudgetPurpose::Execution && ask.tokens > spendable_tokens {
            return Err(BudgetError::VerificationReserveProtected);
        }
        let expires_at_ms = view
            .now_ms
            .checked_add(view.remaining_wall_clock_ms)
            .ok_or(BudgetError::DeadlineExceeded)?;

        Ok(ReservationProposal {
            proposal_id: digest(&(
                view.work,
                view.revision.0.to_string(),
                ask.tokens.to_string(),
                ask.cost_micros.to_string(),
                ask.wall_clock_ms.to_string(),
                ask.purpose,
                expires_at_ms.to_string(),
            )),
            work: view.work.clone(),
            expected_revision: view.revision,
            approved_tokens: ask.tokens,
            approved_cost_micros: ask.cost_micros,
            approved_wall_clock_ms: ask.wall_clock_ms,
            purpose: ask.purpose,
            expires_at_ms,
        })
    }
}

/// 内存日志模拟提交边界，由宿主分配修订和序号，再将已提交事件交给探针。
struct ExtensionHostBoundary {
    work: WorkUid,
    revision: WorkRevision,
    journal: Vec<CommittedWorkEvent>,
    remaining_tokens: u64,
    remaining_cost_micros: u64,
}

struct PendingEvent {
    kind: &'static str,
    step_id: Option<StepId>,
    detail: String,
}

impl ExtensionHostBoundary {
    const NOW_MS: u64 = 1_000;

    fn new() -> Self {
        Self {
            work: WorkUid::new("work-ext").unwrap(),
            revision: WorkRevision::ZERO,
            journal: Vec::new(),
            remaining_tokens: 100,
            remaining_cost_micros: 50,
        }
    }

    fn compile_input<'a>(&'a self, observation_ids: &'a [ObservationId]) -> CompileInput<'a> {
        CompileInput {
            work: &self.work,
            intent_revision: IntentRevision(2),
            work_revision: self.revision,
            observation_ids,
            token_budget: 1,
        }
    }

    fn budget_view(&self) -> BudgetView<'_> {
        BudgetView {
            work: &self.work,
            revision: self.revision,
            now_ms: Self::NOW_MS,
            remaining_tokens: self.remaining_tokens,
            remaining_cost_micros: self.remaining_cost_micros,
            remaining_wall_clock_ms: 200,
            verification_reserve_tokens: 30,
        }
    }

    fn compile_and_commit(
        &mut self,
        compiler: &dyn ContextCompiler,
        observation_ids: &[ObservationId],
        cancel: &CancellationToken,
    ) -> Result<CompiledContext, CompileError> {
        let context = compiler.compile(self.compile_input(observation_ids), cancel)?;
        if cancel.is_cancelled() {
            return Err(CompileError::Cancelled);
        }
        self.commit(PendingEvent {
            kind: "contextCompiled",
            step_id: None,
            detail: canonical(&context),
        });
        Ok(context)
    }

    fn commit_reservation(&mut self, proposal: &ReservationProposal) -> Option<JournalSeq> {
        let view = self.budget_view();
        let remaining_tokens = view
            .remaining_tokens
            .checked_sub(proposal.approved_tokens)?;
        let remaining_cost = view
            .remaining_cost_micros
            .checked_sub(proposal.approved_cost_micros)?;
        let available_for_execution = view
            .remaining_tokens
            .saturating_sub(view.verification_reserve_tokens);
        if proposal.work != self.work
            || proposal.expected_revision != self.revision
            || proposal.expires_at_ms <= view.now_ms
            || proposal.approved_wall_clock_ms > view.remaining_wall_clock_ms
            || (proposal.purpose == BudgetPurpose::Execution
                && proposal.approved_tokens > available_for_execution)
        {
            return None;
        }
        let seq = self.commit(PendingEvent {
            kind: "budgetReserved",
            step_id: None,
            detail: canonical(proposal),
        });
        self.remaining_tokens = remaining_tokens;
        self.remaining_cost_micros = remaining_cost;
        Some(seq)
    }

    fn commit(&mut self, event: PendingEvent) -> JournalSeq {
        let revision = self.revision.next().unwrap();
        let previous_seq = self
            .journal
            .last()
            .map_or(JournalSeq::ZERO, CommittedWorkEvent::journal_seq);
        let journal_seq = previous_seq.next().unwrap();
        let receipt = CommitReceipt {
            work_uid: self.work.clone(),
            revision,
            journal_seq,
            active_run: None,
            event_digest: digest(&(
                &self.work,
                revision,
                journal_seq,
                event.kind,
                &event.step_id,
                &event.detail,
            )),
        };
        self.journal.push(CommittedWorkEvent::from_receipt(
            &receipt,
            event.kind.into(),
            event.step_id,
            event.detail,
        ));
        self.revision = revision;
        journal_seq
    }

    fn inspect(&self, probe: &dyn FailureProbe, seq: JournalSeq) -> Option<Vec<FailureSignal>> {
        self.journal
            .iter()
            .find(|event| event.journal_seq() == seq)
            .map(|event| probe.inspect(event))
    }
}

fn request(tokens: u64, purpose: BudgetPurpose) -> BudgetRequest {
    BudgetRequest {
        tokens,
        cost_micros: 10,
        wall_clock_ms: 40,
        purpose,
    }
}

#[test]
fn work_d0_ext_conformance_all_four_traits_are_readonly_proposals() {
    let mut host = ExtensionHostBoundary::new();
    let seq = host.commit(PendingEvent {
        kind: "stepFailed",
        step_id: Some(StepId("step-1".into())),
        detail: "Build failed".into(),
    });
    let before = canonical(&host.journal);
    let budget_before = canonical(&host.budget_view());

    let compiler: &dyn ContextCompiler = &StubContextCompiler::default();
    let router: &dyn RoutingPolicy = &ConservativeRoutingPolicy;
    let probe: &dyn FailureProbe = &DeterministicFailureProbe;
    let governor: &dyn BudgetGovernor = &CappedBudgetGovernor;
    let observations = [ObservationId("obs-b".into()), ObservationId("obs-a".into())];
    let cancel = CancellationToken::new();
    let input = host.compile_input(&observations);
    let compiled = compiler.compile(input, &cancel).unwrap();
    assert_eq!(compiled.work, host.work);
    assert_eq!(compiled.intent_revision, input.intent_revision);
    assert_eq!(compiled.work_revision, host.revision);
    assert_eq!(compiled.included.as_slice(), &observations[1..]);
    assert_eq!(compiled.excluded.as_slice(), &observations[..1]);
    let reordered = [observations[1].clone(), observations[0].clone()];
    let compiled_again = compiler
        .compile(host.compile_input(&reordered), &cancel)
        .unwrap();
    assert_eq!(canonical(&compiled), canonical(&compiled_again));
    assert_eq!(
        canonical(&input),
        r#"{"work":"work-ext","intentRevision":2,"workRevision":1,"observationIds":["obs-b","obs-a"],"tokenBudget":1}"#
    );

    let routing = RoutingView {
        work: &host.work,
        ready_steps: 3,
        compatible_width: 2,
        estimated_coupling_bps: 500,
        budget_remaining_tokens: 100,
    };
    let topology = router.propose(routing);
    assert_eq!(
        canonical(&topology),
        concat!(
            r#"{"kind":"pmWorkers","requestedSlots":2,"reason":"Two compatible steps are ready","#,
            r#""rationale":"Coupling is low and the budget covers both slots"}"#,
        )
    );
    assert_eq!(
        router
            .propose(RoutingView {
                compatible_width: 1,
                ..routing
            })
            .topology,
        Topology::SingleAgent,
    );
    assert_eq!(host.inspect(probe, seq).unwrap()[0].evidence_seq, seq);

    let ask = request(20, BudgetPurpose::Execution);
    let reservation = governor.quote(host.budget_view(), ask).unwrap();
    assert_eq!(reservation.expected_revision, host.revision);
    assert_eq!(reservation.approved_tokens, ask.tokens);
    assert_eq!(reservation.approved_cost_micros, ask.cost_micros);
    assert_eq!(reservation.approved_wall_clock_ms, ask.wall_clock_ms);
    assert_eq!(reservation.expires_at_ms, 1_200);
    assert_eq!(
        reservation,
        governor.quote(host.budget_view(), ask).unwrap()
    );

    assert_eq!(host.revision, WorkRevision(1));
    assert_eq!(canonical(&host.journal), before);
    assert_eq!(canonical(&host.budget_view()), budget_before);
    assert_eq!(host.commit_reservation(&reservation), Some(JournalSeq(2)));
    assert_eq!(host.revision, WorkRevision(2));
    assert_eq!(host.journal[1].detail(), canonical(&reservation));
    assert_eq!(host.budget_view().remaining_tokens, 80);
    assert_eq!(host.budget_view().remaining_cost_micros, 40);
    assert_eq!(host.commit_reservation(&reservation), None);
    assert_eq!(host.journal.len(), 2);
}

#[test]
fn work_d0_ext_context_compiler_cancellation_produces_zero_commits() {
    let mut host = ExtensionHostBoundary::new();
    let observations = [ObservationId("obs-a".into()), ObservationId("obs-b".into())];
    let cancel_before = CancellationToken::new();
    cancel_before.cancel();
    let compiler = StubContextCompiler {
        after_observation: |_| panic!("pre-cancelled compile processed an observation"),
    };
    assert_eq!(
        host.compile_and_commit(&compiler, &observations, &cancel_before),
        Err(CompileError::Cancelled),
    );
    assert!(host.journal.is_empty());
    assert_eq!(host.revision, WorkRevision::ZERO);

    let cancel_during = CancellationToken::new();
    let compiler = StubContextCompiler {
        after_observation: CancellationToken::cancel,
    };
    // 直接断言编译器返回取消，避免宿主的提交前检查掩盖编译器错误。
    assert_eq!(
        compiler.compile(host.compile_input(&observations), &CancellationToken::new()),
        Err(CompileError::Cancelled),
    );
    assert_eq!(
        host.compile_and_commit(&compiler, &observations, &cancel_during),
        Err(CompileError::Cancelled),
    );
    assert!(cancel_during.is_cancelled());
    assert!(host.journal.is_empty());
    assert_eq!(host.revision, WorkRevision::ZERO);

    host.compile_and_commit(
        &StubContextCompiler::default(),
        &observations,
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(host.journal.len(), 1);
    assert_eq!(host.revision, WorkRevision(1));
}

#[test]
fn work_d0_ext_budget_governor_protects_verification_reserve() {
    let host = ExtensionHostBoundary::new();
    let view = host.budget_view();
    let governor = CappedBudgetGovernor;
    assert_eq!(
        governor.quote(view, request(71, BudgetPurpose::Execution)),
        Err(BudgetError::VerificationReserveProtected),
    );
    assert_eq!(
        governor.quote(view, request(101, BudgetPurpose::Verification)),
        Err(BudgetError::InsufficientTokens),
    );
    assert_eq!(
        governor
            .quote(view, request(70, BudgetPurpose::Execution))
            .unwrap()
            .approved_tokens,
        70,
    );
    assert_eq!(
        governor
            .quote(view, request(100, BudgetPurpose::Verification))
            .unwrap()
            .approved_tokens,
        100,
    );
    assert!(host.journal.is_empty());
    assert_eq!(host.revision, WorkRevision::ZERO);
}

#[test]
fn work_d0_ext_failure_probe_only_consumes_committed_events() {
    let mut host = ExtensionHostBoundary::new();
    let probe = DeterministicFailureProbe;
    let pending = PendingEvent {
        kind: "stepFailed",
        step_id: Some(StepId("step-9".into())),
        detail: "Verification timed out".into(),
    };
    let expected_seq = JournalSeq(1);
    assert_eq!(host.inspect(&probe, expected_seq), None);
    assert_eq!(host.commit(pending), expected_seq);

    let event = &host.journal[0];
    assert_eq!(event.work(), &host.work);
    assert_eq!(event.revision(), WorkRevision(1));
    assert_eq!(event.step_id(), Some(&StepId("step-9".into())));
    let signals = host.inspect(&probe, expected_seq).unwrap();
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].code, "stepFailed");
    assert_eq!(signals[0].severity, FailureSeverity::Error);
    assert_eq!(signals[0].evidence_seq, expected_seq);
    assert_eq!(signals[0].summary, "Verification timed out");
    assert_eq!(
        canonical(&signals),
        canonical(&host.inspect(&probe, expected_seq).unwrap())
    );
    assert_eq!(host.journal.len(), 1);

    let success_seq = host.commit(PendingEvent {
        kind: "stepSucceeded",
        step_id: Some(StepId("step-9".into())),
        detail: "Verification passed".into(),
    });
    assert_eq!(host.inspect(&probe, success_seq), Some(Vec::new()));
    assert_eq!(host.journal.len(), 2);
}
