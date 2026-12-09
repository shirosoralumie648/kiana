//! Classifies failures and decides whether a tool operation may be retried.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::checkpoint::sha256_hex;
use super::{Decider, EvidenceLocator, RecoveryPhase, json_string};

/// Tool failure category consumed by the retry gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolErrorKind {
    Transient,
    Deterministic,
    UnknownOutcome,
}

/// Environment failure category consumed by the retry gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvErrorKind {
    Transient,
    Permanent,
}

/// Classified operation failure that determines retry eligibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorClass {
    Spec,
    Orchestration,
    Verification,
    Tool(ToolErrorKind),
    Environment(EnvErrorKind),
    Unknown,
}

impl ErrorClass {
    /// Reports whether the failure category is eligible for retry.
    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::Verification
                | Self::Tool(ToolErrorKind::Transient)
                | Self::Environment(EnvErrorKind::Transient)
        )
    }
}

/// Evidence source considered when attributing a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributionSource {
    Deterministic,
    ModelHypothesis,
}

/// Whether an event is a cause, symptom, or contextual input to failure attribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributionRole {
    Pm,
    Worker,
    Verifier,
    Tool,
    Host,
}

/// Confidence assigned to a causal attribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttributionConfidence {
    Observed,
    Inferred,
}

/// Cause and supporting evidence used to explain a failed action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureAttribution {
    pub error_class: ErrorClass,
    pub step_id: Option<String>,
    pub run_id: String,
    pub role: AttributionRole,
    pub tool: Option<String>,
    pub first_bad_event_id: String,
    pub evidence_locator: EvidenceLocator,
    pub confidence: AttributionConfidence,
    pub source: AttributionSource,
}

/// Terminal state of an event considered by failure attribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureEventStatus {
    Ok,
    RetryableError(ErrorClass),
    FatalError(ErrorClass),
    Unknown,
    BudgetDebit,
    CommittedBoundary,
}

/// Observed event that may explain a later failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CausalEvent {
    pub event_id: String,
    pub work_uid: String,
    pub run_id: String,
    pub seq: u64,
    pub predecessors: Vec<String>,
    pub status: FailureEventStatus,
    pub step_id: Option<String>,
    pub role: AttributionRole,
    pub tool: Option<String>,
    pub evidence_locator: EvidenceLocator,
}

/// Terminal failure or interruption input used to derive attribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureEnd<'a> {
    Event(&'a str),
    ProcessLost,
    BudgetExhausted,
}

/// Examines one run's persisted events after its last committed boundary.
pub fn locate_first_bad_event(
    events: &[CausalEvent],
    work_uid: &str,
    run_id: &str,
    end: FailureEnd<'_>,
) -> Option<FailureAttribution> {
    let mut scoped: Vec<_> = events
        .iter()
        .filter(|event| event.work_uid == work_uid && event.run_id == run_id)
        .collect();
    scoped.sort_unstable_by_key(|event| (event.seq, event.event_id.as_str()));
    if let Some(boundary) = scoped
        .iter()
        .rposition(|event| event.status == FailureEventStatus::CommittedBoundary)
    {
        scoped = scoped.split_off(boundary + 1);
    }

    let attribution = |event: &CausalEvent, error_class, confidence| FailureAttribution {
        error_class,
        step_id: event.step_id.clone(),
        run_id: event.run_id.clone(),
        role: event.role,
        tool: event.tool.clone(),
        first_bad_event_id: event.event_id.clone(),
        evidence_locator: event.evidence_locator.clone(),
        confidence,
        source: AttributionSource::Deterministic,
    };
    let terminal = match end {
        FailureEnd::ProcessLost => scoped.last()?.event_id.as_str(),
        FailureEnd::BudgetExhausted => {
            let debit = scoped
                .iter()
                .rfind(|event| event.status == FailureEventStatus::BudgetDebit)?;
            return Some(attribution(
                debit,
                ErrorClass::Unknown,
                AttributionConfidence::Observed,
            ));
        }
        FailureEnd::Event(id) => id,
    };

    let by_id: HashMap<_, _> = scoped
        .iter()
        .map(|event| (event.event_id.as_str(), *event))
        .collect();
    if by_id.len() != scoped.len() {
        return None;
    }
    let terminal = *by_id.get(terminal)?;
    let mut pending = vec![terminal];
    let mut visited = HashSet::new();
    while let Some(event) = pending.pop() {
        if visited.insert(event.event_id.as_str()) {
            pending.extend(event.predecessors.iter().filter_map(|id| {
                by_id
                    .get(id.as_str())
                    .copied()
                    .filter(|parent| parent.seq < event.seq)
            }));
        }
    }

    let fatal = scoped.iter().find_map(|event| match event.status {
        FailureEventStatus::FatalError(class) if visited.contains(event.event_id.as_str()) => {
            Some((*event, class))
        }
        _ => None,
    });
    if let Some((event, class)) = fatal {
        return Some(attribution(event, class, AttributionConfidence::Observed));
    }
    if end == FailureEnd::ProcessLost {
        return Some(attribution(
            terminal,
            ErrorClass::Unknown,
            AttributionConfidence::Inferred,
        ));
    }
    let class = match terminal.status {
        FailureEventStatus::FatalError(class) | FailureEventStatus::RetryableError(class) => class,
        _ => ErrorClass::Unknown,
    };
    Some(attribution(
        terminal,
        class,
        AttributionConfidence::Observed,
    ))
}

/// External event category that can affect retry policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalKind {
    Test,
    Compiler,
    ToolError,
    Diff,
    Evidence,
    Network,
}

/// Recorded external signal relevant to a recovery attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalSignal {
    pub kind: SignalKind,
    pub event_ids: Vec<String>,
    pub digest: String,
}

/// Stable identity of the action considered by the retry gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionFingerprint {
    pub tool: String,
    pub args_digest: String,
    pub target_resource: String,
}

/// Scope at which an automatic retry consumes its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryScope {
    Step,
    WorkResume,
    Replan,
    Recovery,
}

/// Number of automatic retries already consumed at each scope.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryBudget {
    pub step: u8,
    pub work_resume: u8,
    pub replan: u8,
    pub recovery: u8,
}

impl RetryBudget {
    /// Returns the number of retries available for the supplied scope.
    pub fn remaining(&self, scope: RetryScope) -> u8 {
        let (used, limit) = self.counter(scope);
        limit.saturating_sub(used)
    }

    fn counter(&self, scope: RetryScope) -> (u8, u8) {
        match scope {
            RetryScope::Step => (self.step, 3),
            RetryScope::WorkResume => (self.work_resume, 3),
            RetryScope::Replan => (self.replan, 3),
            RetryScope::Recovery => (self.recovery, 2),
        }
    }
}

/// Reason the gate refuses an automatic retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryBlocked {
    NonDeterministicAttribution,
    NonRetryableError,
    NoNewExternalSignal,
    ExhaustedBudget,
    MissingFailedAction,
    RepeatedAction,
}

/// Evaluates action identity, failure evidence, and budget before permitting a retry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryGate {
    pub budget: RetryBudget,
    pub last_signal_digest: Option<String>,
    pub last_failed_action: Option<ActionFingerprint>,
}

impl RetryGate {
    /// Update the persisted gate before authorizing the retry in the owning executor.
    pub fn request(
        &mut self,
        scope: RetryScope,
        attribution: &FailureAttribution,
        signal: Option<&ExternalSignal>,
        action: &ActionFingerprint,
    ) -> Result<(), RetryBlocked> {
        if attribution.source != AttributionSource::Deterministic {
            return Err(RetryBlocked::NonDeterministicAttribution);
        }
        if !attribution.error_class.is_retryable() {
            return Err(RetryBlocked::NonRetryableError);
        }
        let signal = signal
            .filter(|signal| {
                !signal.digest.is_empty()
                    && !signal.event_ids.is_empty()
                    && self.last_signal_digest.as_ref() != Some(&signal.digest)
            })
            .ok_or(RetryBlocked::NoNewExternalSignal)?;
        if self.budget.remaining(scope) == 0 {
            return Err(RetryBlocked::ExhaustedBudget);
        }
        let previous = self
            .last_failed_action
            .as_ref()
            .ok_or(RetryBlocked::MissingFailedAction)?;
        if previous == action {
            return Err(RetryBlocked::RepeatedAction);
        }

        let used = match scope {
            RetryScope::Step => &mut self.budget.step,
            RetryScope::WorkResume => &mut self.budget.work_resume,
            RetryScope::Replan => &mut self.budget.replan,
            RetryScope::Recovery => &mut self.budget.recovery,
        };
        *used += 1;
        self.last_signal_digest = Some(signal.digest.clone());
        self.last_failed_action = Some(action.clone());
        Ok(())
    }
}

/// Policy used to calculate retry delays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackoffKind {
    Tool,
    Provider,
}

impl BackoffKind {
    fn bounds(self) -> (u64, u64) {
        match self {
            Self::Tool => (500, 30_000),
            Self::Provider => (1_000, 300_000),
        }
    }

    /// First retry is index zero. The executor supplies randomness for full jitter.
    pub fn schedule(self, attempt: u8, now_ms: u64, jitter: u64) -> RetryBackoff {
        let (base, cap) = self.bounds();
        let ceiling = base.saturating_mul(1 << attempt.min(63)).min(cap);
        RetryBackoff {
            recorded_at_ms: now_ms,
            next_earliest_ms: now_ms.saturating_add(jitter % (ceiling + 1)),
            cap_ms: cap,
        }
    }
}

/// Backoff deadline, recording time, and selected delay cap in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryBackoff {
    pub recorded_at_ms: u64,
    pub next_earliest_ms: u64,
    pub cap_ms: u64,
}

impl RetryBackoff {
    /// Returns the nonnegative time remaining before the retry is eligible.
    pub fn remaining_ms(self, now_ms: u64) -> u64 {
        if now_ms
            .checked_sub(self.recorded_at_ms)
            .is_none_or(|elapsed| elapsed > self.cap_ms.saturating_mul(4))
        {
            return self.cap_ms;
        }
        self.next_earliest_ms
            .saturating_sub(now_ms)
            .min(self.cap_ms)
    }
}

/// Inputs used to recognize repeated failure during recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrashSignature {
    pub phase: RecoveryPhase,
    pub work_uid: String,
    pub run_id: String,
    pub last_persisted_event_id: Option<String>,
    pub error_class: ErrorClass,
}

impl CrashSignature {
    /// Returns the stable digest used to compare crash signatures.
    pub fn digest(&self) -> String {
        sha256_hex(json_string(self).as_bytes())
    }
}

/// Details retained when recovery stops after repeated or exhausted attempts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeadLetter {
    pub signature: String,
    pub attempts: u8,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub evidence: EvidenceLocator,
}

/// Outcome of an attempt to begin recovery under dead-letter policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadLetterDecision {
    ClearDeadLetter,
}

/// Tracks recovery attempts and stops retries that repeat a fatal failure.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeadLetterGuard {
    recovery_attempts: u8,
    in_flight: bool,
    first_failure_ms: Option<u64>,
    last_signature: Option<String>,
    consecutive_matches: u8,
    dead_letter: Option<DeadLetter>,
}

impl DeadLetterGuard {
    /// Returns the stored terminal recovery record, if one exists.
    pub fn dead_letter(&self) -> Option<&DeadLetter> {
        self.dead_letter.as_ref()
    }

    /// Returns the number of recovery attempts tracked by this guard.
    pub fn recovery_attempts(&self) -> u8 {
        self.recovery_attempts
    }

    /// Reports whether the guard is tracking an active recovery attempt.
    pub fn in_flight(&self) -> bool {
        self.in_flight
    }

    /// Persist this transition before starting recovery. Recover a leftover in-flight
    /// attempt with finish_failure before attempting another one.
    pub fn begin_attempt(&mut self) -> bool {
        if self.in_flight || self.dead_letter.is_some() {
            return false;
        }
        self.in_flight = true;
        self.recovery_attempts = self.recovery_attempts.saturating_add(1);
        true
    }

    /// Finishes the active attempt after recovery succeeds.
    pub fn finish_success(&mut self) {
        if self.in_flight && self.dead_letter.is_none() {
            *self = Self::default();
        }
    }

    /// Finishes the active attempt with a failure and records a dead letter when required.
    pub fn finish_failure(
        &mut self,
        signature: &CrashSignature,
        now_ms: u64,
        evidence: EvidenceLocator,
    ) -> Option<&DeadLetter> {
        if self.dead_letter.is_some() || !self.in_flight {
            return self.dead_letter.as_ref();
        }
        self.in_flight = false;
        let digest = signature.digest();
        self.consecutive_matches = if self.last_signature.as_ref() == Some(&digest) {
            self.consecutive_matches.saturating_add(1)
        } else {
            1
        };
        self.last_signature = Some(digest.clone());
        let first_seen_ms = *self.first_failure_ms.get_or_insert(now_ms);
        if self.recovery_attempts >= 2 || self.consecutive_matches >= 2 {
            self.dead_letter = Some(DeadLetter {
                signature: digest,
                attempts: self.recovery_attempts,
                first_seen_ms,
                last_seen_ms: now_ms,
                evidence,
            });
        }
        self.dead_letter.as_ref()
    }

    /// The caller records the user decision in its audit log if this returns true.
    pub fn decide(&mut self, decision: DeadLetterDecision, decider: Decider) -> bool {
        match decision {
            DeadLetterDecision::ClearDeadLetter
                if decider == Decider::User && self.dead_letter.is_some() =>
            {
                *self = Self::default();
                true
            }
            DeadLetterDecision::ClearDeadLetter => false,
        }
    }

    /// Serializes the dead-letter record for persistence.
    pub fn to_json_string(&self) -> String {
        json_string(self)
    }
}
