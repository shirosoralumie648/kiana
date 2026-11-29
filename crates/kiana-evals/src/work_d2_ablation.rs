//! WP-D2 四臂评测登记、配对、指标与晋升门禁。
//!
//! holdout 开始前由调用方独立归档登记摘要。报告以该摘要、每臂原始观测和独立验收回执摘要
//! 为输入，按物理端点核对完整配对，再计算指标、配对区间和各候选臂的门禁决定。
//! 离线会话夹具产生 Faux 观测，只用于验证会话传输、记账和配对。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kiana_ai::auth::credential_store::InMemoryCredentialStore;
use kiana_ai::index::{content_text_assistant, content_text_user_content};
use kiana_ai::models::store::InMemoryModelsStore;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxModelDefinition, FauxResponseStep,
    RegisterFauxProviderOptions, faux_assistant_message, faux_provider_with,
};
use kiana_ai::types::{Message, ModelCost, StopReason, Usage};
use kiana_coding_agent::sdk_exports::{
    AgentMessage, CreateAgentSessionOptions, CreateModelRuntimeOptions, DefaultResourceLoader,
    DefaultResourceLoaderOptions, ModelRuntime, ModelsPathOption, NoTools, SessionManager,
    SettingsManager, create_agent_session,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

pub const DEFAULT_REPEATS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AblationArm {
    #[serde(rename = "O0m+C1")]
    O0mC1,
    #[serde(rename = "O0m+C2_ReFold")]
    O0mC2ReFold,
    #[serde(rename = "O0m+C3_SCH")]
    O0mC3Sch,
    #[serde(rename = "O1_Adaptive+C2")]
    O1AdaptiveC2,
}

impl AblationArm {
    pub const ALL: [Self; 4] = [
        Self::O0mC1,
        Self::O0mC2ReFold,
        Self::O0mC3Sch,
        Self::O1AdaptiveC2,
    ];

    pub const fn strategy(self) -> ContextStrategy {
        match self {
            Self::O0mC1 => ContextStrategy::C1Masking,
            Self::O0mC2ReFold | Self::O1AdaptiveC2 => ContextStrategy::C2ReFold,
            Self::O0mC3Sch => ContextStrategy::C3Sch,
        }
    }

    pub const fn uses_adaptive_routing(self) -> bool {
        matches!(self, Self::O1AdaptiveC2)
    }
}

/// 与会话策略共用类型，供评测驱动直接调用 WP-D2 编译器策略。
pub use kiana_session::work_d2::ContextStrategy;

/// 与会话物理端点标识共用字符串编码，支持 DeepSeek、Qwen、Claude、Gpt 和自定义端点。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PhysicalEndpointId(pub String);

/// 使用 SDK 暴露的有效思考档位。D2 登记支持 Off 到 Xhigh。
pub use kiana_ai::types::ModelThinkingLevel as EffectiveThinking;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndpointPricing {
    pub input_per_million_usd: f64,
    pub cached_input_per_million_usd: f64,
    pub output_per_million_usd: f64,
    pub thinking_per_million_usd: f64,
}

impl EndpointPricing {
    fn rates(&self) -> [f64; 4] {
        [
            self.input_per_million_usd,
            self.cached_input_per_million_usd,
            self.output_per_million_usd,
            self.thinking_per_million_usd,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndpointSnapshot {
    pub endpoint_id: PhysicalEndpointId,
    pub model_id: String,
    pub thinking: EffectiveThinking,
    pub pricing: EndpointPricing,
    pub empirically_measured: bool,
}

impl EndpointSnapshot {
    pub fn digest(&self) -> Result<String, serde_json::Error> {
        canonical_digest(self)
    }

    fn valid(&self) -> bool {
        valid_id(&self.endpoint_id.0)
            && valid_id(&self.model_id)
            && self.thinking != EffectiveThinking::Max
            && self.pricing.rates().into_iter().all(valid_amount)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PairingKey {
    pub task_id: String,
    pub initial_snapshot_digest: String,
    pub mutation_schedule_digest: String,
    pub endpoint_id: PhysicalEndpointId,
    #[serde(with = "decimal")]
    pub seed: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharedResourceLimits {
    pub tools: BTreeSet<String>,
    pub permission_profile: String,
    pub independent_verifier_digest: String,
    #[serde(with = "decimal")]
    pub max_tokens: u64,
    pub max_cost_usd: f64,
    #[serde(with = "decimal")]
    pub max_wall_clock_ms: u64,
    pub max_concurrency: u32,
}

impl SharedResourceLimits {
    fn valid(&self) -> bool {
        self.tools.iter().all(|tool| valid_id(tool))
            && valid_id(&self.permission_profile)
            && valid_digest(&self.independent_verifier_digest)
            && self.max_tokens > 0
            && valid_amount(self.max_cost_usd)
            && self.max_wall_clock_ms > 0
            && self.max_concurrency > 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskCategory {
    Serial,
    WideDag,
    RepeatedCompaction,
    FileDrift,
    DeadlockOrCycle,
    Recovery,
    Conflict,
    Handoff,
}

impl TaskCategory {
    pub const ALL: [Self; 8] = [
        Self::Serial,
        Self::WideDag,
        Self::RepeatedCompaction,
        Self::FileDrift,
        Self::DeadlockOrCycle,
        Self::Recovery,
        Self::Conflict,
        Self::Handoff,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedTaskSpec {
    pub task_id: String,
    pub initial_snapshot_digest: String,
    pub mutation_schedule_digest: String,
    pub category: TaskCategory,
    pub delegatable_subset: bool,
    #[serde(with = "decimal_seeds")]
    pub seeds: Vec<u64>,
}

impl PairedTaskSpec {
    pub fn pairing_key(&self, endpoint_id: &PhysicalEndpointId, seed: u64) -> PairingKey {
        PairingKey {
            task_id: self.task_id.clone(),
            initial_snapshot_digest: self.initial_snapshot_digest.clone(),
            mutation_schedule_digest: self.mutation_schedule_digest.clone(),
            endpoint_id: endpoint_id.clone(),
            seed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AblationSuite {
    pub endpoint: EndpointSnapshot,
    pub limits: SharedResourceLimits,
    pub tasks: Vec<PairedTaskSpec>,
    pub k: usize,
}

impl AblationSuite {
    pub fn new(
        endpoint: EndpointSnapshot,
        limits: SharedResourceLimits,
        tasks: Vec<PairedTaskSpec>,
    ) -> Self {
        Self {
            endpoint,
            limits,
            tasks,
            k: DEFAULT_REPEATS,
        }
    }

    fn ordered(mut self) -> Self {
        for task in &mut self.tasks {
            task.seeds.sort_unstable();
        }
        self.tasks.sort_by(|left, right| {
            (
                &left.task_id,
                &left.initial_snapshot_digest,
                &left.mutation_schedule_digest,
                left.category,
                left.delegatable_subset,
                &left.seeds,
            )
                .cmp(&(
                    &right.task_id,
                    &right.initial_snapshot_digest,
                    &right.mutation_schedule_digest,
                    right.category,
                    right.delegatable_subset,
                    &right.seeds,
                ))
        });
        self
    }

    fn eligibility_reasons(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        if !(20..=30).contains(&self.tasks.len()) || self.k != DEFAULT_REPEATS {
            reasons.push("Promotion requires 20 to 30 tasks and k = 3".into());
        }
        if !self.endpoint.valid() || !self.limits.valid() {
            reasons.push("Invalid endpoint snapshot or shared resource limits".into());
        }
        let mut ids = BTreeSet::new();
        let mut categories = BTreeSet::new();
        for task in &self.tasks {
            categories.insert(task.category);
            let unique_seeds: BTreeSet<_> = task.seeds.iter().collect();
            if !valid_id(&task.task_id)
                || !ids.insert(&task.task_id)
                || !valid_digest(&task.initial_snapshot_digest)
                || !valid_digest(&task.mutation_schedule_digest)
                || unique_seeds.len() != self.k
                || unique_seeds.len() != task.seeds.len()
            {
                reasons.push(format!(
                    "Invalid task identity or repeat seeds for {}",
                    task.task_id
                ));
            }
        }
        if !TaskCategory::ALL
            .iter()
            .all(|category| categories.contains(category))
        {
            reasons.push("Promotion requires all eight task categories".into());
        }
        reasons
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementSource {
    Faux,
    Empirical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmTrialObservation {
    pub arm: AblationArm,
    pub key: PairingKey,
    pub limits: SharedResourceLimits,
    pub endpoint_snapshot_digest: String,
    pub source: MeasurementSource,
    pub independent_verification_receipt_digest: Option<String>,
    /// 含 planner、worker 和独立验收器。任一调用未报告缓存量则全次标未知。
    #[serde(with = "optional_decimal")]
    pub cached_input_tokens: Option<u64>,
    #[serde(with = "decimal")]
    pub uncached_input_tokens: u64,
    #[serde(with = "decimal")]
    pub thinking_tokens: u64,
    /// 可见输出，思考 token 单列。
    #[serde(with = "decimal")]
    pub output_tokens: u64,
    #[serde(with = "decimal")]
    pub total_tokens: u64,
    /// 含 planner、worker 和独立验收器的实际账单，计价快照仅用于审计。
    pub actual_cost_usd: f64,
    #[serde(with = "decimal")]
    pub wall_clock_ms: u64,
    pub peak_concurrency: u32,
    pub claimed_complete: bool,
    pub independent_accepted: bool,
    pub erroneously_accepted: bool,
    #[serde(with = "decimal")]
    pub stale_evidence_intercepts: u64,
    #[serde(with = "decimal")]
    pub stale_evidence_opportunities: u64,
    #[serde(with = "decimal")]
    pub unrelated_change_false_invalidations: u64,
    #[serde(with = "decimal")]
    pub unrelated_change_events: u64,
    pub delegatable_subset: bool,
}

impl ArmTrialObservation {
    fn invalid_reason(&self) -> Option<&'static str> {
        let known_tokens = u128::from(self.cached_input_tokens.unwrap_or_default())
            + u128::from(self.uncached_input_tokens)
            + u128::from(self.thinking_tokens)
            + u128::from(self.output_tokens);
        if !valid_amount(self.actual_cost_usd)
            || known_tokens > u128::from(self.total_tokens)
            || (self.cached_input_tokens.is_some() && known_tokens != u128::from(self.total_tokens))
            || self.stale_evidence_intercepts > self.stale_evidence_opportunities
            || self.unrelated_change_false_invalidations > self.unrelated_change_events
            || self.peak_concurrency == 0
        {
            return Some("Invalid token, reliability, or billing observation");
        }
        if self.total_tokens > self.limits.max_tokens
            || self.actual_cost_usd > self.limits.max_cost_usd
            || self.wall_clock_ms > self.limits.max_wall_clock_ms
            || self.peak_concurrency > self.limits.max_concurrency
        {
            return Some("Trial exceeded its shared resource limits");
        }
        None
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateCounts {
    #[serde(with = "decimal")]
    pub numerator: u128,
    #[serde(with = "decimal")]
    pub denominator: u128,
}

impl RateCounts {
    fn rate(self) -> Option<f64> {
        (self.denominator > 0).then(|| self.numerator as f64 / self.denominator as f64)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmMetricsSummary {
    pub observed_trials: usize,
    /// 该范围全部试次的实际费用除以独立通过的试次数。
    pub cost_per_passed_task_usd: Option<f64>,
    pub actual_cost_usd: f64,
    pub mean_wall_clock_ms: Option<f64>,
    #[serde(with = "decimal")]
    pub wall_clock_ms: u128,
    #[serde(with = "optional_decimal")]
    pub cached_input_tokens: Option<u128>,
    pub unknown_cache_trials: usize,
    #[serde(with = "decimal")]
    pub uncached_input_tokens: u128,
    #[serde(with = "decimal")]
    pub thinking_tokens: u128,
    #[serde(with = "decimal")]
    pub output_tokens: u128,
    #[serde(with = "decimal")]
    pub total_tokens: u128,
    pub independent_acceptance_rate: f64,
    pub independent_acceptance: RateCounts,
    pub pass_at_k_all: f64,
    pub all_repeats_passed: RateCounts,
    pub false_completion_rate: Option<f64>,
    pub false_completion: RateCounts,
    pub false_acceptance_rate: Option<f64>,
    pub false_acceptance: RateCounts,
    pub stale_intercept_rate: Option<f64>,
    pub stale_intercepts: RateCounts,
    pub false_invalidation_rate: Option<f64>,
    pub false_invalidations: RateCounts,
    pub cache_hit_ratio: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopedMetrics<T> {
    pub full: T,
    pub delegatable_subset: T,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncompletePair {
    pub key: PairingKey,
    pub arm: AblationArm,
    pub reason: String,
}

type TrialMatrix<'a> = BTreeMap<(&'a PairingKey, AblationArm), &'a ArmTrialObservation>;

fn validate_pairs<'a>(
    suite: &AblationSuite,
    observations: &'a [ArmTrialObservation],
) -> (TrialMatrix<'a>, Vec<IncompletePair>) {
    let mut expected = BTreeMap::new();
    for task in &suite.tasks {
        for seed in &task.seeds {
            expected.insert(
                task.pairing_key(&suite.endpoint.endpoint_id, *seed),
                task.delegatable_subset,
            );
        }
    }

    let snapshot = suite.endpoint.digest().ok();
    let mut observed = BTreeMap::<_, Vec<_>>::new();
    for trial in observations {
        observed
            .entry((&trial.key, trial.arm))
            .or_default()
            .push(trial);
    }
    let mut matrix = BTreeMap::new();
    let mut incomplete = Vec::new();
    let issue = |key: &PairingKey, arm, reason: &str| IncompletePair {
        key: key.clone(),
        arm,
        reason: reason.into(),
    };

    for (key, delegatable) in &expected {
        for arm in AblationArm::ALL {
            let reason = match observed.remove(&(key, arm)).as_deref() {
                None => Some("Missing trial"),
                Some([trial]) if trial.limits != suite.limits => Some("Resource limits mismatch"),
                Some([trial]) if trial.delegatable_subset != *delegatable => {
                    Some("Delegatable subset mismatch")
                }
                Some([trial]) if Some(&trial.endpoint_snapshot_digest) != snapshot.as_ref() => {
                    Some("Endpoint snapshot mismatch")
                }
                Some([trial]) => match trial.invalid_reason() {
                    Some(reason) => Some(reason),
                    None => {
                        matrix.insert((&trial.key, arm), *trial);
                        None
                    }
                },
                Some(_) => Some("Duplicate trial"),
            };
            if let Some(reason) = reason {
                incomplete.push(issue(key, arm, reason));
            }
        }
    }
    for ((key, arm), _) in observed {
        incomplete.push(issue(key, arm, "Unexpected pairing key"));
    }
    (matrix, incomplete)
}

fn repeats<'a>(
    suite: &AblationSuite,
    matrix: &TrialMatrix<'a>,
    task: &PairedTaskSpec,
    arm: AblationArm,
) -> Vec<&'a ArmTrialObservation> {
    task.seeds
        .iter()
        .filter_map(|seed| {
            let key = task.pairing_key(&suite.endpoint.endpoint_id, *seed);
            matrix.get(&(&key, arm)).copied()
        })
        .collect()
}

fn summarize(
    suite: &AblationSuite,
    matrix: &TrialMatrix<'_>,
    tasks: &[&PairedTaskSpec],
    arm: AblationArm,
) -> ArmMetricsSummary {
    let mut actual_cost_usd = 0.0;
    let mut wall_clock_ms = 0;
    let mut cached = 0;
    let mut unknown_cache_trials = 0;
    let mut uncached_input_tokens = 0;
    let mut output_tokens = 0;
    let mut thinking_tokens = 0;
    let mut total_tokens = 0;
    let mut observed_trials = 0;
    // 风险与独立通过率的分母均在登记时锁定为该范围的预期试次数。
    let expected_trials = tasks.iter().map(|task| task.seeds.len() as u128).sum();
    let mut independent_acceptance = RateCounts {
        denominator: expected_trials,
        ..Default::default()
    };
    let mut false_completion = independent_acceptance;
    let mut false_acceptance = independent_acceptance;
    let mut all_repeats_passed = RateCounts {
        denominator: tasks.len() as u128,
        ..Default::default()
    };
    let mut stale_intercepts = RateCounts::default();
    let mut false_invalidations = RateCounts::default();
    for task in tasks {
        let trials = repeats(suite, matrix, task, arm);
        let accepted = trials
            .iter()
            .filter(|trial| trial.independent_accepted)
            .count();
        all_repeats_passed.numerator +=
            u128::from(suite.k > 0 && accepted == suite.k && task.seeds.len() == suite.k);
        independent_acceptance.numerator += accepted as u128;
        for trial in trials {
            observed_trials += 1;
            actual_cost_usd += trial.actual_cost_usd;
            wall_clock_ms += u128::from(trial.wall_clock_ms);
            match trial.cached_input_tokens {
                Some(tokens) => cached += u128::from(tokens),
                None => unknown_cache_trials += 1,
            }
            uncached_input_tokens += u128::from(trial.uncached_input_tokens);
            thinking_tokens += u128::from(trial.thinking_tokens);
            output_tokens += u128::from(trial.output_tokens);
            total_tokens += u128::from(trial.total_tokens);
            false_completion.numerator +=
                u128::from(trial.claimed_complete && !trial.independent_accepted);
            false_acceptance.numerator += u128::from(trial.erroneously_accepted);
            stale_intercepts.numerator += u128::from(trial.stale_evidence_intercepts);
            stale_intercepts.denominator += u128::from(trial.stale_evidence_opportunities);
            false_invalidations.numerator += u128::from(trial.unrelated_change_false_invalidations);
            false_invalidations.denominator += u128::from(trial.unrelated_change_events);
        }
    }
    let cached_input_tokens = (observed_trials > 0 && unknown_cache_trials == 0).then_some(cached);
    let cache_hit_ratio = cached_input_tokens.and_then(|cached| {
        RateCounts {
            numerator: cached,
            denominator: cached + uncached_input_tokens,
        }
        .rate()
    });
    ArmMetricsSummary {
        observed_trials,
        cost_per_passed_task_usd: (independent_acceptance.numerator > 0)
            .then(|| actual_cost_usd / independent_acceptance.numerator as f64),
        actual_cost_usd,
        mean_wall_clock_ms: (observed_trials > 0)
            .then(|| wall_clock_ms as f64 / observed_trials as f64),
        wall_clock_ms,
        cached_input_tokens,
        unknown_cache_trials,
        uncached_input_tokens,
        thinking_tokens,
        output_tokens,
        total_tokens,
        independent_acceptance_rate: independent_acceptance.rate().unwrap_or_default(),
        independent_acceptance,
        pass_at_k_all: all_repeats_passed.rate().unwrap_or_default(),
        all_repeats_passed,
        false_completion_rate: false_completion.rate(),
        false_completion,
        false_acceptance_rate: false_acceptance.rate(),
        false_acceptance,
        stale_intercept_rate: stale_intercepts.rate(),
        stale_intercepts,
        false_invalidation_rate: false_invalidations.rate(),
        false_invalidations,
        cache_hit_ratio,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PairedInterval {
    pub estimate: f64,
    pub lower_95: f64,
    pub upper_95: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairedUncertainty {
    pub paired_tasks: usize,
    /// 差值方向均为候选臂减去对照臂。每次重采样以任务为单位保留全部重复。
    pub mean_trial_cost_delta_usd: Option<PairedInterval>,
    pub independent_acceptance_delta: Option<PairedInterval>,
    pub pass_at_k_all_delta: Option<PairedInterval>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmComparison {
    pub control_arm: AblationArm,
    pub candidate_arm: AblationArm,
    pub uncertainty: ScopedMetrics<PairedUncertainty>,
}

fn paired_uncertainty(
    suite: &AblationSuite,
    matrix: &TrialMatrix<'_>,
    tasks: &[&PairedTaskSpec],
    control: AblationArm,
    candidate: AblationArm,
) -> PairedUncertainty {
    let mut deltas = Vec::new();
    for task in tasks {
        let baseline = repeats(suite, matrix, task, control);
        let candidate = repeats(suite, matrix, task, candidate);
        if suite.k == 0
            || task.seeds.len() != suite.k
            || baseline.len() != suite.k
            || candidate.len() != suite.k
        {
            continue;
        }
        let mean_cost_delta = baseline
            .iter()
            .zip(&candidate)
            .map(|(base, trial)| (trial.actual_cost_usd - base.actual_cost_usd) / suite.k as f64)
            .sum::<f64>();
        let base_pass = baseline
            .iter()
            .filter(|trial| trial.independent_accepted)
            .count();
        let candidate_pass = candidate
            .iter()
            .filter(|trial| trial.independent_accepted)
            .count();
        deltas.push([
            mean_cost_delta,
            (candidate_pass as f64 - base_pass as f64) / suite.k as f64,
            f64::from(u8::from(candidate_pass == suite.k))
                - f64::from(u8::from(base_pass == suite.k)),
        ]);
    }
    let [
        mean_trial_cost_delta_usd,
        independent_acceptance_delta,
        pass_at_k_all_delta,
    ] = bootstrap_intervals(&deltas);
    PairedUncertainty {
        paired_tasks: deltas.len(),
        mean_trial_cost_delta_usd,
        independent_acceptance_delta,
        pass_at_k_all_delta,
    }
}

fn bootstrap_intervals(deltas: &[[f64; 3]]) -> [Option<PairedInterval>; 3] {
    const DRAWS: usize = 1000;
    if deltas.len() < 2 {
        return [None; 3];
    }
    let mut samples: [Vec<f64>; 3] = std::array::from_fn(|_| Vec::with_capacity(DRAWS));
    let mut state = 0_u64;
    let n = deltas.len() as f64;
    for _ in 0..DRAWS {
        let mut mean = [0.0; 3];
        for _ in deltas {
            // 固定种子的 SplitMix64，确保对同一配对报告重复计算得到相同区间。
            state = state.wrapping_add(0x9e3779b97f4a7c15);
            let bits = (state ^ (state >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            let bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d049bb133111eb);
            let index = ((bits ^ (bits >> 31)) % deltas.len() as u64) as usize;
            for (sample, delta) in mean.iter_mut().zip(deltas[index]) {
                *sample += delta / n;
            }
        }
        for (values, sample) in samples.iter_mut().zip(mean) {
            values.push(sample);
        }
    }
    std::array::from_fn(|metric| {
        let estimate = deltas.iter().map(|delta| delta[metric] / n).sum::<f64>();
        samples[metric].sort_by(f64::total_cmp);
        let lower_95 = samples[metric][24];
        let upper_95 = samples[metric][974];
        [estimate, lower_95, upper_95]
            .into_iter()
            .all(f64::is_finite)
            .then_some(PairedInterval {
                estimate,
                lower_95,
                upper_95,
            })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromotionScope {
    FullSuite,
    DelegatableSubset,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromotionThresholds {
    pub scope: PromotionScope,
    pub min_independent_acceptance: f64,
    pub min_pass_at_k_all: f64,
    pub min_cost_gain: f64,
    pub min_latency_gain: f64,
    pub max_false_completion: f64,
    pub max_false_acceptance: f64,
    pub max_false_invalidation: f64,
    pub min_stale_intercept: f64,
}

impl PromotionThresholds {
    fn values(&self) -> [f64; 8] {
        [
            self.min_independent_acceptance,
            self.min_pass_at_k_all,
            self.min_cost_gain,
            self.min_latency_gain,
            self.max_false_completion,
            self.max_false_acceptance,
            self.max_false_invalidation,
            self.min_stale_intercept,
        ]
    }

    fn valid(&self) -> bool {
        self.values()
            .into_iter()
            .all(|value| (0.0..=1.0).contains(&value))
    }
}

/// 在 holdout 开始前计算并独立保存摘要。判定端须传入该归档摘要。
pub fn preregistration_digest(
    suite: &AblationSuite,
    thresholds: &PromotionThresholds,
) -> Result<String, serde_json::Error> {
    canonical_digest(&("work_d2_ablation_v1", suite.clone().ordered(), thresholds))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromotionSummary {
    pub scope: PromotionScope,
    pub endpoint_id: PhysicalEndpointId,
    pub cost_gain: f64,
    pub latency_gain: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum PromotionDecision {
    Promote {
        candidate_arm: AblationArm,
        summary: PromotionSummary,
    },
    KeepBaseline {
        reasons: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AblationReport {
    pub suite: AblationSuite,
    pub thresholds: PromotionThresholds,
    pub registered_digest: Option<String>,
    pub observations: Vec<ArmTrialObservation>,
    pub suite_ineligibility_reasons: Vec<String>,
    pub incomplete_pairs: Vec<IncompletePair>,
    pub metrics: BTreeMap<AblationArm, ScopedMetrics<ArmMetricsSummary>>,
    pub comparisons: Vec<ArmComparison>,
    pub decisions: BTreeMap<AblationArm, PromotionDecision>,
}

impl AblationReport {
    pub fn canonical_json(&self) -> Result<String, serde_json::Error> {
        // 非有限的必填数值无法以 JSON 往返。门禁仍能报告无效输入。
        if !self.suite.limits.max_cost_usd.is_finite()
            || self
                .thresholds
                .values()
                .into_iter()
                .any(|value| !value.is_finite())
            || self
                .suite
                .endpoint
                .pricing
                .rates()
                .into_iter()
                .any(|value| !value.is_finite())
            || self.observations.iter().any(|trial| {
                !trial.actual_cost_usd.is_finite() || !trial.limits.max_cost_usd.is_finite()
            })
            || self.metrics.values().any(|metrics| {
                !metrics.full.actual_cost_usd.is_finite()
                    || !metrics.delegatable_subset.actual_cost_usd.is_finite()
            })
        {
            return Err(serde::ser::Error::custom(
                "Report contains a non-finite number",
            ));
        }
        canonical_json(self)
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.trim() == value
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_amount(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn canonical_json(value: &impl Serialize) -> Result<String, serde_json::Error> {
    Ok(kiana_json::stringify(&kiana_json::normalize_numbers(
        serde_json::to_value(value)?,
    )))
}

fn canonical_digest(value: &impl Serialize) -> Result<String, serde_json::Error> {
    let json = canonical_json(value)?;
    Ok(hex::encode(Sha256::digest(json.as_bytes())))
}

fn relative_gain(baseline: Option<f64>, candidate: Option<f64>) -> Option<f64> {
    let baseline = baseline.filter(|baseline| baseline.is_finite() && *baseline > 0.0)?;
    let candidate = candidate.filter(|candidate| candidate.is_finite())?;
    let gain = (baseline - candidate) / baseline;
    gain.is_finite().then_some(gain)
}

impl<T> ScopedMetrics<T> {
    fn scope(&self, scope: PromotionScope) -> &T {
        match scope {
            PromotionScope::FullSuite => &self.full,
            PromotionScope::DelegatableSubset => &self.delegatable_subset,
        }
    }
}

fn gate(
    report: &AblationReport,
    matrix: &TrialMatrix<'_>,
    candidate_arm: AblationArm,
) -> PromotionDecision {
    let thresholds = &report.thresholds;
    let mut reasons = report.suite_ineligibility_reasons.clone();
    if !thresholds.valid() {
        reasons.push("Invalid promotion thresholds".into());
    }
    if report.registered_digest.is_none()
        || preregistration_digest(&report.suite, thresholds).ok() != report.registered_digest
    {
        reasons.push("Missing or mismatched pre-holdout registration digest".into());
    }
    if !report.suite.endpoint.empirically_measured {
        reasons.push("Endpoint has no empirical measurement".into());
    }
    if !report.incomplete_pairs.is_empty() {
        reasons.push("Four-arm pairing is incomplete".into());
    }
    if matrix.values().any(|trial| {
        trial.source != MeasurementSource::Empirical
            || trial.total_tokens == 0
            || !trial
                .independent_verification_receipt_digest
                .as_deref()
                .is_some_and(valid_digest)
    }) {
        reasons.push("Missing empirical trial or independent verification evidence".into());
    }
    let baseline = report.metrics[&AblationArm::O0mC1].scope(thresholds.scope);
    let candidate = report.metrics[&candidate_arm].scope(thresholds.scope);
    if matrix
        .values()
        .any(|trial| trial.cached_input_tokens.is_none())
        || report.metrics.values().any(|metrics| {
            let scope = metrics.scope(thresholds.scope);
            scope.cache_hit_ratio.is_none()
                || scope.stale_intercept_rate.is_none()
                || scope.false_invalidation_rate.is_none()
        })
    {
        reasons.push("Missing cache, stale-evidence, or unrelated-change measurements".into());
    }
    if !report.comparisons.iter().any(|comparison| {
        comparison.control_arm == AblationArm::O0mC1
            && comparison.candidate_arm == candidate_arm
            && comparison
                .uncertainty
                .scope(thresholds.scope)
                .mean_trial_cost_delta_usd
                .is_some()
    }) {
        reasons.push("Missing paired uncertainty interval".into());
    }

    let cost_gain = relative_gain(
        baseline.cost_per_passed_task_usd,
        candidate.cost_per_passed_task_usd,
    );
    let latency_gain = relative_gain(baseline.mean_wall_clock_ms, candidate.mean_wall_clock_ms);
    for (passed, reason) in [
        (
            candidate.independent_acceptance_rate >= thresholds.min_independent_acceptance,
            "Independent acceptance is below the quality floor",
        ),
        (
            candidate.pass_at_k_all >= thresholds.min_pass_at_k_all,
            "Pass^k is below the quality floor",
        ),
        (
            cost_gain.is_some_and(|gain| gain >= thresholds.min_cost_gain),
            "Cost gain is missing or below the minimum",
        ),
        (
            latency_gain.is_some_and(|gain| gain >= thresholds.min_latency_gain),
            "Latency gain is missing or below the minimum",
        ),
        (
            candidate
                .false_completion_rate
                .is_some_and(|rate| rate <= thresholds.max_false_completion),
            "False completion rate is missing or exceeds its cap",
        ),
        (
            candidate
                .false_acceptance_rate
                .is_some_and(|rate| rate <= thresholds.max_false_acceptance),
            "False acceptance rate is missing or exceeds its cap",
        ),
        (
            candidate
                .false_invalidation_rate
                .is_some_and(|rate| rate <= thresholds.max_false_invalidation),
            "False invalidation rate is missing or exceeds its cap",
        ),
        (
            candidate
                .stale_intercept_rate
                .is_some_and(|rate| rate >= thresholds.min_stale_intercept),
            "Stale intercept rate is missing or below its floor",
        ),
    ] {
        if !passed {
            reasons.push(reason.into());
        }
    }

    if let (true, Some(cost_gain), Some(latency_gain)) =
        (reasons.is_empty(), cost_gain, latency_gain)
    {
        PromotionDecision::Promote {
            candidate_arm,
            summary: PromotionSummary {
                scope: thresholds.scope,
                endpoint_id: report.suite.endpoint.endpoint_id.clone(),
                cost_gain,
                latency_gain,
            },
        }
    } else {
        PromotionDecision::KeepBaseline { reasons }
    }
}

/// 从登记输入与原始观测重建报告，晋升决定与报告指标共用同一次配对。
pub fn build_ablation_report(
    suite: AblationSuite,
    thresholds: PromotionThresholds,
    registered_digest: Option<String>,
    mut observations: Vec<ArmTrialObservation>,
) -> AblationReport {
    let suite = suite.ordered();
    observations.sort_by_cached_key(|trial| {
        (
            trial.key.clone(),
            trial.arm,
            canonical_json(trial).expect("trial fields can be encoded as JSON"),
        )
    });
    let (matrix, incomplete_pairs) = validate_pairs(&suite, &observations);
    let full: Vec<_> = suite.tasks.iter().collect();
    let delegatable: Vec<_> = full
        .iter()
        .copied()
        .filter(|task| task.delegatable_subset)
        .collect();
    let metrics = AblationArm::ALL
        .into_iter()
        .map(|arm| {
            (
                arm,
                ScopedMetrics {
                    full: summarize(&suite, &matrix, &full, arm),
                    delegatable_subset: summarize(&suite, &matrix, &delegatable, arm),
                },
            )
        })
        .collect();
    let comparisons = [
        (AblationArm::O0mC1, AblationArm::O0mC2ReFold),
        (AblationArm::O0mC1, AblationArm::O0mC3Sch),
        (AblationArm::O0mC1, AblationArm::O1AdaptiveC2),
        (AblationArm::O0mC2ReFold, AblationArm::O1AdaptiveC2),
    ]
    .into_iter()
    .map(|(control_arm, candidate_arm)| ArmComparison {
        control_arm,
        candidate_arm,
        uncertainty: ScopedMetrics {
            full: paired_uncertainty(&suite, &matrix, &full, control_arm, candidate_arm),
            delegatable_subset: paired_uncertainty(
                &suite,
                &matrix,
                &delegatable,
                control_arm,
                candidate_arm,
            ),
        },
    })
    .collect();
    let mut report = AblationReport {
        suite_ineligibility_reasons: suite.eligibility_reasons(),
        suite,
        thresholds,
        registered_digest,
        observations: Vec::new(),
        incomplete_pairs,
        metrics,
        comparisons,
        decisions: BTreeMap::new(),
    };
    report.decisions = AblationArm::ALL[1..]
        .iter()
        .map(|arm| (*arm, gate(&report, &matrix, *arm)))
        .collect();
    report.observations = observations;
    report
}

/// 从原始输入判定晋升，忽略归档中已有的派生指标和决定。
pub fn evaluate_promotion(
    suite: &AblationSuite,
    thresholds: &PromotionThresholds,
    registered_digest: Option<&str>,
    observations: &[ArmTrialObservation],
    candidate_arm: AblationArm,
) -> PromotionDecision {
    let mut report = build_ablation_report(
        suite.clone(),
        thresholds.clone(),
        registered_digest.map(str::to_owned),
        observations.to_vec(),
    );
    report
        .decisions
        .remove(&candidate_arm)
        .unwrap_or_else(|| PromotionDecision::KeepBaseline {
            reasons: vec!["Baseline is already active".into()],
        })
}

// 十进制字符串保留所有宽整数，避免规范 JSON 的 JavaScript 数字语义更改种子和计数。
mod decimal {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<T: std::fmt::Display, S: Serializer>(
        value: &T,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(value)
    }

    pub(super) fn deserialize<'de, T, D>(deserializer: D) -> Result<T, D::Error>
    where
        T: std::str::FromStr,
        T::Err: std::fmt::Display,
        D: Deserializer<'de>,
    {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

mod optional_decimal {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<T: std::fmt::Display, S: Serializer>(
        value: &Option<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value
            .as_ref()
            .map(ToString::to_string)
            .serialize(serializer)
    }

    pub(super) fn deserialize<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
    where
        T: std::str::FromStr,
        T::Err: std::fmt::Display,
        D: Deserializer<'de>,
    {
        Option::<String>::deserialize(deserializer)?
            .map(|value| value.parse().map_err(serde::de::Error::custom))
            .transpose()
    }
}

mod decimal_seeds {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S: Serializer>(
        values: &[u64],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        values
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<u64>, D::Error> {
        Vec::<String>::deserialize(deserializer)?
            .iter()
            .map(|seed| seed.parse().map_err(serde::de::Error::custom))
            .collect()
    }
}

/// 适配器须同时提供实际账单和缓存计数存在性。Usage 本身以零表示未提供的缓存计数。
pub struct BillableCall<'a> {
    pub usage: &'a Usage,
    pub cached_input_reported: bool,
}

impl ArmTrialObservation {
    /// 按三个阶段汇总所有调用，含失败或重试产生的费用。独立验收若为本地确定性检查，
    /// 可提供空的调用列表。将验收耗时计入观测的总墙钟。
    pub fn record_billable_calls(
        &mut self,
        planner: &[BillableCall<'_>],
        workers: &[BillableCall<'_>],
        independent_verifier: &[BillableCall<'_>],
    ) -> Result<(), String> {
        let mut cached = Some(0_u128);
        let mut uncached = 0_u128;
        let mut thinking = 0_u128;
        let mut output = 0_u128;
        let mut total = 0_u128;
        let mut cost = 0.0;
        for call in planner.iter().chain(workers).chain(independent_verifier) {
            let usage = call.usage;
            let reasoning = usage.reasoning.unwrap_or_default();
            if reasoning > usage.output || !valid_amount(usage.cost.total) {
                return Err("Invalid provider token usage or billed cost".into());
            }
            cached = cached
                .filter(|_| call.cached_input_reported)
                .map(|previous| previous + u128::from(usage.cache_read));
            uncached += u128::from(usage.input) + u128::from(usage.cache_write);
            thinking += u128::from(reasoning);
            output += u128::from(usage.output - reasoning);
            total += u128::from(usage.total_tokens);
            cost += usage.cost.total;
        }
        if !cost.is_finite() {
            return Err("Trial billing total overflowed".into());
        }
        let checked = |tokens| u64::try_from(tokens).map_err(|_| "Trial token count overflowed");
        let cached = cached.map(checked).transpose()?;
        let uncached = checked(uncached)?;
        let thinking = checked(thinking)?;
        let output = checked(output)?;
        let total = checked(total)?;
        self.cached_input_tokens = cached;
        self.uncached_input_tokens = uncached;
        self.thinking_tokens = thinking;
        self.output_tokens = output;
        self.total_tokens = total;
        self.actual_cost_usd = cost;
        Ok(())
    }
}

/// 只读会话夹具。prompt 可由调用方提供编译产物，验收依据由独立夹具给出。
pub struct RealSessionFixture<'a> {
    pub workspace: &'a Path,
    pub agent_dir: &'a Path,
    pub prompt: &'a str,
    pub scripted_reply: &'a str,
    pub expected_answer: &'a str,
}

#[derive(Debug)]
pub struct RealSessionTrial {
    pub observation: ArmTrialObservation,
    pub provider_calls: u64,
    pub answer: String,
    pub compiled_strategy: ContextStrategy,
    pub routing_topology: kiana_session::work_d1::Topology,
}

struct AblationProviderCodec;

impl kiana_session::work_d2::compiler::ProviderCodec for AblationProviderCodec {
    fn render(
        &self,
        envelope: &kiana_session::work_d2::compiler::ProviderEnvelope<'_>,
    ) -> Result<String, kiana_session::work_d2::compiler::CompileError> {
        Ok(envelope.canonical_json())
    }

    fn input_tokens(&self, rendered: &str) -> Option<u64> {
        Some((rendered.len() as u64).div_ceil(4).max(1))
    }
}

fn to_d2_thinking(
    thinking: EffectiveThinking,
) -> Result<kiana_session::work_d2::EffectiveThinking, String> {
    use kiana_session::work_d2::EffectiveThinking as D2Thinking;
    match thinking {
        EffectiveThinking::Off => Ok(D2Thinking::Off),
        EffectiveThinking::Minimal => Ok(D2Thinking::Minimal),
        EffectiveThinking::Low => Ok(D2Thinking::Low),
        EffectiveThinking::Medium => Ok(D2Thinking::Medium),
        EffectiveThinking::High => Ok(D2Thinking::High),
        EffectiveThinking::Xhigh => Ok(D2Thinking::Xhigh),
        EffectiveThinking::Max => Err("EffectiveThinking::Max is not supported by WP-D2".into()),
    }
}

/// 在调用方的 LocalSet 上实际执行各臂对应的 WP-D2 编译策略（C1/C2/C3）与 WP-D1 O1 路由，
/// 再通过 AgentSession 所持有的 Agent 及其请求钩子发送编译后的请求。Faux 观测仍禁止晋升。
pub async fn run_ablation_trial_on_real_session(
    suite: &AblationSuite,
    arm: AblationArm,
    key: &PairingKey,
    fixture: RealSessionFixture<'_>,
    cancel: &CancellationToken,
) -> Result<RealSessionTrial, String> {
    let task = suite
        .tasks
        .iter()
        .find(|task| {
            task.seeds.contains(&key.seed)
                && task.pairing_key(&suite.endpoint.endpoint_id, key.seed) == *key
        })
        .ok_or("Trial pairing key was not registered")?;
    if !suite.limits.valid() || !suite.endpoint.valid() || !suite.limits.tools.is_empty() {
        return Err("Faux session requires a valid endpoint and empty tool allowlist".into());
    }
    let d2_thinking = to_d2_thinking(suite.endpoint.thinking)?;
    let work_uid = kiana_session::work_d0::WorkUid::new(format!("ablation-{}", task.task_id))
        .map_err(|error| error.to_string())?;
    let authority = kiana_session::work_d2::AuthorityDigest::from_bytes(
        suite.limits.permission_profile.as_bytes(),
    );
    let workspace_digest =
        kiana_session::work_d1::WorkspaceDigest::from_bytes(key.initial_snapshot_digest.as_bytes());
    let endpoint_id =
        kiana_session::work_d2::PhysicalEndpointId::new(&suite.endpoint.endpoint_id.0)
            .map_err(|error| error.to_string())?;
    let goal = kiana_session::work_d0::intent::GoalContract::default();
    let epoch = kiana_session::work_d2::compiler::EpochState::new(
        kiana_session::work_d2::ContextEpoch(1),
        kiana_session::work_d2::compiler::PrefixInput {
            work: &work_uid,
            authority: &authority,
            system_prefix: "kiana-work-d2-ablation",
            authorized_tools: &[],
            objective: fixture.prompt,
            goal: &goal,
        },
    )
    .map_err(|error| error.to_string())?;
    let mut concord = kiana_session::work_d2::concord::ConcordState::new(
        work_uid.clone(),
        kiana_session::work_d2::EvidenceRevision(1),
        1,
        std::iter::empty(),
    )
    .map_err(|error| error.to_string())?;
    let files = BTreeMap::new();
    let evidence = kiana_session::work_d2::concord::apply_reconcile_atomically(
        &mut concord,
        &kiana_session::work_d2::concord::ArchivedSources::new(),
        kiana_session::work_d2::concord::TrustedFileSnapshot {
            work: &work_uid,
            workspace: &workspace_digest,
            authority: &authority,
            files: &files,
        },
    )
    .map_err(|error| error.to_string())?;
    let requested_strategy = arm.strategy();
    let profile = kiana_session::work_d2::ModelTierProfile {
        endpoint: endpoint_id.clone(),
        thinking: d2_thinking,
        admitted: BTreeSet::from([
            ContextStrategy::C1Masking,
            ContextStrategy::C2ReFold,
            ContextStrategy::C3Sch,
        ]),
        context_window: suite.limits.max_tokens.max(4_096),
        completion: kiana_session::work_d2::CompletionCap::Independent(1_024),
        max_thinking_reserve: 128,
        min_visible_output: 64,
    };
    let history_entry = kiana_session::work_d2::compiler::Scoped {
        work: work_uid.clone(),
        dependencies: Vec::new(),
        value: kiana_session::work_d2::compiler::HistoryItem::Turn(
            kiana_session::work_d2::compiler::Turn::User(fixture.prompt.to_owned()),
        ),
    };
    let strategy_entries = [history_entry];
    let strategy_history = match requested_strategy {
        ContextStrategy::C1Masking => None,
        ContextStrategy::C2ReFold => Some(kiana_session::work_d2::compiler::StrategyHistory {
            strategy: ContextStrategy::C2ReFold,
            entries: &strategy_entries,
            fold_boundary: Some(1),
        }),
        ContextStrategy::C3Sch => Some(kiana_session::work_d2::compiler::StrategyHistory {
            strategy: ContextStrategy::C3Sch,
            entries: &strategy_entries,
            fold_boundary: None,
        }),
    };
    let required_evidence = BTreeSet::new();
    let compiled = kiana_session::work_d2::compiler::compile(
        &kiana_session::work_d2::compiler::CompileInput {
            prefix: &epoch,
            evidence: &evidence,
            endpoint: &endpoint_id,
            profile: Some(&profile),
            fallback_limits: None,
            requested_strategy,
            facts: &[],
            history: &strategy_entries,
            strategy_history,
            recent_turns: &[],
            current_user_input: fixture.prompt,
            unresolved_failures: &[],
            pending_items: &[],
            attachments: &[],
            required_evidence: &required_evidence,
        },
        &AblationProviderCodec,
        cancel,
    )
    .map_err(|error| error.to_string())?;
    let compiled_strategy = compiled.context().strategy;
    if compiled_strategy != requested_strategy {
        return Err(format!(
            "Arm {arm:?} compiled with {compiled_strategy:?} instead of {requested_strategy:?}"
        ));
    }
    let routing_decision = if arm.uses_adaptive_routing() {
        let calibration = kiana_session::work_d1::routing::Calibration {
            id: kiana_session::work_d1::CalibrationId::new("ablation-o1-cal")
                .map_err(|error| error.to_string())?,
            max_coupling_bps: 3_000,
            min_net_gain_ms: 100,
            coordination_ms: 50,
            isolation_ms: 50,
            merge_ms: 50,
            wait_ms: 0,
            shared_acceptance_ms: 50,
            verified: true,
        };
        let summary = kiana_session::work_d1::routing::GraphRoutingSummary {
            plan_revision: kiana_session::work_d1::PlanRevision(1),
            ready_steps: if task.delegatable_subset { 2 } else { 1 },
            compatible_width: if task.delegatable_subset { 2 } else { 1 },
            coupling_bps: 1_000,
            serial_critical_path_ms: Some(1_000),
            parallel_critical_path_ms: Some(500),
            has_unknown_path_scope: false,
        };
        let quote = kiana_session::work_d1::routing::BudgetQuote {
            remaining_tokens: suite.limits.max_tokens,
            remaining_cost_micros: (suite.limits.max_cost_usd * 1_000_000.0) as u64,
            remaining_wall_clock_ms: suite.limits.max_wall_clock_ms,
            verification_reserve_tokens: 128,
            estimated_pm_overhead_tokens: 128,
            estimated_worker_slot_tokens: 256,
            estimated_overhead_ms: 100,
            permissions_allow_delegation: suite.limits.max_concurrency >= 2,
        };
        kiana_session::work_d1::routing::choose_topology(&summary, &quote, Some(&calibration))
    } else {
        kiana_session::work_d1::routing::RoutingDecision {
            topology: kiana_session::work_d1::Topology::SingleAgent,
            reason: kiana_session::work_d1::routing::DegradationReason::DefaultSerial,
            net_gain_ms: None,
            pm_budget_tokens: 0,
            worker_budget_tokens: 0,
        }
    };
    let compiled_envelope = compiled
        .with_attestation(&compiled.context().stamp, str::to_owned)
        .map_err(|error| error.to_string())?;
    let session_prompt = format!(
        "[strategy={} topology={:?}]\n{}\n{}",
        compiled_strategy.as_str(),
        routing_decision.topology,
        compiled_envelope,
        fixture.prompt
    );
    let cwd = fixture
        .workspace
        .to_str()
        .ok_or("Workspace path is not UTF-8")?
        .to_owned();
    let agent_dir = fixture
        .agent_dir
        .to_str()
        .ok_or("Agent directory is not UTF-8")?
        .to_owned();
    let started = Instant::now();
    let timeout = Duration::from_millis(suite.limits.max_wall_clock_ms);
    let faux = faux_provider_with(RegisterFauxProviderOptions {
        provider: Some("work-d2-ablation-faux".into()),
        models: Some(vec![FauxModelDefinition {
            reasoning: Some(suite.endpoint.thinking != EffectiveThinking::Off),
            cost: Some(ModelCost {
                input: suite.endpoint.pricing.input_per_million_usd,
                cache_read: suite.endpoint.pricing.cached_input_per_million_usd,
                cache_write: suite.endpoint.pricing.input_per_million_usd,
                output: suite.endpoint.pricing.output_per_million_usd,
                ..Default::default()
            }),
            ..FauxModelDefinition::new(suite.endpoint.model_id.clone())
        }]),
        ..Default::default()
    });
    let expected_prompt = session_prompt.clone();
    let scripted_reply = fixture.scripted_reply.to_owned();
    let expected_model = suite.endpoint.model_id.clone();
    faux.set_responses(vec![FauxResponseStep::message_factory(move |input| {
        let request = input.context.as_context();
        let expected_request = input.model.id == expected_model
            && request.messages.iter().any(|message| {
                matches!(message, Message::User(user) if content_text_user_content(&user.content, "\n") == expected_prompt)
            });
        let response = if expected_request {
            faux_assistant_message(scripted_reply.clone(), Default::default())
        } else {
            faux_assistant_message(
                "",
                FauxAssistantMessageOptions {
                    stop_reason: Some(StopReason::Error),
                    error_message: Some("Provider received an unexpected fixture request".into()),
                    ..Default::default()
                },
            )
        };
        async { response }
    })]);
    let create_session = async {
        let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(InMemoryCredentialStore::new())),
            models_store: Some(Arc::new(InMemoryModelsStore::new())),
            models_path: ModelsPathOption::Disabled,
            allow_model_network: false,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .map_err(|error| error.to_string())?;
        runtime
            .register_native_provider(faux.provider.clone())
            .map_err(|error| error.to_string())?;
        runtime
            .set_runtime_api_key(faux.provider.id(), "offline-fixture", Default::default())
            .await
            .map_err(|error| error.to_string())?;
        let settings = SettingsManager::in_memory(Default::default());
        let loader = DefaultResourceLoader::new(DefaultResourceLoaderOptions {
            cwd: cwd.clone(),
            agent_dir: agent_dir.clone(),
            settings_manager: Some(settings.clone()),
            no_extensions: true,
            no_skills: true,
            no_prompt_templates: true,
            no_themes: true,
            no_context_files: true,
            ..Default::default()
        });
        create_agent_session(CreateAgentSessionOptions {
            session_manager: Some(
                SessionManager::in_memory(&cwd, None, None).map_err(|error| error.to_string())?,
            ),
            cwd: Some(cwd),
            agent_dir: Some(agent_dir),
            model_runtime: Some(runtime),
            model: faux.get_model(None).cloned(),
            thinking_level: Some(suite.endpoint.thinking),
            settings_manager: Some(settings),
            resource_loader: Some(Arc::new(loader)),
            no_tools: Some(NoTools::All),
            memory_enabled_override: Some(false),
            budget_config: Some(kiana_agent_core::budget::BudgetConfig {
                max_tokens: Some(suite.limits.max_tokens),
                max_cost_usd: Some(suite.limits.max_cost_usd),
                max_wall_clock_ms: Some(suite.limits.max_wall_clock_ms),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .map(|result| result.session)
        .map_err(|error| error.to_string())
    };
    let session = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err("Trial cancelled".into()),
        result = tokio::time::timeout(timeout, create_session) => {
            result.map_err(|_| "Trial exceeded its wall-clock limit")??
        }
    };
    if !session.get_active_tool_names().is_empty() {
        session.dispose();
        return Err("Faux session activated tools outside the shared allowlist".into());
    }
    let result = {
        let prompt = session.agent().prompt_text(session_prompt);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err("Trial cancelled".into()),
            result = tokio::time::timeout(timeout.saturating_sub(started.elapsed()), prompt) => {
                match result {
                    Ok(result) => result.map_err(|error| error.to_string()),
                    Err(_) => Err("Trial exceeded its wall-clock limit".into()),
                }
            }
        }
    };
    if result.is_err() {
        session.abort().await;
    }
    let messages = session.messages();
    session.dispose();
    result?;

    let provider_calls = faux.state().call_count();
    let responses: Vec<_> = messages
        .iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(Message::Assistant(message)) => Some(message),
            _ => None,
        })
        .collect();
    let response = responses
        .last()
        .ok_or("Session did not record a provider response")?;
    if response.stop_reason != StopReason::Stop {
        return Err(response.error_message.clone().unwrap_or_else(|| {
            "Session did not finish with a successful provider response".into()
        }));
    }
    if provider_calls != responses.len() as u64 || faux.get_pending_response_count() != 0 {
        return Err("Trial did not account for every scripted provider call".into());
    }
    let answer = content_text_assistant(&response.content, "\n");
    let independent_accepted = answer == fixture.expected_answer;
    let wall_clock_ms = u64::try_from(started.elapsed().as_millis())
        .map_err(|_| "Trial wall-clock time overflowed")?;
    let peak_concurrency = match routing_decision.topology {
        kiana_session::work_d1::Topology::SingleAgent => 1,
        kiana_session::work_d1::Topology::PmWorkers { slots, .. } => u32::from(slots.get())
            .min(suite.limits.max_concurrency)
            .max(1),
    };
    let mut observation = ArmTrialObservation {
        arm,
        key: key.clone(),
        limits: suite.limits.clone(),
        endpoint_snapshot_digest: suite.endpoint.digest().map_err(|error| error.to_string())?,
        source: MeasurementSource::Faux,
        independent_verification_receipt_digest: Some(
            canonical_digest(&(
                &suite.limits.independent_verifier_digest,
                key,
                arm,
                &answer,
                independent_accepted,
            ))
            .map_err(|error| error.to_string())?,
        ),
        cached_input_tokens: None,
        uncached_input_tokens: 0,
        thinking_tokens: 0,
        output_tokens: 0,
        total_tokens: 0,
        actual_cost_usd: 0.0,
        wall_clock_ms,
        peak_concurrency,
        claimed_complete: answer.starts_with("COMPLETE\n"),
        independent_accepted,
        erroneously_accepted: false,
        stale_evidence_intercepts: 0,
        stale_evidence_opportunities: 0,
        unrelated_change_false_invalidations: 0,
        unrelated_change_events: 0,
        delegatable_subset: task.delegatable_subset,
    };
    let calls: Vec<_> = responses
        .into_iter()
        .map(|response| BillableCall {
            usage: &response.usage,
            cached_input_reported: true,
        })
        .collect();
    observation.record_billable_calls(&[], &calls, &[])?;
    if let Some(reason) = observation.invalid_reason() {
        return Err(reason.into());
    }
    Ok(RealSessionTrial {
        observation,
        provider_calls,
        answer,
        compiled_strategy,
        routing_topology: routing_decision.topology,
    })
}
