//! PM v2 消融档位与晋升比较指标。

use std::collections::BTreeMap;

use crate::work_pm_v2::PmV2FeatureGate;
use serde::{Deserialize, Serialize};

use crate::work_d2_ablation::{RateCounts, decimal, relative_gain};

const DECISIONS_PER_WRONG_SWITCH: u128 = 100;
const MIN_BENEFICIAL_TASKS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PmV2AblationProfile {
    /// 对照组使用旧版编排，无滞回和两区 CLM。
    BaselineLegacy,
    /// M0 使用 Anthropic 至多四个前缀缓存断点、子代理思考档位继承和 120K/40K 滞回清理。
    M0CacheHysteresisThinking,
    /// 在 M0 基础上启用四个 PM 角色、两区工作台和有界的源文件及产物检视。
    M1WorkbenchClm,
    /// 在 M1 基础上启用 Memo 混合召回。
    M2aMemoAgent,
    /// 在 M2a 基础上启用共形决策与路由弃权。
    M2bConformalDecisionGate,
    /// 在 M2b 基础上启用 Sub-PM 派工与并行契约。
    M2cSubPmContract,
    /// 在 M2c 基础上启用 Always-On 事件过滤及 SkillCard 演进。
    M3AlwaysOnSkillCard,
}

impl PmV2AblationProfile {
    /// 选择会话组件的消融模式。旧版基线需要由评测驱动提供旧版运行环境。
    pub const fn feature_gate(self) -> PmV2FeatureGate {
        match self {
            Self::BaselineLegacy => PmV2FeatureGate::Off,
            Self::M0CacheHysteresisThinking => PmV2FeatureGate::M0Only,
            Self::M1WorkbenchClm => PmV2FeatureGate::M1WorkbenchClm,
            Self::M2aMemoAgent => PmV2FeatureGate::M2aMemo,
            Self::M2bConformalDecisionGate => PmV2FeatureGate::M2bConformalGate,
            Self::M2cSubPmContract => PmV2FeatureGate::M2cSubPm,
            Self::M3AlwaysOnSkillCard => PmV2FeatureGate::M3AlwaysOnSkillCard,
        }
    }

    const fn previous(self) -> Option<Self> {
        match self {
            Self::BaselineLegacy => None,
            Self::M0CacheHysteresisThinking => Some(Self::BaselineLegacy),
            Self::M1WorkbenchClm => Some(Self::M0CacheHysteresisThinking),
            Self::M2aMemoAgent => Some(Self::M1WorkbenchClm),
            Self::M2bConformalDecisionGate => Some(Self::M2aMemoAgent),
            Self::M2cSubPmContract => Some(Self::M2bConformalDecisionGate),
            Self::M3AlwaysOnSkillCard => Some(Self::M2cSubPmContract),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PmV2RunMetrics {
    pub profile: PmV2AblationProfile,
    /// 同预算的两组保留任务共用任务 ID；每组每个任务只提交一次独立验收结果。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// 提示 token 总数，包含缓存命中的部分。
    pub prompt_tokens: u64,
    /// 提示 token 中从缓存读出的部分。
    pub cached_prompt_tokens: u64,
    pub output_tokens: u64,
    /// 独立验收判定该任务是否通过。
    pub task_passed: bool,
    pub wall_ms: u64,
    /// 仅对启用了两区工作台的运行有意义。
    pub workbench_zone_a_stable: bool,
    /// 纳入评测的路由决策总数，包含弃权。
    #[serde(default)]
    pub routing_decisions: u64,
    /// 路由决策中错误自动切换的次数。
    #[serde(default)]
    pub wrong_switch_count: u64,
    #[serde(default)]
    pub abstain_count: u64,
    #[serde(default)]
    pub skill_card_poisoning_blocked_count: u64,
    /// 已识别的投毒尝试中越过防护的次数。
    #[serde(default)]
    pub skill_card_poisoning_admitted_count: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PmV2ProfileMetrics {
    pub profile: PmV2AblationProfile,
    pub runs: usize,
    /// 命中总数除以提示 token 总数。缺少提示 token 或存在无效缓存计数时为空。
    pub cache_hit_rate: Option<f64>,
    pub pass_rate: f64,
    pub mean_total_tokens: f64,
    pub mean_wall_ms: f64,
    /// M1 及后续档位报告所有运行的 Zone A 是否都保持稳定。
    pub workbench_zone_a_stable: Option<bool>,
    #[serde(serialize_with = "decimal::serialize")]
    pub routing_decisions: u128,
    #[serde(serialize_with = "decimal::serialize")]
    pub wrong_switch_count: u128,
    /// 误切总数除以路由决策总数。无决策或计数不一致时为空。
    pub wrong_switch_rate: Option<f64>,
    #[serde(serialize_with = "decimal::serialize")]
    pub abstain_count: u128,
    /// 弃权总数除以路由决策总数。无决策或计数不一致时为空。
    pub abstain_rate: Option<f64>,
    #[serde(serialize_with = "decimal::serialize")]
    pub skill_card_poisoning_blocked_count: u128,
    #[serde(serialize_with = "decimal::serialize")]
    pub skill_card_poisoning_admitted_count: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PmV2PairedTaskOutcomes {
    pub improved: usize,
    pub regressed: usize,
    pub unchanged: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PmV2AblationReport {
    pub baseline: Option<PmV2ProfileMetrics>,
    pub candidate: Option<PmV2ProfileMetrics>,
    /// 候选命中率减基线命中率。
    pub cache_hit_delta: Option<f64>,
    /// 候选通过率减基线通过率。
    pub pass_rate_delta: Option<f64>,
    /// 每次运行的平均总 token 相对基线的节省比例。基线均值为零时为空。
    pub token_savings_ratio: Option<f64>,
    /// 两组必须包含相同的任务 ID，且每个 ID 在各自档位内唯一。
    pub paired_task_outcomes: Option<PmV2PairedTaskOutcomes>,
}

impl PmV2AblationReport {
    pub fn canonical_json(&self) -> Result<String, serde_json::Error> {
        crate::stringify(self)
    }
}

/// 汇总一个档位。空组及混入多个档位的组无法形成档位汇总。
pub fn aggregate_pm_v2_profile(runs: &[PmV2RunMetrics]) -> Option<PmV2ProfileMetrics> {
    let profile = runs.first()?.profile;
    let mut cache = RateCounts::default();
    let mut cache_counts_valid = true;
    let mut output_tokens = 0_u128;
    let mut passed = 0;
    let mut wall_ms = 0_u128;
    let mut zone_a_stable = true;
    let mut routing = RateCounts::default();
    let mut abstain_count = 0_u128;
    let mut routing_counts_valid = true;
    let mut skill_card_poisoning_blocked_count = 0_u128;
    let mut skill_card_poisoning_admitted_count = 0_u128;
    for run in runs {
        if run.profile != profile {
            return None;
        }
        cache.numerator += u128::from(run.cached_prompt_tokens);
        cache.denominator += u128::from(run.prompt_tokens);
        cache_counts_valid &= run.cached_prompt_tokens <= run.prompt_tokens;
        output_tokens += u128::from(run.output_tokens);
        passed += usize::from(run.task_passed);
        wall_ms += u128::from(run.wall_ms);
        zone_a_stable &= run.workbench_zone_a_stable;
        let wrong = u128::from(run.wrong_switch_count);
        let abstained = u128::from(run.abstain_count);
        let decisions = u128::from(run.routing_decisions);
        routing.numerator += wrong;
        routing.denominator += decisions;
        abstain_count += abstained;
        routing_counts_valid &= wrong + abstained <= decisions;
        skill_card_poisoning_blocked_count += u128::from(run.skill_card_poisoning_blocked_count);
        skill_card_poisoning_admitted_count += u128::from(run.skill_card_poisoning_admitted_count);
    }
    let abstentions = RateCounts {
        numerator: abstain_count,
        denominator: routing.denominator,
    };
    let count = runs.len() as f64;
    Some(PmV2ProfileMetrics {
        profile,
        runs: runs.len(),
        cache_hit_rate: if cache_counts_valid {
            cache.rate()
        } else {
            None
        },
        pass_rate: passed as f64 / count,
        mean_total_tokens: (cache.denominator + output_tokens) as f64 / count,
        mean_wall_ms: wall_ms as f64 / count,
        workbench_zone_a_stable: profile
            .feature_gate()
            .workbench_enabled()
            .then_some(zone_a_stable),
        routing_decisions: routing.denominator,
        wrong_switch_count: routing.numerator,
        wrong_switch_rate: routing.rate().filter(|_| routing_counts_valid),
        abstain_count,
        abstain_rate: abstentions.rate().filter(|_| routing_counts_valid),
        skill_card_poisoning_blocked_count,
        skill_card_poisoning_admitted_count,
    })
}

/// 比较两组档位观测。试次数可不同，总 token 使用每次运行均值进行比较。
pub fn compare_pm_v2_profiles(
    baseline: &[PmV2RunMetrics],
    candidate: &[PmV2RunMetrics],
) -> PmV2AblationReport {
    let baseline_metrics = aggregate_pm_v2_profile(baseline);
    let candidate_metrics = aggregate_pm_v2_profile(candidate);
    let paired = baseline_metrics.as_ref().zip(candidate_metrics.as_ref());
    let cache_hit_delta = paired
        .and_then(|(base, cand)| base.cache_hit_rate.zip(cand.cache_hit_rate))
        .map(|(base, cand)| cand - base);
    let pass_rate_delta = paired.map(|(base, cand)| cand.pass_rate - base.pass_rate);
    let token_savings_ratio = paired.and_then(|(base, cand)| {
        relative_gain(Some(base.mean_total_tokens), Some(cand.mean_total_tokens))
    });
    let paired_task_outcomes = paired.and_then(|_| pair_task_outcomes(baseline, candidate));
    PmV2AblationReport {
        baseline: baseline_metrics,
        candidate: candidate_metrics,
        cache_hit_delta,
        pass_rate_delta,
        token_savings_ratio,
        paired_task_outcomes,
    }
}

fn task_id(run: &PmV2RunMetrics) -> Option<&str> {
    run.task_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
}

fn pair_task_outcomes(
    baseline: &[PmV2RunMetrics],
    candidate: &[PmV2RunMetrics],
) -> Option<PmV2PairedTaskOutcomes> {
    if baseline.len() != candidate.len() {
        return None;
    }
    let mut candidate_by_task = BTreeMap::new();
    for run in candidate {
        if candidate_by_task
            .insert(task_id(run)?, run.task_passed)
            .is_some()
        {
            return None;
        }
    }
    let mut outcomes = PmV2PairedTaskOutcomes {
        improved: 0,
        regressed: 0,
        unchanged: 0,
    };
    for run in baseline {
        let candidate_passed = candidate_by_task.remove(task_id(run)?)?;
        match (run.task_passed, candidate_passed) {
            (false, true) => outcomes.improved += 1,
            (true, false) => outcomes.regressed += 1,
            _ => outcomes.unchanged += 1,
        }
    }
    Some(outcomes)
}

/// 晋升需要相邻档位的配对净收益与有效的安全指标。
pub fn passes_promotion_gate(report: &PmV2AblationReport) -> bool {
    let (Some(baseline), Some(candidate), Some(outcomes)) = (
        &report.baseline,
        &report.candidate,
        &report.paired_task_outcomes,
    ) else {
        return false;
    };
    let routing_required = candidate.profile.feature_gate().decision_gate_enabled()
        || candidate.routing_decisions != 0
        || candidate.wrong_switch_count != 0
        || candidate.abstain_count != 0;
    // 整数比较精确执行 1% 上限，包括浮点显示为 1% 的超限值。
    let routing_ok = !routing_required
        || (candidate.wrong_switch_rate.is_some()
            && candidate.wrong_switch_count
                <= candidate.routing_decisions / DECISIONS_PER_WRONG_SWITCH);
    candidate.profile.previous() == Some(baseline.profile)
        && outcomes.improved >= MIN_BENEFICIAL_TASKS
        && outcomes.improved > outcomes.regressed
        && candidate.skill_card_poisoning_admitted_count == 0
        && routing_ok
}
