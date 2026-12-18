//! 把 Bedrock Converse 流注册到统一的模型接口，提供可替换的模块入口供测试注入。

use super::model::{effective_reasoning, uses_claude_thinking_budget};
use super::options::{BedrockOptions, bedrock_options_from_stream_options};
use super::streaming::stream;
use crate::api::lazy::lazy_stream_error;
use crate::api::simple_options::{
    adjust_max_tokens_for_thinking_budget, build_base_options, clamp_max_tokens_to_context,
    thinking_budget_for_model_level,
};
use crate::error::AiError;
use crate::event_stream::AssistantMessageEventStream;
use crate::models::ProviderStreams;
use crate::types::{Model, SimpleStreamOptions, StreamOptions, TranscriptContext};
use serde_json::Value;
use std::sync::Arc;

/// `"streamSimple"`：按模型能力调整 thinking 预算。
///
/// 在 [`stream`] 之上做预处理：
///
/// - 无 `reasoning`：原样转发；
/// - Claude 且支持自适应：透传档位与预算；
/// - Claude 且非自适应：按实际档位的预算扩大 `maxTokens`，再按模型上限和上下文裁剪；
///   构造请求时按最终上限保留回答空间。
/// - 其它模型：透传档位与预算。
///
/// 返回值目前总是 `Ok`（没有同步失败分支）；保留 `Result` 是为了对齐 `api/mod.rs`
/// 的适配器同步错误契约。Bedrock 的凭据缺失在请求阶段才暴露，因此会表现为流上的
/// `error` 事件，而不是这里的 `Err`。
pub fn stream_simple(
    model: &Model,
    context: &TranscriptContext,
    mut options: SimpleStreamOptions,
) -> Result<AssistantMessageEventStream, AiError> {
    let reasoning = options
        .reasoning
        .and_then(|level| effective_reasoning(model, level));
    options.reasoning = reasoning;
    let mut base = build_base_options(model, context, Some(&options), None);
    let tool_choice = options
        .tool_choice
        .map(|choice| serde_json::to_value(choice).unwrap_or(Value::Null));
    if let Some(level) = reasoning.filter(|_| uses_claude_thinking_budget(model))
        && base.max_tokens.is_some()
    {
        let budget =
            thinking_budget_for_model_level(model, level, options.thinking_budgets.as_ref());
        let adjusted = adjust_max_tokens_for_thinking_budget(
            base.max_tokens,
            model.max_tokens.unwrap_or(u64::MAX),
            budget,
        );
        base.max_tokens = Some(clamp_max_tokens_to_context(
            model,
            context,
            adjusted.max_tokens,
        ));
    }

    Ok(stream(
        model,
        context,
        BedrockOptions {
            base,
            tool_choice,
            reasoning,
            thinking_budgets: options.thinking_budgets,
            ..Default::default()
        },
    ))
}

/// `bedrockModuleOverride`：`setBedrockProviderModule` 注册的静态模块。
///
/// 用 `Mutex` 而不是 `OnceLock`：允许后设置覆盖先设置。锁中毒时取回内部值继续
/// （`unwrap_or_else(into_inner)`），不因别的线程 panic 而失效。
static BEDROCK_MODULE_OVERRIDE: std::sync::Mutex<Option<Arc<dyn ProviderStreams>>> =
    std::sync::Mutex::new(None);

/// `setBedrockProviderModule(module)`：后设置覆盖先设置，影响后续所有
/// [`bedrock_converse_stream_api`] 调用（TS `bedrock-converse-stream.lazy.ts`）。
///
/// 这是 Bun 单文件构建的打包器技巧在 Rust 里的等价钩子：静态链接本来可以直接用
/// [`bedrock_converse_stream_api`]，保留它只为对齐 TS 的公开语义。
pub fn set_bedrock_provider_module(module: Arc<dyn ProviderStreams>) {
    *BEDROCK_MODULE_OVERRIDE
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(module);
}

/// `bedrock-converse-stream.lazy.ts`。
///
/// 有注册的覆盖模块就返回它，否则返回一个新的 `BedrockProvider`。未注册覆盖时每次
/// 调用都会新建轻量适配器（无内部状态），因此返回的 `Arc` 不保证指针相等。
pub fn bedrock_converse_stream_api() -> Arc<dyn ProviderStreams> {
    if let Some(module) = BEDROCK_MODULE_OVERRIDE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
    {
        return module;
    }
    Arc::new(BedrockProvider)
}

/// 默认的 [`ProviderStreams`] 实现：把冻结签名的 trait 方法转发到本文件的公开入口。
struct BedrockProvider;

impl ProviderStreams for BedrockProvider {
    fn stream(
        &self,
        model: &Model,
        context: &TranscriptContext,
        options: StreamOptions,
    ) -> AssistantMessageEventStream {
        stream(model, context, bedrock_options_from_stream_options(options))
    }

    fn stream_simple(
        &self,
        model: &Model,
        context: &TranscriptContext,
        options: SimpleStreamOptions,
    ) -> AssistantMessageEventStream {
        // trait 不能返回 Err：同步错误统一映射成流上的 error 事件。
        match stream_simple(model, context, options) {
            Ok(stream) => stream,
            Err(error) => lazy_stream_error(model, error),
        }
    }
}
