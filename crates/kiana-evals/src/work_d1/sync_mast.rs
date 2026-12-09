//! SyncPlan 从当前代次的未满足依赖中找环。MAST 从 Work 已提交日志中识别失败模式。
//! 两者的结果供宿主诊断及选择修复范围，状态推进仍由宿主提交。

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroUsize;

use serde::Deserialize;
use serde_json::json;

use super::types::{ArtifactId, Generation, PlanRevision, StepId};
use kiana_session::work_d0::extensions::{
    CommittedWorkEvent, FailureProbe, FailureSeverity, FailureSignal,
};
use kiana_session::work_d0::{Digest, JournalSeq, WorkRevision, WorkUid, canonical_json_digest};

/// 一条步骤等待条件。外部条件由宿主解除，截止时间的单位为毫秒。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum WaitFor {
    Milestone {
        producer: StepId,
        generation: Generation,
    },
    ArtifactState {
        artifact: ArtifactId,
        generation: Generation,
        digest: Option<Digest>,
    },
    External {
        key: String,
        deadline_ms: u64,
    },
}

/// 指定修订下各步骤的等待条件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncPlan {
    pub revision: PlanRevision,
    pub waits: BTreeMap<StepId, Vec<WaitFor>>,
}

/// 宿主从同一工作流快照取得的状态和验证图索引。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowView {
    pub current_generation: Generation,
    pub completed_milestones: BTreeSet<(StepId, Generation)>,
    pub artifacts: BTreeMap<(ArtifactId, Generation), Digest>,
    pub artifact_producers: BTreeMap<ArtifactId, StepId>,
    pub known_steps: BTreeSet<StepId>,
}

/// 外部阻塞保留解除键和宿主时基上的截止时间。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct BoundedBlocked {
    pub key: String,
    pub deadline_ms: u64,
}

/// 首个确定性环及按等待步骤索引的有界外部阻塞。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncPlanAnalysis {
    /// 环按边的方向排列，末尾隐式连回第一个步骤。
    pub cycle: Option<Vec<StepId>>,
    pub bounded_blocked: BTreeMap<StepId, BTreeSet<BoundedBlocked>>,
}

/// 等待条件无法在已验证图中解析到已知生产步骤。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SyncPlanError {
    #[error("missing producer for step {waiter:?} waiting on {wait:?}")]
    MissingProducer { waiter: StepId, wait: WaitFor },
}

/// 校验生产步骤，再用当前代次的未满足等待建图并查找环。
pub fn analyze_sync_plan(
    plan: &SyncPlan,
    state: &WorkflowView,
) -> Result<SyncPlanAnalysis, SyncPlanError> {
    let mut analysis = SyncPlanAnalysis::default();
    let mut edges = BTreeMap::<_, BTreeSet<_>>::new();

    for (waiter, waits) in &plan.waits {
        for wait in waits.iter().collect::<BTreeSet<_>>() {
            let (producer, generation, satisfied) = match wait {
                WaitFor::Milestone {
                    producer,
                    generation,
                } => (
                    Some(producer),
                    *generation,
                    state
                        .completed_milestones
                        .contains(&(producer.clone(), *generation)),
                ),
                WaitFor::ArtifactState {
                    artifact,
                    generation,
                    digest,
                } => (
                    state.artifact_producers.get(artifact),
                    *generation,
                    state
                        .artifacts
                        .get(&(artifact.clone(), *generation))
                        .is_some_and(|actual| {
                            digest.as_ref().is_none_or(|wanted| wanted == actual)
                        }),
                ),
                WaitFor::External { key, deadline_ms } => {
                    analysis
                        .bounded_blocked
                        .entry(waiter.clone())
                        .or_default()
                        .insert(BoundedBlocked {
                            key: key.clone(),
                            deadline_ms: *deadline_ms,
                        });
                    continue;
                }
            };

            let Some(producer) = producer.filter(|id| state.known_steps.contains(*id)) else {
                return Err(SyncPlanError::MissingProducer {
                    waiter: waiter.clone(),
                    wait: wait.clone(),
                });
            };
            if generation == state.current_generation && !satisfied {
                edges.entry(waiter).or_default().insert(producer);
            }
        }
    }

    analysis.cycle = first_wait_cycle(&edges);
    Ok(analysis)
}

/// 返回已验证等待图的首个环。需要区分图校验错误时调用 [`analyze_sync_plan`]。
pub fn find_wait_cycle(plan: &SyncPlan, state: &WorkflowView) -> Option<Vec<StepId>> {
    analyze_sync_plan(plan, state).ok()?.cycle
}

fn first_wait_cycle(edges: &BTreeMap<&StepId, BTreeSet<&StepId>>) -> Option<Vec<StepId>> {
    let mut finished = BTreeSet::new();
    let mut active = BTreeMap::new();

    for (&root, producers) in edges {
        if finished.contains(root) {
            continue;
        }

        // 显式栈按步骤 ID 遍历。活跃节点的栈下标给出回边指向的环起点。
        let mut stack = vec![(root, producers.iter())];
        active.insert(root, 0);
        while let Some((step, producers)) = stack.last_mut() {
            let Some(&producer) = producers.next() else {
                finished.insert(*step);
                active.remove(*step);
                stack.pop();
                continue;
            };
            if let Some(&start) = active.get(producer) {
                return Some(canonical_rotate(
                    stack[start..]
                        .iter()
                        .map(|(step, _)| (*step).clone())
                        .collect(),
                ));
            }
            if !finished.contains(producer)
                && let Some(producers) = edges.get(producer)
            {
                active.insert(producer, stack.len());
                stack.push((producer, producers.iter()));
            }
        }
    }
    None
}

fn canonical_rotate(mut cycle: Vec<StepId>) -> Vec<StepId> {
    if let Some((start, _)) = cycle.iter().enumerate().min_by_key(|(_, step)| *step) {
        cycle.rotate_left(start);
    }
    cycle
}

/// 单个 Work 的在线探针，按修订顺序消费已提交事件，只保留常量数量的状态。
///
/// 宿主将同一提交的结构化字段投影到 `detail` 的 JSON 对象中。探针读取以下字段：
///
/// - `stepFailed` 使用事件的 `step_id` 与 `failureDigest` 识别相同失败。
///   任意事件可携带 `stateHash`。`stepSucceeded`、`verificationPassed` 或 `progress: true`
///   清空重复计数。代次变化或 Work 修订不连续也会打断计数。
/// - `handoff` 携带 `artifactDigest`、`schema`（标识字符串）、`target`（目标步骤 ID）、
///   `generation`（工件代次）及 `currentGeneration`（宿主的当前代次）。
/// - `verificationPassed` 携带 `generation` 和 `evidenceDigest`。宿主仅从已提交的通过裁决
///   投影此事件。`completionClaim` 携带当前 `generation` 和宿主计算的未满足数量
///   `remainingRequiredSteps`、`remainingRequiredVerifications`。
///
/// 重复阈值以连续事件数计。交接和完成规则的阈值为一条事件。重放整个日志时使用新实例。
pub struct MastProbe {
    work: WorkUid,
    repetition_threshold: NonZeroUsize,
    state: RefCell<MastState>,
}

#[derive(Default)]
struct MastState {
    last_event: Option<(JournalSeq, WorkRevision)>,
    last_signals: Vec<FailureSignal>,
    generation: Option<Generation>,
    verified: bool,
    failures: Option<((StepId, Digest), usize)>,
    state_hashes: Option<(Digest, usize)>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventDetail {
    #[serde(default)]
    progress: bool,
    generation: Option<Generation>,
    current_generation: Option<Generation>,
    failure_digest: Option<String>,
    state_hash: Option<String>,
    artifact_digest: Option<String>,
    schema: Option<String>,
    target: Option<String>,
    evidence_digest: Option<String>,
    remaining_required_steps: Option<u64>,
    remaining_required_verifications: Option<u64>,
}

impl EventDetail {
    fn usable_handoff(&self, generation: Option<Generation>) -> bool {
        self.current_generation.is_some()
            && self.current_generation == self.generation
            && self.current_generation == generation
            && parse_digest(self.artifact_digest.as_deref()).is_some()
            && self.schema.as_ref().is_some_and(|s| !s.trim().is_empty())
            && self.target.as_ref().is_some_and(|s| !s.trim().is_empty())
    }
}

impl MastProbe {
    /// 创建指定 Work 的探针，重复阈值至少为一条事件。
    pub fn new(work: WorkUid, repetition_threshold: NonZeroUsize) -> Self {
        Self {
            work,
            repetition_threshold,
            state: RefCell::default(),
        }
    }
}

impl FailureProbe for MastProbe {
    fn inspect(&self, event: &CommittedWorkEvent) -> Vec<FailureSignal> {
        if event.work() != &self.work {
            return Vec::new();
        }

        let mut state = self.state.borrow_mut();
        let seq = event.journal_seq();
        let revision = event.revision();
        if let Some((last_seq, last_revision)) = state.last_event {
            if seq == last_seq {
                return state.last_signals.clone();
            }
            if seq < last_seq || revision <= last_revision {
                return Vec::new();
            }
            // 日志序号跨 Work 共用，同一 Work 的修订号才用于检测漏投影。
            if last_revision.next() != Some(revision) {
                state.failures = None;
                state.state_hashes = None;
                state.verified = false;
            }
        }

        let detail: EventDetail = serde_json::from_str(event.detail()).unwrap_or_default();
        let generation = match event.kind() {
            "handoff" => detail.current_generation,
            _ => detail.current_generation.or(detail.generation),
        };
        if generation.is_some() && generation > state.generation {
            state.generation = generation;
            state.verified = false;
            state.failures = None;
            state.state_hashes = None;
        }

        let stale = generation.is_some() && generation != state.generation;
        let threshold = self.repetition_threshold.get();
        let mut signals = Vec::new();
        if stale
            || detail.progress
            || matches!(event.kind(), "stepSucceeded" | "verificationPassed")
        {
            state.failures = None;
            state.state_hashes = None;
        } else {
            let failure = if event.kind() == "stepFailed" {
                event
                    .step_id()
                    .cloned()
                    .zip(parse_digest(detail.failure_digest.as_deref()))
            } else {
                None
            };
            let repeated_failure = repeated(&mut state.failures, failure, threshold);
            let repeated_state = repeated(
                &mut state.state_hashes,
                parse_digest(detail.state_hash.as_deref()),
                threshold,
            );
            if repeated_failure || repeated_state {
                signals.push(signal(
                    event,
                    "mast_no_progress_repetition",
                    format!("A failure or state repeated without progress (threshold {threshold})"),
                ));
            }
        }

        match event.kind() {
            "handoff" if !detail.usable_handoff(state.generation) => signals.push(signal(
                event,
                "mast_unusable_handoff",
                "Handoff has missing or invalid artifact metadata or generation (threshold 1)",
            )),
            "verificationPassed"
                if !stale
                    && detail.generation.is_some()
                    && detail.generation == state.generation
                    && parse_digest(detail.evidence_digest.as_deref()).is_some() =>
            {
                state.verified = true;
            }
            "completionClaim"
                if stale
                    || detail.remaining_required_steps != Some(0)
                    || detail.remaining_required_verifications != Some(0)
                    || detail.generation != state.generation
                    || !state.verified =>
            {
                signals.push(signal(
                    event,
                    "mast_premature_completion",
                    "Completion requires satisfied steps and committed verification evidence (threshold 1)",
                ));
            }
            _ => {}
        }

        state.last_event = Some((seq, revision));
        state.last_signals.clone_from(&signals);
        signals
    }
}

fn parse_digest(value: Option<&str>) -> Option<Digest> {
    Digest::parse(value?).ok()
}

fn repeated<T: Eq>(
    streak: &mut Option<(T, usize)>,
    fingerprint: Option<T>,
    threshold: usize,
) -> bool {
    let Some(fingerprint) = fingerprint else {
        *streak = None;
        return false;
    };
    let count = match streak {
        Some((last, count)) if *last == fingerprint => count.saturating_add(1),
        _ => 1,
    };
    *streak = Some((fingerprint, count));
    count >= threshold
}

fn signal(event: &CommittedWorkEvent, code: &str, summary: impl Into<String>) -> FailureSignal {
    FailureSignal {
        code: code.into(),
        severity: FailureSeverity::Error,
        // 十进制字符串保留超过 JSON 安全整数范围的日志序号。
        trigger_key: canonical_json_digest(&json!([
            event.work(),
            event.journal_seq().0.to_string(),
            code
        ])),
        evidence_seq: event.journal_seq(),
        summary: summary.into(),
    }
}
