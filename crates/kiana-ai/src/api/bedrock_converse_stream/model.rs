//! 从候选模型标识判断 Bedrock 的推理能力和所需参数，兼容推理配置文件包装的模型。

use super::client_config::get_configured_bedrock_region;
use super::options::BedrockOptions;
use crate::api::simple_options::{
    clamp_thinking_budget_to_answer_room, thinking_budget_for_model_level,
};
use crate::models::clamp_thinking_level;
use crate::types::{CacheRetention, Model, ModelThinkingLevel, ProviderEnv, ThinkingLevel};
use crate::utils::provider_env::get_provider_env_value;
use serde_json::{Map, Value};

/// `THINKING_BINDING_CONTROLS_BETA`。
///
/// 自适应思考配合 `thinking.block_binding`（前缀不匹配时丢弃该块）所需的 beta 名；
/// 只有非 GovCloud 且模型支持时才写进 `anthropic_beta`。
pub const THINKING_BINDING_CONTROLS_BETA: &str = "thinking-binding-controls-2026-08-01";

// ---------------------------------------------------------------------------
// 模型能力判定
// ---------------------------------------------------------------------------

/// `getModelMatchCandidates(modelId, modelName?)`。
///
/// 返回用于“按子串识别模型家族”的候选字符串：`model_id`（以及可选的 `model_name`）
/// 各自转小写，并额外生成一个把空白/`_`/`.`/`:` 连续段替换成 `-` 的变体
/// （对应 TS 的 `/[\s_.:]+/g`）。例如 `us.anthropic.claude-opus-4-8` 与
/// `Claude Opus 4.8` 都能命中 `opus-4-8`。
///
/// 这是纯字符串匹配，不查模型目录；ARN 形式的 id 里没有模型名时靠 `model.name` 兜底，
/// 所以下面所有能力判定都同时接收 id 与 name。
pub fn get_model_match_candidates(model_id: &str, model_name: Option<&str>) -> Vec<String> {
    let values: Vec<&str> = match model_name {
        Some(name) => vec![model_id, name],
        None => vec![model_id],
    };
    let mut result = Vec::new();
    for value in values {
        let lower = value.to_lowercase();
        result.push(lower.clone());
        // /[\s_.:]+/g → "-"
        let mut replaced = String::new();
        let mut in_separator = false;
        for ch in lower.chars() {
            if ch.is_whitespace() || ch == '_' || ch == '.' || ch == ':' {
                if !in_separator {
                    replaced.push('-');
                    in_separator = true;
                }
            } else {
                replaced.push(ch);
                in_separator = false;
            }
        }
        result.push(replaced);
    }
    result
}

/// `supportsAdaptiveThinking(modelId, modelName)`。
///
/// 候选字符串里出现 `opus-4-6` / `opus-4-7` / `opus-4-8` / `opus-5` / `sonnet-4-6` /
/// `sonnet-5` / `haiku-5` / `fable-5` 任一子串即为真。判定结果决定
/// [`build_additional_model_request_fields`] 发自适应思考
/// （`thinking.type = "adaptive"`）还是固定 `budget_tokens`。
pub fn supports_adaptive_thinking(model_id: &str, model_name: Option<&str>) -> bool {
    let candidates = get_model_match_candidates(model_id, model_name);
    candidates.iter().any(|candidate| {
        [
            "opus-4-6",
            "opus-4-7",
            "opus-4-8",
            "opus-5",
            "sonnet-4-6",
            "sonnet-5",
            "haiku-5",
            "fable-5",
        ]
        .iter()
        .any(|needle| candidate.contains(needle))
    })
}

/// `supportsNativeXhighEffort(model)`。
///
/// 支持原生 `xhigh` 档位的家族：`opus-4-7` / `opus-4-8` / `opus-5` / `sonnet-5` /
/// `haiku-5` / `fable-5`。能力列表与 block binding 能力列表相同。
pub fn supports_native_xhigh_effort(model: &Model) -> bool {
    let candidates = get_model_match_candidates(&model.id, Some(&model.name));
    candidates.iter().any(|candidate| {
        [
            "opus-4-7", "opus-4-8", "opus-5", "sonnet-5", "haiku-5", "fable-5",
        ]
        .iter()
        .any(|needle| candidate.contains(needle))
    })
}

/// `supportsThinkingBlockBinding(model)`。
///
/// 是否支持 `thinking.block_binding`。当前实现直接复用
/// [`supports_native_xhigh_effort`]（两者家族名单一致）；仅在非 GovCloud 目标上生效。
pub fn supports_thinking_block_binding(model: &Model) -> bool {
    supports_native_xhigh_effort(model)
}

/// `mapThinkingLevelToEffort(model, level)`。
///
/// TS 对 `thinkingLevelMap` 里的字符串**原样返回**（只做类型断言，不做白名单收窄）。
///
/// 先用模型显式映射，再按已经选定的档位生成原生 effort。
pub fn map_thinking_level_to_effort(model: &Model, level: Option<ThinkingLevel>) -> String {
    let mapped = level.and_then(|level| {
        model
            .thinking_level_map
            .as_ref()
            .and_then(|map| map.get(&ModelThinkingLevel::from(level)))
            .and_then(|value| value.as_deref())
    });
    if let Some(mapped) = mapped {
        return mapped.to_string();
    }
    match level {
        Some(ThinkingLevel::Minimal) | Some(ThinkingLevel::Low) => "low".to_string(),
        Some(ThinkingLevel::Medium) => "medium".to_string(),
        Some(ThinkingLevel::Xhigh) => "xhigh".to_string(),
        Some(ThinkingLevel::Max) => "max".to_string(),
        Some(ThinkingLevel::High) | None => "high".to_string(),
    }
}

pub(super) fn effective_reasoning(
    model: &Model,
    reasoning: ThinkingLevel,
) -> Option<ThinkingLevel> {
    clamp_thinking_level(model, reasoning.into()).as_reasoning()
}

pub(super) fn uses_claude_thinking_budget(model: &Model) -> bool {
    is_anthropic_claude_model(model) && !supports_adaptive_thinking(&model.id, Some(&model.name))
}

/// `resolveCacheRetention(cacheRetention?, env?)`：缺省 `"short"`。
///
/// 显式值优先；否则读 `KIANA_CACHE_RETENTION`（scoped env 覆盖进程环境），值为
/// `"long"` 时返回 Long，其余一律 Short。
pub fn resolve_cache_retention(
    cache_retention: Option<CacheRetention>,
    env: Option<&ProviderEnv>,
) -> CacheRetention {
    if let Some(retention) = cache_retention {
        return retention;
    }
    if get_provider_env_value("KIANA_CACHE_RETENTION", env).as_deref() == Some("long") {
        CacheRetention::Long
    } else {
        CacheRetention::Short
    }
}

/// `isAnthropicClaudeModel(model)`。
///
/// id/name（小写后）包含 `anthropic.claude` 或 `anthropic/claude`，或 name 包含
/// `claude` 即为真。name 的宽匹配用于 ARN 形式的 id（模型名不在 id 里）。
///
/// 该判定影响：思考签名回放（[`supports_thinking_signature`]）、错误工具结果里的图片
/// 拆分（[`convert_messages`](super::convert_messages)）、thinking 请求字段的构造
/// （[`build_additional_model_request_fields`]），以及 `maxTokens` 的模型上限回落与
/// [`stream_simple`](super::stream_simple) 的思考预算调整。cache point 白名单不经过本函数：
/// [`supports_prompt_caching`] 独立地用候选串 `contains("claude")` 判断。
pub fn is_anthropic_claude_model(model: &Model) -> bool {
    let id = model.id.to_lowercase();
    let name = model.name.to_lowercase();
    id.contains("anthropic.claude")
        || id.contains("anthropic/claude")
        || name.contains("anthropic.claude")
        || name.contains("anthropic/claude")
        || name.contains("claude")
}

/// `supportsPromptCaching(model, env)`。
///
/// 非 Claude 模型只有 `AWS_BEDROCK_FORCE_CACHE=1` 时才启用缓存点；Claude 模型按家族
/// 白名单判断：`fable-5`/`opus-5`/`sonnet-5`/`haiku-5`、任一含 `-4-` 的家族、
/// `claude-3-7-sonnet`、`claude-3-5-haiku`。全部是子串匹配，未命中返回 false。
pub fn supports_prompt_caching(model: &Model, env: Option<&ProviderEnv>) -> bool {
    let candidates = get_model_match_candidates(&model.id, Some(&model.name));
    let has_claude_ref = candidates
        .iter()
        .any(|candidate| candidate.contains("claude"));
    if !has_claude_ref {
        return get_provider_env_value("AWS_BEDROCK_FORCE_CACHE", env).as_deref() == Some("1");
    }
    let any = |needles: &[&str]| {
        candidates
            .iter()
            .any(|candidate| needles.iter().any(|needle| candidate.contains(needle)))
    };
    if any(&["fable-5", "opus-5", "sonnet-5", "haiku-5"]) {
        return true;
    }
    if any(&["-4-"]) {
        return true;
    }
    if any(&["claude-3-7-sonnet"]) {
        return true;
    }
    any(&["claude-3-5-haiku"])
}

/// `supportsThinkingSignature(model)`。
///
/// 复用 [`is_anthropic_claude_model`]：只有 Claude 的思考块携带可回放的签名。
/// [`convert_messages`](super::convert_messages) 用它决定回放思考内容时是否带 `signature`。只有本函数为真且
/// 签名缺失/空白时才降级成纯文本块，避免 Bedrock 拒绝没有签名的 `reasoningText`；
/// 非 Claude 分支（本函数为假）仍发送不带 `signature` 的
/// `reasoningContent.reasoningText`。
pub fn supports_thinking_signature(model: &Model) -> bool {
    is_anthropic_claude_model(model)
}

/// `isGovCloudBedrockTarget(model, options)`。
///
/// 配置的 region 以 `us-gov-` 开头，或 model id 以 `us-gov.` / `arn:aws-us-gov:` 开头，
/// 即视为 GovCloud 目标。GovCloud 上 [`build_additional_model_request_fields`] 不发
/// `thinking.display`，也不发 `thinking.block_binding`。
pub fn is_gov_cloud_bedrock_target(model: &Model, options: &BedrockOptions) -> bool {
    if get_configured_bedrock_region(options)
        .is_some_and(|region| region.to_lowercase().starts_with("us-gov-"))
    {
        return true;
    }
    let model_id = model.id.to_lowercase();
    model_id.starts_with("us-gov.") || model_id.starts_with("arn:aws-us-gov:")
}

/// `buildAdditionalModelRequestFields(model, options)`。
///
/// 构造 `additionalModelRequestFields`，返回 `None` 表示请求里不出现该字段。
/// 前置条件：`options.reasoning` 有值且 `model.reasoning == Some(true)`，否则直接
/// `None`。
///
/// Claude 分支：
///
/// - GovCloud 目标不发送 `display`，也不支持 block binding；
/// - 自适应思考：`thinking.type = "adaptive"`，`output_config.effort` 取
///   [`map_thinking_level_to_effort`] 的结果；支持 block binding 时再补
///   `thinking.block_binding.prefix_mismatch_behavior = "drop_block"` 与
///   `anthropic_beta: [THINKING_BINDING_CONTROLS_BETA]`；
/// - 非自适应：`thinking.type = "enabled"` + 当前档位的 `budget_tokens`，保留回答空间；
/// - 非自适应且 `interleaved_thinking` 未显式关闭时，`anthropic_beta` 设为
///   `["interleaved-thinking-2025-05-14"]`。这与 block binding 分支互斥，因为
///   `adaptive` 与 `!adaptive` 条件互补。
///
/// 非 Claude 分支：gpt-oss 发扁平 `reasoning_effort`，其它 `gpt-` 家族发
/// `reasoning.effort`。两者都先按模型能力选择档位，再采用 `thinking_level_map`。
/// 其余模型不发任何 reasoning 字段。
pub fn build_additional_model_request_fields(
    model: &Model,
    options: &BedrockOptions,
) -> Option<Value> {
    let max_tokens = options.base.max_tokens.or(model.max_tokens);
    build_reasoning_fields(model, options, max_tokens)
}

pub(super) fn build_reasoning_fields(
    model: &Model,
    options: &BedrockOptions,
    max_tokens: Option<u64>,
) -> Option<Value> {
    let reasoning = effective_reasoning(model, options.reasoning?)?;

    if is_anthropic_claude_model(model) {
        return build_claude_reasoning_fields(model, options, reasoning, max_tokens);
    }

    let candidates = get_model_match_candidates(&model.id, Some(&model.name));
    if candidates
        .iter()
        .any(|candidate| candidate.contains("gpt-oss"))
    {
        return Some(crate::api::google_shared::object([(
            "reasoning_effort",
            Value::String(map_thinking_level_to_effort(model, Some(reasoning))),
        )]));
    }
    // 其它 GPT 家族用嵌套的 reasoning.effort，优先采用模型自己的档位映射。
    if candidates
        .iter()
        .any(|candidate| candidate.contains("gpt-"))
    {
        let effort = map_thinking_level_to_effort(model, Some(reasoning));
        return Some(crate::api::google_shared::object([(
            "reasoning",
            crate::api::google_shared::object([("effort", Value::String(effort))]),
        )]));
    }
    None
}

fn build_claude_reasoning_fields(
    model: &Model,
    options: &BedrockOptions,
    reasoning: ThinkingLevel,
    max_tokens: Option<u64>,
) -> Option<Value> {
    let is_gov_cloud = is_gov_cloud_bedrock_target(model, options);
    let display = if is_gov_cloud {
        None
    } else {
        Some(options.thinking_display.as_deref().unwrap_or("summarized"))
    };
    let use_block_binding = !is_gov_cloud && supports_thinking_block_binding(model);
    let adaptive = supports_adaptive_thinking(&model.id, Some(&model.name));

    let mut result = Map::new();
    // 自适应：思考长度由服务端决定，档位通过 output_config.effort 表达。
    if adaptive {
        let mut thinking = Map::new();
        thinking.insert("type".into(), Value::String("adaptive".into()));
        if let Some(display) = display {
            thinking.insert("display".into(), Value::String(display.into()));
        }
        if use_block_binding {
            thinking.insert(
                "block_binding".into(),
                crate::api::google_shared::object([(
                    "prefix_mismatch_behavior",
                    Value::String("drop_block".into()),
                )]),
            );
        }
        result.insert("thinking".into(), Value::Object(thinking));
        result.insert(
            "output_config".into(),
            crate::api::google_shared::object([(
                "effort",
                Value::String(map_thinking_level_to_effort(model, Some(reasoning))),
            )]),
        );
        if use_block_binding {
            result.insert(
                "anthropic_beta".into(),
                Value::Array(vec![Value::String(THINKING_BINDING_CONTROLS_BETA.into())]),
            );
        }
    } else {
        let requested =
            thinking_budget_for_model_level(model, reasoning, options.thinking_budgets.as_ref());
        let ceiling = match (max_tokens, model.max_tokens) {
            (Some(request_max), Some(model_max)) => request_max.min(model_max),
            (request_max, model_max) => request_max.or(model_max).unwrap_or(u64::MAX),
        };
        let budget = clamp_thinking_budget_to_answer_room(requested, ceiling);
        // Claude requires at least 1,024 thinking tokens when enabled.
        if budget < 1_024 {
            return None;
        }
        let mut thinking = Map::new();
        thinking.insert("type".into(), Value::String("enabled".into()));
        thinking.insert("budget_tokens".into(), Value::from(budget));
        if let Some(display) = display {
            thinking.insert("display".into(), Value::String(display.into()));
        }
        result.insert("thinking".into(), Value::Object(thinking));
    }

    // 与上面的 block binding 分支互斥：自适应分支不会进入这里，后写会覆盖前者。
    if !adaptive && options.interleaved_thinking.unwrap_or(true) {
        result.insert(
            "anthropic_beta".into(),
            Value::Array(vec![Value::String(
                "interleaved-thinking-2025-05-14".into(),
            )]),
        );
    }
    Some(Value::Object(result))
}
