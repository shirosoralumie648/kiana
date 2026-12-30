//! Candidate skill extraction and independently verified policy activation.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use serde::Serialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};

use self::{SkillCardError::*, SkillCardLifecycle::*};
use super::skill_trust::{TrustContext, TrustLabel};
use crate::work_d0::{CandidateRevision, ConfirmationRef, WorkUid, canonical_json_digest};
use crate::work_d3::verifier::{ConflictGate, IndependentHostVerifier};
use crate::work_d3::{AcceptanceProjection, VerificationReceipt, VerificationRequest};

pub const MAX_GLOBAL_SKILL_CARDS: usize = 10;
pub const MAX_REPO_SKILL_CARDS: usize = 20;
pub const RETIRE_AFTER_CONSECUTIVE_FAILURES: u8 = 2;
const MIN_BENEFICIAL_TASKS: usize = 2;

pub(crate) fn beneficial(gains: usize, regressions: usize) -> bool {
    gains >= MIN_BENEFICIAL_TASKS && gains > regressions
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum FailureKind {
    None,
    Test,
    Compilation,
    Dependency,
    Timeout,
    Contract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum ToolKind {
    Read,
    Search,
    Edit,
    Build,
    Test,
    Shell,
}

/// Only the host's mechanical observations can fill these template slots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StructuredOutcomeSignal {
    pub exit_code: i32,
    pub failure_kind: FailureKind,
    pub tool_kinds: Vec<ToolKind>,
    pub outcome_delta_bp: i32,
    pub dependency_fingerprint_sha256: [u8; 32],
}

/// Provenance and deterministic-signal classification are supplied by the host.
pub struct SkillEvidenceSource {
    pub trust: TrustContext,
    pub deterministic: DeterministicSignal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeterministicSignal {
    Missing,
    TestExit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum SkillScope {
    Global,
    RepoScoped {
        repo_id: u64,
        dep_fingerprint: [u8; 32],
    },
}
impl SkillScope {
    fn binding(self) -> Option<(u64, [u8; 32])> {
        match self {
            Self::Global => None,
            Self::RepoScoped {
                repo_id,
                dep_fingerprint,
            } => Some((repo_id, dep_fingerprint)),
        }
    }
    fn repo(self) -> Option<u64> {
        self.binding().map(|(repo, _)| repo)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillCardLifecycle {
    Candidate,
    Active,
    Retired,
    NeedsRevalidation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum RouteCondition {
    Trigger(u32),
    Failure(FailureKind),
    Tool(ToolKind),
}

pub struct SkillRoutingContext<'a> {
    pub repo: Option<(u64, [u8; 32])>,
    pub trigger: u32,
    pub failure_kind: FailureKind,
    pub tool_kinds: &'a [ToolKind],
}
impl SkillRoutingContext<'_> {
    fn satisfies(&self, condition: &RouteCondition) -> bool {
        match *condition {
            RouteCondition::Trigger(trigger) => self.trigger == trigger,
            RouteCondition::Failure(failure) => self.failure_kind == failure,
            RouteCondition::Tool(tool) => self.tool_kinds.contains(&tool),
        }
    }
}

/// A route requires all inclusion conditions and vetoes on any exclusion condition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkillRoute {
    applies_when: BTreeSet<RouteCondition>,
    excludes_when: BTreeSet<RouteCondition>,
}
impl SkillRoute {
    pub fn new(
        applies_when: impl IntoIterator<Item = RouteCondition>,
        excludes_when: impl IntoIterator<Item = RouteCondition>,
    ) -> Result<Self, SkillCardError> {
        let route = Self {
            applies_when: applies_when.into_iter().collect(),
            excludes_when: excludes_when.into_iter().collect(),
        };
        let bounded = !route.applies_when.is_empty() && !route.excludes_when.is_empty();
        if !bounded || !route.overlaps(&route) {
            return Err(InvalidRoute);
        }
        Ok(route)
    }
    fn overlaps(&self, other: &Self) -> bool {
        use RouteCondition::{Failure, Trigger};
        let requires = || self.applies_when.union(&other.applies_when);
        let triggers = requires().filter(|c| matches!(c, Trigger(_)));
        let failures = requires().filter(|c| matches!(c, Failure(_)));
        triggers.take(2).count() < 2
            && failures.take(2).count() < 2
            && requires()
                .all(|c| !self.excludes_when.contains(c) && !other.excludes_when.contains(c))
    }
    fn matches(&self, ctx: &SkillRoutingContext<'_>) -> bool {
        self.applies_when.iter().all(|c| ctx.satisfies(c))
            && !self.excludes_when.iter().any(|c| ctx.satisfies(c))
    }
}

/// The host issues this capability after an explicit owner confirmation of the exact text.
pub struct OwnerSanitizedApproval {
    card_id: u64,
    text: String,
}
impl OwnerSanitizedApproval {
    pub fn from_owner(
        source: TrustContext,
        confirmation: &ConfirmationRef,
        card_id: u64,
        text: impl Into<String>,
    ) -> Result<Self, SkillCardError> {
        let text = text.into();
        let confirmed =
            source.label() == TrustLabel::LocalUser && !confirmation.as_str().trim().is_empty();
        if !confirmed || text.trim().is_empty() {
            return Err(OwnerApprovalRequired);
        }
        Ok(Self { card_id, text })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("skill operation rejected ({self:?})")]
pub enum SkillCardError {
    UntrustedSource,
    MissingDeterministicSignal,
    HoldoutUsedForExtraction,
    InvalidRoute,
    ConflictingRoute,
    CapacityReached,
    DependencyMismatch,
    DuplicateCard,
    UnknownCard,
    InvalidLifecycle,
    NotHoldoutTask,
    InvalidTrialPair,
    InvalidVerifierReceipt,
    DuplicateTrial,
    InsufficientBenefit,
    OwnerApprovalRequired,
}

pub type SkillTaskId = [u8; 32];
pub fn skill_task_id(work: &WorkUid) -> SkillTaskId {
    Sha256::digest(work.as_str().as_bytes()).into()
}

#[derive(Debug)]
pub struct SkillCard {
    id: u64,
    scope: SkillScope,
    route: SkillRoute,
    signal: StructuredOutcomeSignal,
    source_task: SkillTaskId,
    owner_text: Option<String>,
    lifecycle: SkillCardLifecycle,
    generation: u128,
    verified_tasks: BTreeMap<SkillTaskId, (bool, bool)>,
    required_tasks: BTreeSet<SkillTaskId>,
    consecutive_failures: u8,
}
impl SkillCard {
    pub(crate) fn comparisons(&self) -> (usize, usize) {
        let results = self.verified_tasks.values();
        (
            results.clone().filter(|&&(a, b)| !a && b).count(),
            results.filter(|&&(a, b)| a && !b).count(),
        )
    }

    pub fn lifecycle(&self) -> SkillCardLifecycle {
        self.lifecycle
    }
    /// The host freezes this identity on the skill arm of a paired trial.
    pub fn evaluation_revision(&self) -> CandidateRevision {
        let mut identity = json!({
            "id": self.id.to_string(),
            "scope": self.scope.binding().map(|(repo, fingerprint)| (repo.to_string(), fingerprint)),
            "route": self.route,
            "signal": self.signal,
            "source_task": self.source_task,
            "instruction": self.evaluation_instruction(),
            "generation": self.generation.to_string(),
        });
        if !self.required_tasks.is_empty() {
            identity["required_tasks"] = json!(self.required_tasks);
        }
        let digest = canonical_json_digest(&identity);
        CandidateRevision(format!("skill-card-{digest}"))
    }
    fn reset_evidence(&mut self, lifecycle: SkillCardLifecycle) {
        self.generation += 1;
        self.verified_tasks.clear();
        self.consecutive_failures = 0;
        self.lifecycle = lifecycle;
    }
    /// Read the frozen instruction for an isolated trial.
    pub fn evaluation_instruction(&self) -> &str {
        let template = match self.signal.failure_kind {
            FailureKind::None => "Run the frozen checks before declaring completion.",
            FailureKind::Test => "Run focused regression tests before the full suite.",
            FailureKind::Compilation => "Run the compiler check before the test suite.",
            FailureKind::Dependency => "Verify the frozen dependency fingerprint.",
            FailureKind::Timeout => "Run the smallest deterministic check first.",
            FailureKind::Contract => "Recheck the frozen interface contract before merging.",
        };
        self.owner_text.as_deref().unwrap_or(template)
    }
}

pub struct SkillTrialRun<'a> {
    pub verifier: &'a IndependentHostVerifier<'a>,
    pub request: &'a VerificationRequest,
    pub receipt: &'a VerificationReceipt,
}
impl SkillTrialRun<'_> {
    fn passed(self) -> Result<bool, SkillCardError> {
        let mut gate = ConflictGate::new(self.request.work.clone(), self.request.intent);
        match gate.apply_receipt(self.verifier, self.request, self.receipt) {
            Ok(AcceptanceProjection::Accepted { .. }) => Ok(true),
            Ok(AcceptanceProjection::Rejected { .. }) => Ok(false),
            _ => Err(InvalidVerifierReceipt),
        }
    }
}

#[derive(Debug, Default)]
pub struct SkillCardLibrary {
    holdout_tasks: BTreeSet<SkillTaskId>,
    cards: BTreeMap<u64, SkillCard>,
}
impl SkillCardLibrary {
    pub fn new(holdout_task_ids: impl IntoIterator<Item = SkillTaskId>) -> Self {
        let holdout_tasks = holdout_task_ids.into_iter().collect();
        Self {
            holdout_tasks,
            ..Self::default()
        }
    }
    pub fn add_candidate(
        &mut self,
        id: u64,
        scope: SkillScope,
        route: SkillRoute,
        task_id: SkillTaskId,
        signal: StructuredOutcomeSignal,
        evidence: SkillEvidenceSource,
    ) -> Result<(), SkillCardError> {
        if evidence.trust.label() != TrustLabel::Host {
            return Err(UntrustedSource);
        }
        if evidence.deterministic == DeterministicSignal::Missing {
            return Err(MissingDeterministicSignal);
        }
        if self.holdout_tasks.contains(&task_id) {
            return Err(HoldoutUsedForExtraction);
        }
        if self.cards.contains_key(&id) {
            return Err(DuplicateCard);
        }
        let fingerprint = signal.dependency_fingerprint_sha256;
        if scope.binding().is_some_and(|(_, dep)| dep != fingerprint) {
            return Err(DependencyMismatch);
        }
        let repo = scope.repo();
        let cap = repo.map_or(MAX_GLOBAL_SKILL_CARDS, |_| MAX_REPO_SKILL_CARDS);
        let cards = self.cards.values();
        let count = cards
            .clone()
            .filter(|card| card.scope.repo() == repo)
            .count();
        if count >= cap {
            return Err(CapacityReached);
        }
        let mut comparable: Vec<_> = cards
            .filter(|card| {
                let other = card.scope.repo();
                card.lifecycle != Retired && (repo.is_none() || other.is_none() || other == repo)
            })
            .collect();
        let conditions = &route.applies_when;
        comparable
            .sort_by_key(|card| Reverse(conditions.intersection(&card.route.applies_when).count()));
        // Compare the top three first, then enforce uniqueness against the rest.
        if comparable.iter().any(|card| route.overlaps(&card.route)) {
            return Err(ConflictingRoute);
        }
        let card = SkillCard {
            id,
            scope,
            route,
            signal,
            source_task: task_id,
            owner_text: None,
            lifecycle: Candidate,
            generation: 0,
            verified_tasks: BTreeMap::new(),
            required_tasks: BTreeSet::new(),
            consecutive_failures: 0,
        };
        self.cards.insert(id, card);
        Ok(())
    }
    /// Freeze the exact built-in revision in the verifier identity. This
    /// entry point is private to the host and accepts no model-authored text.
    pub(crate) fn bind_pmp_rule(
        &mut self,
        id: u64,
        entry: kiana_resources::system_prompt::pmp::Revision,
        detailed: bool,
    ) -> Result<(), SkillCardError> {
        let card = self.cards.get_mut(&id).ok_or(UnknownCard)?;
        if card.lifecycle != Candidate
            || card.owner_text.is_some()
            || !card.verified_tasks.is_empty()
        {
            return Err(InvalidLifecycle);
        }
        card.owner_text = Some(entry.rule(detailed));
        Ok(())
    }
    pub fn get(&self, id: u64) -> Option<&SkillCard> {
        self.cards.get(&id)
    }
    pub fn record_verifier_trial(
        &mut self,
        id: u64,
        baseline: SkillTrialRun<'_>,
        candidate: SkillTrialRun<'_>,
    ) -> Result<(), SkillCardError> {
        let card = self.cards.get_mut(&id).ok_or(UnknownCard)?;
        if card.lifecycle == Retired {
            return Err(InvalidLifecycle);
        }
        let base = baseline.request;
        let trial = candidate.request;
        let expected = VerificationRequest {
            artifacts: base.artifacts.clone(),
            candidate: base.candidate.clone(),
            ..trial.clone()
        };
        if *base != expected
            || base.artifacts == trial.artifacts
            || base.candidate == trial.candidate
            || trial.candidate != card.evaluation_revision()
        {
            return Err(InvalidTrialPair);
        }
        let task = skill_task_id(&trial.work);
        if task == card.source_task
            || (card.lifecycle != Active && !self.holdout_tasks.contains(&task))
        {
            return Err(NotHoldoutTask);
        }
        let base_passed = baseline.passed()?;
        let trial_passed = candidate.passed()?;
        let Entry::Vacant(result) = card.verified_tasks.entry(task) else {
            return Err(DuplicateTrial);
        };
        result.insert((base_passed, trial_passed));
        if card.lifecycle == Active {
            let next = card.consecutive_failures + 1;
            card.consecutive_failures = if trial_passed { 0 } else { next };
            if card.consecutive_failures >= RETIRE_AFTER_CONSECUTIVE_FAILURES {
                card.lifecycle = Retired;
            }
        }
        Ok(())
    }
    /// Freeze required holdouts before recording any trial for this candidate.
    pub(crate) fn require_holdouts(
        &mut self,
        id: u64,
        tasks: impl IntoIterator<Item = SkillTaskId>,
    ) -> Result<(), SkillCardError> {
        let card = self.cards.get_mut(&id).ok_or(UnknownCard)?;
        let tasks: BTreeSet<_> = tasks.into_iter().collect();
        if card.lifecycle != Candidate
            || !card.verified_tasks.is_empty()
            || !card.required_tasks.is_empty()
            || tasks.is_empty()
            || !tasks.is_subset(&self.holdout_tasks)
        {
            return Err(InvalidLifecycle);
        }
        card.required_tasks = tasks;
        Ok(())
    }

    pub fn promote_to_active(&mut self, id: u64) -> Result<(), SkillCardError> {
        let card = self.cards.get_mut(&id).ok_or(UnknownCard)?;
        if !matches!(card.lifecycle, Candidate | NeedsRevalidation) {
            return Err(InvalidLifecycle);
        }
        let (gains, regressions) = card.comparisons();
        if !beneficial(gains, regressions)
            || card.required_tasks.iter().any(|task| {
                !card
                    .verified_tasks
                    .get(task)
                    .is_some_and(|&(_, candidate)| candidate)
            })
        {
            return Err(InsufficientBenefit);
        }
        card.lifecycle = Active;
        Ok(())
    }
    pub fn refresh_dependency(&mut self, repo_id: u64, current: [u8; 32]) -> usize {
        let mut changed = 0;
        let scope = SkillScope::RepoScoped {
            repo_id,
            dep_fingerprint: current,
        };
        for card in self.cards.values_mut() {
            let drifted = card.scope.repo() == Some(repo_id) && card.scope != scope;
            if drifted && card.lifecycle != Retired {
                card.scope = scope;
                card.reset_evidence(NeedsRevalidation);
                changed += 1;
            }
        }
        changed
    }
    pub fn apply_owner_approval(
        &mut self,
        approval: OwnerSanitizedApproval,
    ) -> Result<(), SkillCardError> {
        let card = self.cards.get_mut(&approval.card_id).ok_or(UnknownCard)?;
        if card.lifecycle == Retired {
            return Err(InvalidLifecycle);
        }
        card.owner_text = Some(approval.text);
        card.reset_evidence(Candidate);
        Ok(())
    }
    pub fn rollback(&mut self, id: u64) -> Result<(), SkillCardError> {
        self.cards.get_mut(&id).ok_or(UnknownCard)?.lifecycle = Retired;
        Ok(())
    }
    pub fn active_instruction(&self, context: &SkillRoutingContext<'_>) -> Option<&str> {
        self.cards
            .values()
            .find(|card| {
                let bound = card.scope.binding();
                let in_scope = bound.is_none() || bound == context.repo;
                card.lifecycle == Active && in_scope && card.route.matches(context)
            })
            .map(SkillCard::evaluation_instruction)
    }
}
