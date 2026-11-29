//! Work 四区编译与请求终检。编译器接收宿主冻结的授权、意图和 Concord
//! 投影，先确定可见内容，再渲染并计量整个请求。宿主在发送和派工前复核戳。

use std::collections::{BTreeMap, BTreeSet};

use kiana_ai::types::Tool;
use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::work_d0::extensions as d0;
use crate::work_d0::intent::GoalContract;
use crate::work_d0::observation::{Observation, WorkPath};
use crate::work_d0::{
    Digest, IntentRevision, ObservationId, WorkRevision, WorkUid, canonical_json_digest,
    canonical_json_string,
};

use super::concord::ReconciledView;
use super::{
    AuthorityDigest, CompiledContext, CompletionCap, ContextEpoch, ContextStrategy, InputStamp,
    InvalidReason, ModelTierProfile, PhysicalEndpointId,
};

const FACT_TABLE_LIMIT: usize = 32;

/// Zone A 的权威输入。D0 合约保存条款，目标原文由 Work header 提供。
pub struct PrefixInput<'a> {
    pub work: &'a WorkUid,
    pub authority: &'a AuthorityDigest,
    pub system_prefix: &'a str,
    pub authorized_tools: &'a [Tool],
    pub objective: &'a str,
    pub goal: &'a GoalContract,
}

/// 每个 Work 由宿主维护一个纪元。更新成功后才能用新的固定前缀编译。
#[derive(Debug, Clone)]
pub struct EpochState {
    work: WorkUid,
    authority: AuthorityDigest,
    intent: IntentRevision,
    epoch: ContextEpoch,
    prefix: Value,
    prefix_bytes: String,
    prefix_digest: Digest,
}

impl EpochState {
    pub fn new(epoch: ContextEpoch, input: PrefixInput<'_>) -> Result<Self, CompileError> {
        let mut tools: Vec<_> = input.authorized_tools.iter().collect();
        tools.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        for pair in tools.windows(2) {
            if pair[0].name == pair[1].name {
                return Err(CompileError::DuplicateTool(pair[0].name.clone()));
            }
        }
        let prefix = json!({
            "systemPrefix": input.system_prefix,
            "tools": tools,
            "goal": {
                "objective": input.objective,
                "must": input.goal.clauses().values().collect::<Vec<_>>(),
                "mustNot": input.goal.must_not().values().collect::<Vec<_>>(),
            },
            "intentRevision": input.goal.revision().0.to_string(),
        });
        let prefix_bytes = canonical_json_string(&prefix);
        let prefix_digest = Digest::from_bytes(prefix_bytes.as_bytes());
        Ok(Self {
            work: input.work.clone(),
            authority: input.authority.clone(),
            intent: input.goal.revision(),
            epoch,
            prefix,
            prefix_bytes,
            prefix_digest,
        })
    }

    /// 前缀正文或权限桶发生变化时推进纪元。相同工具集合按名称固定顺序。
    pub fn update(&mut self, input: PrefixInput<'_>) -> Result<ContextEpoch, CompileError> {
        if input.work != &self.work {
            return Err(CompileError::SnapshotMismatch { field: "work" });
        }
        let mut next = Self::new(self.epoch, input)?;
        if next.authority != self.authority || next.prefix_bytes != self.prefix_bytes {
            next.epoch = self.epoch.next().ok_or(CompileError::EpochOverflow)?;
            *self = next;
        }
        Ok(self.epoch)
    }

    pub fn epoch(&self) -> ContextEpoch {
        self.epoch
    }

    pub fn prefix_bytes(&self) -> &str {
        &self.prefix_bytes
    }
}

/// 宿主为附件、事实及历史条目附上 Work 和全部现行证据依赖。
#[derive(Debug, Clone)]
pub struct Scoped<T> {
    pub work: WorkUid,
    pub dependencies: Vec<ObservationId>,
    pub value: T,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum Fact {
    ModifiedPath(WorkPath),
    ExitCode { attempt: String, code: i32 },
    FailedAttempt(String),
    VerificationVersion(String),
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "role", content = "text", rename_all = "camelCase")]
pub enum Turn {
    User(String),
    Assistant(String),
}

/// 一次工具往返作为单条历史记录，便于一起屏蔽或裁减。
#[derive(Debug, Clone)]
pub enum HistoryItem {
    Turn(Turn),
    ToolExchange {
        call_id: String,
        tool: String,
        arguments: Value,
        result: Value,
        archive: ObservationId,
    },
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HistoryEntry<'a> {
    Turn {
        turn: &'a Turn,
    },
    ToolExchange {
        call_id: &'a str,
        tool: &'a str,
        arguments: &'a Value,
        result: ToolResult<'a>,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum ToolResult<'a> {
    Original(&'a Value),
    Archived(&'a ObservationId),
}

impl HistoryItem {
    fn observation(&self) -> Option<&ObservationId> {
        match self {
            Self::ToolExchange { archive, .. } => Some(archive),
            Self::Turn(_) => None,
        }
    }

    fn render(&self, mask: bool) -> HistoryEntry<'_> {
        match self {
            Self::Turn(turn) => HistoryEntry::Turn { turn },
            Self::ToolExchange {
                call_id,
                tool,
                arguments,
                result,
                archive,
            } => HistoryEntry::ToolExchange {
                call_id,
                tool,
                arguments,
                result: if mask {
                    ToolResult::Archived(archive)
                } else {
                    ToolResult::Original(result)
                },
            },
        }
    }
}

/// 宿主按请求策略准备的历史。准入或选择失败时编译器使用 C1 基线。
pub struct StrategyHistory<'a> {
    pub strategy: ContextStrategy,
    pub entries: &'a [Scoped<HistoryItem>],
    pub fold_boundary: Option<u64>,
}

/// 端点预算可在策略档案缺失时由宿主单独提供，策略仍回退至 C1。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapacityLimits {
    pub context_window: u64,
    pub completion: CompletionCap,
    pub max_thinking_reserve: u64,
    pub min_visible_output: u64,
}

impl From<&ModelTierProfile> for CapacityLimits {
    fn from(profile: &ModelTierProfile) -> Self {
        Self {
            context_window: profile.context_window,
            completion: profile.completion,
            max_thinking_reserve: profile.max_thinking_reserve,
            min_visible_output: profile.min_visible_output,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyReserve {
    pub thinking: u64,
    pub visible: u64,
}

impl CapacityLimits {
    fn input_limit(self) -> Result<u64, CompileError> {
        if self.context_window == 0 {
            return Err(CompileError::UnknownMetering);
        }
        match self.completion {
            CompletionCap::Independent(cap) => {
                let remaining = cap.checked_sub(self.max_thinking_reserve);
                if cap == 0 || remaining.is_none_or(|value| value < self.min_visible_output) {
                    return Err(CompileError::CapacityExceeded {
                        required: self
                            .max_thinking_reserve
                            .saturating_add(self.min_visible_output),
                        limit: cap,
                    });
                }
                Ok(self.context_window)
            }
            CompletionCap::Shared(cap) => {
                let limit = self.context_window.min(cap);
                let reserve = self
                    .max_thinking_reserve
                    .checked_add(self.min_visible_output);
                reserve
                    .filter(|_| limit > 0)
                    .and_then(|reserve| limit.checked_sub(reserve))
                    .ok_or(CompileError::CapacityExceeded {
                        required: reserve.unwrap_or(u64::MAX),
                        limit,
                    })
            }
        }
    }
}

/// 一次 Work 请求的冻结输入。历史和近期往返按会话时间顺序提供。
pub struct CompileInput<'a> {
    pub prefix: &'a EpochState,
    pub evidence: &'a ReconciledView,
    pub endpoint: &'a PhysicalEndpointId,
    pub profile: Option<&'a ModelTierProfile>,
    pub fallback_limits: Option<CapacityLimits>,
    pub requested_strategy: ContextStrategy,
    pub facts: &'a [Scoped<Fact>],
    pub history: &'a [Scoped<HistoryItem>],
    pub strategy_history: Option<StrategyHistory<'a>>,
    pub recent_turns: &'a [Scoped<HistoryItem>],
    pub current_user_input: &'a str,
    pub unresolved_failures: &'a [Scoped<String>],
    pub pending_items: &'a [Scoped<String>],
    pub attachments: &'a [Scoped<String>],
    pub required_evidence: &'a BTreeSet<ObservationId>,
}

/// 游标是确定排序后的下一行偏移，省略数仅统计当前 Work 的可用行。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundedTable<T> {
    pub items: Vec<T>,
    pub cursor: Option<usize>,
    pub omitted: usize,
}

impl<T> BoundedTable<T> {
    fn from_rows(mut rows: impl Iterator<Item = T>, limit: usize) -> Self {
        let items: Vec<_> = rows.by_ref().take(limit).collect();
        let omitted = rows.count();
        Self {
            cursor: (omitted > 0).then_some(items.len()),
            items,
            omitted,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FactSummary<'a> {
    pub modified_paths: BoundedTable<&'a WorkPath>,
    pub exit_codes: BoundedTable<(&'a str, i32)>,
    pub failed_attempts: BoundedTable<&'a str>,
    pub verification_versions: BoundedTable<&'a str>,
    pub observation_refs: BoundedTable<&'a ObservationId>,
}

impl<'a> FactSummary<'a> {
    fn new(
        facts: &BTreeSet<&'a Fact>,
        ids: impl Iterator<Item = &'a ObservationId>,
        limit: usize,
    ) -> Self {
        Self {
            modified_paths: BoundedTable::from_rows(
                facts.iter().filter_map(|fact| match fact {
                    Fact::ModifiedPath(path) => Some(path),
                    _ => None,
                }),
                limit,
            ),
            exit_codes: BoundedTable::from_rows(
                facts.iter().filter_map(|fact| match fact {
                    Fact::ExitCode { attempt, code } => Some((attempt.as_str(), *code)),
                    _ => None,
                }),
                limit,
            ),
            failed_attempts: BoundedTable::from_rows(
                facts.iter().filter_map(|fact| match fact {
                    Fact::FailedAttempt(attempt) => Some(attempt.as_str()),
                    _ => None,
                }),
                limit,
            ),
            verification_versions: BoundedTable::from_rows(
                facts.iter().filter_map(|fact| match fact {
                    Fact::VerificationVersion(version) => Some(version.as_str()),
                    _ => None,
                }),
                limit,
            ),
            observation_refs: BoundedTable::from_rows(ids, limit),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryZone<'a> {
    pub strategy: ContextStrategy,
    pub fold_boundary: Option<u64>,
    pub observations: Vec<&'a Observation>,
    pub entries: Vec<HistoryEntry<'a>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveTail<'a> {
    pub recent_turns: Vec<HistoryEntry<'a>>,
    pub current_user_input: &'a str,
    pub unresolved_failures: Vec<&'a str>,
    pub pending_items: Vec<&'a str>,
    pub suppressed: &'a BTreeMap<ObservationId, InvalidReason>,
}

/// 完整渲染输入。所有区、工具 schema、附件、消息框架和输出预算必须经过同一终检。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderEnvelope<'a> {
    pub zone_a: &'a Value,
    #[serde(skip)]
    zone_a_bytes: &'a str,
    pub endpoint: &'a PhysicalEndpointId,
    pub zone_b: FactSummary<'a>,
    pub zone_c: HistoryZone<'a>,
    pub work_attachments: &'a [&'a str],
    pub zone_d: ActiveTail<'a>,
    pub reply_reserve: ReplyReserve,
}

impl ProviderEnvelope<'_> {
    pub fn zone_a_bytes(&self) -> &str {
        self.zone_a_bytes
    }

    pub fn canonical_json(&self) -> String {
        canonical_json_string(&json!(self))
    }
}

/// 宿主的端点渲染与可信输入 token 计量。两步均不得发送请求。
/// 端点渲染须沿用 Zone A 的固定内容及 schema 顺序，不能按本轮历史调整前缀。
/// 计量必须覆盖所接收的完整渲染字节及端点自身的消息框架，无法计量时返回 None。
pub trait ProviderCodec {
    fn render(&self, envelope: &ProviderEnvelope<'_>) -> Result<String, CompileError>;
    fn input_tokens(&self, rendered: &str) -> Option<u64>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    #[error("context compilation was cancelled")]
    Cancelled,
    #[error("authorized tools contain duplicate name {0:?}")]
    DuplicateTool(String),
    #[error("context epoch overflow")]
    EpochOverflow,
    #[error("context source snapshots disagree on {field}")]
    SnapshotMismatch { field: &'static str },
    #[error("required observation {0:?} is unavailable")]
    RequiredEvidenceUnavailable(ObservationId),
    #[error("provider envelope metering is unavailable")]
    UnknownMetering,
    #[error("provider capacity exceeded: required {required} tokens, limit {limit}")]
    CapacityExceeded { required: u64, limit: u64 },
    #[error("could not render provider envelope: {0}")]
    Render(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AttestationError {
    #[error("context attestation mismatch: {field}")]
    Mismatch { field: &'static str },
}

/// 发送和派工都须以当下宿主权威快照复核全部输入戳。
pub fn verify_send_attestation(
    context: &CompiledContext,
    current: &InputStamp,
) -> Result<(), AttestationError> {
    let stamp = &context.stamp;
    for (field, matches) in [
        ("work", stamp.work == current.work),
        ("intent", stamp.intent == current.intent),
        ("evidence", stamp.evidence == current.evidence),
        ("workspace", stamp.workspace == current.workspace),
        ("epoch", stamp.epoch == current.epoch),
        ("authority", stamp.authority == current.authority),
    ] {
        if !matches {
            return Err(AttestationError::Mismatch { field });
        }
    }
    Ok(())
}

/// 容量终检通过后冻结渲染字节，摘要与交给宿主的正文对应。
#[derive(Debug)]
pub struct FinalizedContext {
    context: CompiledContext,
    rendered: String,
    input_tokens: u64,
}

impl FinalizedContext {
    pub fn context(&self) -> &CompiledContext {
        &self.context
    }

    pub fn input_tokens(&self) -> u64 {
        self.input_tokens
    }

    /// 复核成功后同步进入发送或派工入口，回调取得已计量的原始字节。
    pub fn with_attestation<T>(
        &self,
        current: &InputStamp,
        send_or_dispatch: impl FnOnce(&str) -> T,
    ) -> Result<T, AttestationError> {
        verify_send_attestation(&self.context, current)?;
        Ok(send_or_dispatch(&self.rendered))
    }
}

/// 先应用作用域与策略，再渲染和计量。容量不足时逐步裁减可选历史及表格。
pub fn compile(
    input: &CompileInput<'_>,
    codec: &dyn ProviderCodec,
    cancel: &CancellationToken,
) -> Result<FinalizedContext, CompileError> {
    compile_with_budget(input, codec, cancel, None, u64::MAX)
}

fn compile_with_budget(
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

fn check_cancelled(cancel: &CancellationToken) -> Result<(), CompileError> {
    if cancel.is_cancelled() {
        return Err(CompileError::Cancelled);
    }
    Ok(())
}

/// 将 D0 的冻结句柄绑定至同一组宿主输入，沿用 D2 的渲染和容量终检。
pub struct ContextCompilerAdapter<'a> {
    pub input: CompileInput<'a>,
    pub work_revision: WorkRevision,
    pub codec: &'a dyn ProviderCodec,
}

impl d0::ContextCompiler for ContextCompilerAdapter<'_> {
    fn compile(
        &self,
        input: d0::CompileInput<'_>,
        cancel: &CancellationToken,
    ) -> Result<d0::CompiledContext, d0::CompileError> {
        check_cancelled(cancel).map_err(to_d0_error)?;
        if input.work != &self.input.prefix.work
            || input.intent_revision != self.input.prefix.intent
            || input.work_revision != self.work_revision
        {
            return Err(d0::CompileError::InvalidInput(
                "D0 compile input does not match the frozen Work revision".into(),
            ));
        }
        let requested = input
            .observation_ids
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let finalized = compile_with_budget(
            &self.input,
            self.codec,
            cancel,
            Some(&requested),
            input.token_budget,
        )
        .map_err(to_d0_error)?;
        let compiled = finalized.context;
        let included: BTreeSet<_> = compiled.included.into_iter().collect();
        let excluded: Vec<_> = requested.difference(&included).cloned().collect();
        let included: Vec<_> = included.into_iter().collect();
        let digest = canonical_json_digest(&json!({
            "work": input.work,
            "intentRevision": input.intent_revision.0.to_string(),
            "workRevision": input.work_revision.0.to_string(),
            "envelopeDigest": compiled.envelope_digest,
            "included": included,
            "excluded": excluded,
        }));
        Ok(d0::CompiledContext {
            work: input.work.clone(),
            intent_revision: input.intent_revision,
            work_revision: input.work_revision,
            included,
            excluded,
            digest,
        })
    }
}

fn to_d0_error(error: CompileError) -> d0::CompileError {
    match error {
        CompileError::Cancelled => d0::CompileError::Cancelled,
        CompileError::CapacityExceeded { required, limit } => {
            d0::CompileError::BudgetExceeded { required, limit }
        }
        error => d0::CompileError::InvalidInput(error.to_string()),
    }
}
