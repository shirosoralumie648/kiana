//! Model thinking capabilities, budget overrides, and conservative level selection.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::bedrock_converse_stream::{is_anthropic_claude_model, supports_adaptive_thinking};
use crate::api::google_shared::uses_google_thinking_level;
use crate::types::{Model, ModelThinkingLevel, ThinkingLevel};

/// Thinking levels in order from weakest to strongest.
pub const EXTENDED_THINKING_LEVELS: [ModelThinkingLevel; 7] = [
    ModelThinkingLevel::Off,
    ModelThinkingLevel::Minimal,
    ModelThinkingLevel::Low,
    ModelThinkingLevel::Medium,
    ModelThinkingLevel::High,
    ModelThinkingLevel::Xhigh,
    ModelThinkingLevel::Max,
];

impl From<ThinkingLevel> for ModelThinkingLevel {
    fn from(level: ThinkingLevel) -> Self {
        match level {
            ThinkingLevel::Minimal => Self::Minimal,
            ThinkingLevel::Low => Self::Low,
            ThinkingLevel::Medium => Self::Medium,
            ThinkingLevel::High => Self::High,
            ThinkingLevel::Xhigh => Self::Xhigh,
            ThinkingLevel::Max => Self::Max,
        }
    }
}

impl ModelThinkingLevel {
    /// Converts a model level to the positive reasoning level used by requests.
    pub const fn as_reasoning(self) -> Option<ThinkingLevel> {
        match self {
            Self::Off => None,
            Self::Minimal => Some(ThinkingLevel::Minimal),
            Self::Low => Some(ThinkingLevel::Low),
            Self::Medium => Some(ThinkingLevel::Medium),
            Self::High => Some(ThinkingLevel::High),
            Self::Xhigh => Some(ThinkingLevel::Xhigh),
            Self::Max => Some(ThinkingLevel::Max),
        }
    }
}

/// Optional token budgets for each model thinking level.
///
/// The model's compatibility object stores this metadata under `thinkingBudgets`.
/// It is read by adapters that support explicit token budgets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelThinkingBudgets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimal: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub medium: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xhigh: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u64>,
}

impl ModelThinkingBudgets {
    /// Returns the configured override for one reasoning level.
    pub const fn for_level(&self, level: ThinkingLevel) -> Option<u64> {
        match level {
            ThinkingLevel::Minimal => self.minimal,
            ThinkingLevel::Low => self.low,
            ThinkingLevel::Medium => self.medium,
            ThinkingLevel::High => self.high,
            ThinkingLevel::Xhigh => self.xhigh,
            ThinkingLevel::Max => self.max,
        }
    }
}

impl Model {
    /// Returns model-level reasoning budgets from the model's compatibility metadata.
    pub fn thinking_budgets(&self) -> Option<ModelThinkingBudgets> {
        let budgets = self.compat.as_ref()?.get("thinkingBudgets")?;
        ModelThinkingBudgets::deserialize(budgets).ok()
    }
}

fn supports_unmapped_budget_levels(model: &Model) -> bool {
    let compat = |key| model.compat.as_ref().and_then(|value| value.get(key));
    match model.api.as_str() {
        "anthropic-messages" => {
            compat("forceAdaptiveThinking").and_then(Value::as_bool) != Some(true)
                && compat("supportsMidConvoEffort").and_then(Value::as_bool) != Some(true)
        }
        "bedrock-converse-stream" => {
            is_anthropic_claude_model(model)
                && !supports_adaptive_thinking(&model.id, Some(&model.name))
        }
        "google-generative-ai" | "google-vertex" => !uses_google_thinking_level(model),
        "openai-completions" => {
            compat("supportsReasoningEffort").and_then(Value::as_bool) == Some(false)
                && (compat("supportsThinkingTokenBudget").and_then(Value::as_bool) == Some(true)
                    || compat("thinkingTokenBudgetField")
                        .and_then(Value::as_str)
                        .is_some())
        }
        _ => false,
    }
}

/// Returns the model's supported levels from weakest to strongest.
///
/// A null mapping explicitly disables a level. The compatibility field
/// `thinkingSupportedLevels` restricts the result to the configured levels and
/// can enable an unmapped tier using the adapter's native wire value. Without
/// that list, unmapped `xhigh` and `max` require a numeric budget adapter.
pub fn get_supported_thinking_levels(model: &Model) -> Vec<ModelThinkingLevel> {
    if model.reasoning != Some(true) {
        return vec![ModelThinkingLevel::Off];
    }
    let explicit_levels = model
        .compat
        .as_ref()
        .and_then(|compat| compat.get("thinkingSupportedLevels"))
        .and_then(|levels| Vec::<ModelThinkingLevel>::deserialize(levels).ok());
    let supports_upper_budgets =
        explicit_levels.is_none() && supports_unmapped_budget_levels(model);
    EXTENDED_THINKING_LEVELS
        .iter()
        .copied()
        .filter(|level| {
            let mapped = model
                .thinking_level_map
                .as_ref()
                .and_then(|map| map.get(level));
            match (mapped, &explicit_levels) {
                (Some(None), _) => false,
                (_, Some(levels)) => levels.contains(level),
                (Some(Some(_)), None) => true,
                (None, None)
                    if matches!(level, ModelThinkingLevel::Xhigh | ModelThinkingLevel::Max) =>
                {
                    supports_upper_budgets
                }
                (None, None) => true,
            }
        })
        .collect()
}

/// Why the effective thinking level differs from the requested level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingClampReason {
    /// The requested level is unsupported. A lower reasoning level is available.
    UnsupportedLevel,
    /// There is no supported reasoning level.
    ReasoningUnavailable,
    /// 模型不能关闭思考，已改用最低支持档（请求的档位比最低档更低或就是 `Off`）。
    MinimumSupportedReasoning,
}

/// The requested level, effective level, and reason for any change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThinkingClampInfo {
    pub requested: ModelThinkingLevel,
    pub effective: ModelThinkingLevel,
    pub clamped: bool,
    pub reason: Option<ThinkingClampReason>,
}

/// Selects the closest supported level at or below the request.
///
/// 模型能关闭思考时，请求 `Off` 保持 `Off`，低于最低推理档的请求收窄到 `Off` 并返回
/// [`ThinkingClampReason::UnsupportedLevel`]；模型不能关闭思考（`off: None`）时，
/// 显式 `Off` 和低于最低档的请求都改用最低支持档，并返回
/// [`ThinkingClampReason::MinimumSupportedReasoning`]，不会省略思考参数。
pub fn clamp_thinking_level_with_info(
    model: &Model,
    requested: ModelThinkingLevel,
) -> ThinkingClampInfo {
    use ModelThinkingLevel::Off;
    use ThinkingClampReason::{MinimumSupportedReasoning, ReasoningUnavailable, UnsupportedLevel};

    let available = get_supported_thinking_levels(model);
    let can_disable = available.contains(&Off);
    let mut reasoning_levels = available.into_iter().filter(|level| *level != Off);
    let (effective, reason) = if requested == Off && can_disable {
        (Off, None)
    } else if let Some(lowest) = reasoning_levels.next() {
        if requested == Off || lowest > requested {
            if can_disable {
                (Off, Some(UnsupportedLevel))
            } else {
                (lowest, Some(MinimumSupportedReasoning))
            }
        } else {
            let effective = reasoning_levels
                .take_while(|level| *level <= requested)
                .last()
                .unwrap_or(lowest);
            (
                effective,
                (effective != requested).then_some(UnsupportedLevel),
            )
        }
    } else {
        (Off, Some(ReasoningUnavailable))
    };
    ThinkingClampInfo {
        requested,
        effective,
        clamped: effective != requested,
        reason,
    }
}

/// Returns the conservative effective thinking level from [`clamp_thinking_level_with_info`].
pub fn clamp_thinking_level(model: &Model, level: ModelThinkingLevel) -> ModelThinkingLevel {
    clamp_thinking_level_with_info(model, level).effective
}

#[cfg(test)]
mod tests;
