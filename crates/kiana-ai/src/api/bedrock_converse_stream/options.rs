//! Bedrock Converse 的专属选项，包括推理内容的展示方式和连接配置。

use crate::types::{StreamOptions, ThinkingBudgets, ThinkingLevel};
use indexmap::IndexMap;
use serde_json::Value;

/// `BedrockThinkingDisplay`。
///
/// TS 里是字符串字面量联合 `"summarized" | "omitted"`；Rust 用 `&'static str` 表达，
/// 只是类型别名，不会在运行时校验取值。
pub type BedrockThinkingDisplay = &'static str;
/// `"summarized"`：要求服务端在 `thinking.display` 里返回思考摘要（缺省行为）。
pub const THINKING_DISPLAY_SUMMARIZED: BedrockThinkingDisplay = "summarized";
/// `"omitted"`：要求服务端省略思考正文，只保留签名/加密内容。
pub const THINKING_DISPLAY_OMITTED: BedrockThinkingDisplay = "omitted";

/// `BedrockOptions`。
///
/// `BedrockOptions extends StreamOptions`：`base` 承载通用选项（鉴权、取消令牌、
/// 生命周期回调、`fetch` 注入、缓存策略等），其余字段是 Bedrock 专属项。
/// [`bedrock_options_from_stream_options`] 负责从 `StreamOptions::extra` 里按 TS 字段名
/// 还原这些专属项。
#[derive(Default)]
pub struct BedrockOptions {
    /// 通用流选项；Bedrock 专属字段之外的配置都在这里。
    pub base: StreamOptions,
    /// 显式 region；优先级见 [`resolve_client_config`](super::resolve_client_config)（ARN 内嵌 > 本字段/env > 端点 > 缺省）。
    pub region: Option<String>,
    /// AWS 共享配置的 profile 名。显式设置时会压制 env 里的 AK/SK，交给凭据链按 profile 取。
    pub profile: Option<String>,
    /// `"auto" | "any" | "none" | { type: "tool"; name }`。
    ///
    /// 这是 Kiana 侧的取值形状；[`convert_tool_config`](super::convert_tool_config) 把它翻译成 Bedrock 的
    /// `toolChoice`。`"none"` 会让整个 `toolConfig` 不发送。
    pub tool_choice: Option<Value>,
    /// 思考档位；`None` 表示完全不发 reasoning 相关字段。
    pub reasoning: Option<ThinkingLevel>,
    /// 非自适应 Claude 的 `thinking.budget_tokens` 覆盖值，按档位给出。
    pub thinking_budgets: Option<ThinkingBudgets>,
    /// 非自适应 Claude 是否附加 `interleaved-thinking-2025-05-14` beta；缺省视为 `true`。
    pub interleaved_thinking: Option<bool>,
    /// 写入 `thinking.display` 的值；缺省 `"summarized"`，GovCloud 目标上不发送。
    pub thinking_display: Option<String>,
    /// 原样放进 ConverseStream 的 `requestMetadata`（键和值都必须是字符串）。
    pub request_metadata: Option<IndexMap<String, String>>,
    /// Bedrock bearer token；缺省按 `base.api_key` → `AWS_BEARER_TOKEN_BEDROCK` 回落。
    pub bearer_token: Option<String>,
}

/// [`StreamOptions`] → [`BedrockOptions`]：API 专属字段从 `extra` 里按 TS 字段名取。
///
/// 读取的键：`region`、`profile`、`toolChoice`、`reasoning`、`thinkingBudgets`、
/// `interleavedThinking`、`thinkingDisplay`、`requestMetadata`、`bearerToken`。
/// 类型不符的键会被忽略（`as_str`/反序列化失败即跳过）；`requestMetadata` 只保留
/// 字符串值。`extra` 被整体取走，`base` 里因此是空 `extra`；未知键不会报错。
pub fn bedrock_options_from_stream_options(mut options: StreamOptions) -> BedrockOptions {
    let extra = std::mem::take(&mut options.extra);
    let string = |key: &str| extra.get(key).and_then(Value::as_str).map(str::to_string);
    let reasoning = extra
        .get("reasoning")
        .and_then(|value| serde_json::from_value::<ThinkingLevel>(value.clone()).ok());
    let thinking_budgets = extra
        .get("thinkingBudgets")
        .and_then(|value| serde_json::from_value::<ThinkingBudgets>(value.clone()).ok());
    let request_metadata = extra.get("requestMetadata").and_then(|value| {
        value.as_object().map(|object| {
            object
                .iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|value| (key.clone(), value.to_string()))
                })
                .collect::<IndexMap<String, String>>()
        })
    });
    BedrockOptions {
        region: string("region"),
        profile: string("profile"),
        tool_choice: extra.get("toolChoice").cloned(),
        reasoning,
        thinking_budgets,
        interleaved_thinking: extra.get("interleavedThinking").and_then(Value::as_bool),
        thinking_display: string("thinkingDisplay"),
        request_metadata,
        bearer_token: string("bearerToken"),
        base: options,
    }
}
