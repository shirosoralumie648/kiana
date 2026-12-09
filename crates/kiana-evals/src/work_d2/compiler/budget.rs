//! Projects scoped inputs, then renders and trims the request within its token budget.

use std::collections::{BTreeMap, BTreeSet};

use kiana_session::work_d0::observation::Observation;
use kiana_session::work_d0::{Digest, ObservationId, WorkUid};
use tokio_util::sync::CancellationToken;

use super::{
    ActiveTail, CapacityLimits, CompileError, CompileInput, Fact, FactSummary, FinalizedContext,
    HistoryItem, HistoryZone, ProviderCodec, ProviderEnvelope, ReplyReserve, Scoped,
};
use crate::work_d2::{
    CompiledContext, ContextStrategy, InputStamp, InvalidReason, ModelTierProfile,
};

const FACT_TABLE_LIMIT: usize = 32;

/// 先应用作用域与策略，再渲染和计量。容量不足时逐步裁减可选历史及表格。
pub fn compile(
    input: &CompileInput<'_>,
    codec: &dyn ProviderCodec,
    cancel: &CancellationToken,
) -> Result<FinalizedContext, CompileError> {
    compile_with_budget(input, codec, cancel, None, u64::MAX)
}

pub(super) fn compile_with_budget(
    input: &CompileInput<'_>,
    codec: &dyn ProviderCodec,
    cancel: &CancellationToken,
    allowed: Option<&BTreeSet<ObservationId>>,
    token_budget: u64,
) -> Result<FinalizedContext, CompileError> {
    check_cancelled(cancel)?;
    let prefix = input.prefix;
    let evidence = input.evidence;
    if &prefix.work != evidence.work() {
        return Err(CompileError::SnapshotMismatch { field: "work" });
    }
    if &prefix.authority != evidence.authority() {
        return Err(CompileError::SnapshotMismatch { field: "authority" });
    }
    let profile = input
        .profile
        .filter(|profile| &profile.endpoint == input.endpoint);
    let limits = profile
        .map(CapacityLimits::from)
        .or(input.fallback_limits)
        .ok_or(CompileError::UnknownMetering)?;
    let input_limit = limits.input_limit()?.min(token_budget);
    let (strategy, history, fold_boundary) = select_history(input, profile);

    let permits = |id: &ObservationId| allowed.is_none_or(|allowed| allowed.contains(id));
    let is_active = |id: &ObservationId| permits(id) && evidence.active().contains_key(id);
    let in_scope =
        |work: &WorkUid, deps: &[ObservationId]| work == &prefix.work && deps.iter().all(is_active);
    for id in input.required_evidence {
        if !is_active(id) {
            return Err(CompileError::RequiredEvidenceUnavailable(id.clone()));
        }
    }

    let facts: BTreeSet<_> = scoped_values(input.facts, in_scope).collect();
    let can_replay = |item: &&HistoryItem| item.observation().is_none_or(is_active);
    let history: Vec<_> = scoped_values(history, in_scope)
        .filter(can_replay)
        .collect();
    let recent: Vec<_> = scoped_values(input.recent_turns, in_scope)
        .filter(can_replay)
        .collect();
    let failures: Vec<_> = scoped_values(input.unresolved_failures, in_scope)
        .map(String::as_str)
        .collect();
    let pending: Vec<_> = scoped_values(input.pending_items, in_scope)
        .map(String::as_str)
        .collect();
    let attachments: Vec<_> = scoped_values(input.attachments, in_scope)
        .map(String::as_str)
        .collect();
    let active: BTreeMap<_, _> = evidence
        .active()
        .iter()
        .filter(|(id, _)| permits(id))
        .collect();
    let suppressed = evidence
        .evicted()
        .iter()
        .filter(|(id, _)| permits(id))
        .map(|(id, reason)| (id.clone(), *reason))
        .collect();

    render_with_budget(
        input,
        codec,
        cancel,
        PreparedZones {
            strategy,
            fold_boundary,
            facts,
            history,
            recent,
            failures,
            pending,
            attachments,
            active,
            suppressed,
        },
        limits,
        input_limit,
    )
}

struct PreparedZones<'a> {
    strategy: ContextStrategy,
    fold_boundary: Option<u64>,
    facts: BTreeSet<&'a Fact>,
    history: Vec<&'a HistoryItem>,
    recent: Vec<&'a HistoryItem>,
    failures: Vec<&'a str>,
    pending: Vec<&'a str>,
    attachments: Vec<&'a str>,
    active: BTreeMap<&'a ObservationId, &'a Observation>,
    suppressed: BTreeMap<ObservationId, InvalidReason>,
}

fn render_with_budget(
    input: &CompileInput<'_>,
    codec: &dyn ProviderCodec,
    cancel: &CancellationToken,
    zones: PreparedZones<'_>,
    limits: CapacityLimits,
    input_limit: u64,
) -> Result<FinalizedContext, CompileError> {
    let prefix = input.prefix;
    let evidence = input.evidence;
    let PreparedZones {
        strategy,
        fold_boundary,
        facts,
        history,
        recent,
        failures,
        pending,
        attachments,
        active,
        suppressed,
    } = zones;
    let mut history_keep = history.len();
    let mut recent_keep = recent.len();
    let mut fact_keep = FACT_TABLE_LIMIT.min(facts.len().max(active.len()));
    loop {
        check_cancelled(cancel)?;
        let retained_history = &history[history.len() - history_keep..];
        let retained_recent = &recent[recent.len() - recent_keep..];
        let zone_b = FactSummary::new(&facts, active.keys().copied(), fact_keep);
        let included: BTreeSet<_> = zone_b
            .observation_refs
            .items
            .iter()
            .copied()
            .chain(input.required_evidence)
            .chain(
                retained_history
                    .iter()
                    .chain(retained_recent)
                    .filter_map(|item| item.observation()),
            )
            .collect();
        let envelope = ProviderEnvelope {
            zone_a: &prefix.prefix,
            zone_a_bytes: &prefix.prefix_bytes,
            endpoint: input.endpoint,
            zone_b,
            zone_c: HistoryZone {
                strategy,
                fold_boundary,
                observations: included.iter().map(|id| active[id]).collect(),
                entries: retained_history
                    .iter()
                    .map(|item| item.render(strategy == ContextStrategy::C1Masking))
                    .collect(),
            },
            work_attachments: &attachments,
            zone_d: ActiveTail {
                recent_turns: retained_recent
                    .iter()
                    .map(|item| item.render(false))
                    .collect(),
                current_user_input: input.current_user_input,
                unresolved_failures: failures.clone(),
                pending_items: pending.clone(),
                suppressed: &suppressed,
            },
            reply_reserve: ReplyReserve {
                thinking: limits.max_thinking_reserve,
                visible: limits.min_visible_output,
            },
        };
        let rendered = codec.render(&envelope)?;
        check_cancelled(cancel)?;
        let tokens = codec
            .input_tokens(&rendered)
            .ok_or(CompileError::UnknownMetering)?;
        check_cancelled(cancel)?;
        if tokens <= input_limit {
            let excluded = active
                .keys()
                .copied()
                .filter(|id| !included.contains(id))
                .chain(suppressed.keys())
                .cloned()
                .collect::<BTreeSet<_>>();
            return Ok(FinalizedContext {
                context: CompiledContext {
                    stamp: InputStamp {
                        work: prefix.work.clone(),
                        intent: prefix.intent,
                        evidence: evidence.revision(),
                        workspace: evidence.workspace().clone(),
                        epoch: prefix.epoch,
                        authority: prefix.authority.clone(),
                    },
                    strategy,
                    prefix_digest: prefix.prefix_digest.clone(),
                    envelope_digest: Digest::from_bytes(rendered.as_bytes()),
                    included: included.into_iter().cloned().collect(),
                    excluded: excluded.into_iter().collect(),
                    fold_boundary,
                },
                rendered,
                input_tokens: tokens,
            });
        }
        if history_keep == 0 && recent_keep == 0 && fact_keep == 0 {
            return Err(CompileError::CapacityExceeded {
                required: tokens,
                limit: input_limit,
            });
        }
        history_keep /= 2;
        recent_keep /= 2;
        fact_keep /= 2;
    }
}

fn scoped_values<'a, T>(
    items: &'a [Scoped<T>],
    in_scope: impl Fn(&WorkUid, &[ObservationId]) -> bool + 'a,
) -> impl Iterator<Item = &'a T> {
    items
        .iter()
        .filter(move |item| in_scope(&item.work, &item.dependencies))
        .map(|item| &item.value)
}

fn select_history<'a>(
    input: &CompileInput<'a>,
    profile: Option<&ModelTierProfile>,
) -> (ContextStrategy, &'a [Scoped<HistoryItem>], Option<u64>) {
    if input.requested_strategy != ContextStrategy::C1Masking
        && profile.is_some_and(|profile| profile.admitted.contains(&input.requested_strategy))
        && let Some(candidate) = &input.strategy_history
        && candidate.strategy == input.requested_strategy
    {
        return (
            candidate.strategy,
            candidate.entries,
            candidate.fold_boundary,
        );
    }
    (ContextStrategy::C1Masking, input.history, None)
}

pub(super) fn check_cancelled(cancel: &CancellationToken) -> Result<(), CompileError> {
    if cancel.is_cancelled() {
        return Err(CompileError::Cancelled);
    }
    Ok(())
}
