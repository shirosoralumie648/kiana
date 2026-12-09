use std::sync::Arc;

use kiana_ai::types::JsonValue;
use kiana_ext_api::events::{ExtensionEventKind, ExtensionEventResult, ExtensionHandler};

use super::handler_state::{
    handler_messages_changed, set_handler_event_mutation, set_handler_event_refs,
};
use super::js_callbacks::{JsCallback, JsCallbackError};
use super::user_bash::{INVALID_USER_BASH_RESULT, call_user_bash_js_handler};

// ===========================================================================
// JS handler / command / shortcut / renderer 适配器
// ===========================================================================

pub(super) fn event_kind_for_name(event: &str) -> Option<ExtensionEventKind> {
    ExtensionEventKind::ALL
        .into_iter()
        .find(|kind| kind.as_str() == event)
}

/// 按 JS 语义归一化 handler 结果里 TS 只按“真值/字符串”使用的字段（见
/// [`handler_result_from_json`] 的注释）。
///
/// `runner/dispatch.rs` 用同一函数处理 fake-host / 原生 handler 路径的最终结果。
pub(crate) fn coerce_handler_result(kind: ExtensionEventKind, value: JsonValue) -> JsonValue {
    let JsonValue::Object(mut object) = value else {
        return value;
    };
    match kind {
        ExtensionEventKind::SessionBeforeSwitch
        | ExtensionEventKind::SessionBeforeFork
        | ExtensionEventKind::SessionBeforeCompact
        | ExtensionEventKind::SessionBeforeTree
        | ExtensionEventKind::TurnEnd
        | ExtensionEventKind::AgentBeforeSettle => {
            for key in [
                "cancel",
                "continue",
                "skipConversationRestore",
                "replaceInstructions",
            ] {
                if let Some(field) = object.get(key)
                    && !field.is_boolean()
                {
                    let truthy = kiana_json::is_truthy(Some(field));
                    object.insert(key.to_owned(), JsonValue::Bool(truthy));
                }
            }
            if matches!(kind, ExtensionEventKind::SessionBeforeTree)
                && let Some(summary) = object.get_mut("summary")
            {
                match summary {
                    JsonValue::Object(summary_object) => {
                        // 部分 `usage` 在 TS 里原样传递；Rust 的 `Usage` 要求全部字段，
                        // 解析失败时丢弃它（TS 的消费者也只读其中的数字字段）。
                        if let Some(usage) = summary_object.get("usage")
                            && serde_json::from_value::<kiana_ai::types::Usage>(usage.clone())
                                .is_err()
                        {
                            summary_object.shift_remove("usage");
                        }
                        if let Some(text) = summary_object.get("summary")
                            && !text.is_string()
                        {
                            let text = kiana_json::js_string(Some(text));
                            summary_object.insert("summary".to_owned(), JsonValue::String(text));
                        }
                    }
                    // 非对象摘要没有可用的 `summary` 文本：忽略。
                    _ => {
                        object.shift_remove("summary");
                    }
                }
            }
        }
        ExtensionEventKind::BeforeAgentStart => {
            // TS: `_prepareRun` 把注入消息的 `content` 归一为 `content ?? []`（未类型化扩展
            // 可能传 null/缺省）。
            if let Some(JsonValue::Object(message)) = object.get_mut("message")
                && message.get("content").is_none_or(JsonValue::is_null)
            {
                message.insert("content".to_owned(), JsonValue::Array(Vec::new()));
            }
        }
        ExtensionEventKind::ToolResult => {
            // TS 的补丁对象是无类型的：`content` 可以是任意值（非数组时整条结果仍会返回给
            // 调用方）。Rust 的 `OptionalPatch<Vec<UserContentBlock>>` 无法承载，非数组时
            // 忽略该补丁（调用方保留原 content），而不是拒绝整条结果。
            if let Some(content) = object.get("content")
                && !content.is_array()
                && !content.is_null()
            {
                object.shift_remove("content");
            }
            if let Some(is_error) = object.get("isError")
                && !is_error.is_boolean()
                && !is_error.is_null()
            {
                let truthy = kiana_json::is_truthy(Some(is_error));
                object.insert("isError".to_owned(), JsonValue::Bool(truthy));
            }
            if let Some(usage) = object.get("usage")
                && !usage.is_null()
                && serde_json::from_value::<kiana_ai::types::Usage>(usage.clone()).is_err()
            {
                object.shift_remove("usage");
            }
        }
        ExtensionEventKind::Input
            if object.get("action").and_then(JsonValue::as_str) == Some("transform") =>
        {
            // TS 把 `result.text` 直接当作新文本；Rust 的 `text: String` 用 JS
            // `String()` 归一化（缺失 → `"undefined"`）。
            if !object.get("text").is_some_and(JsonValue::is_string) {
                let text = match object.get("text") {
                    Some(field) => kiana_json::js_string(Some(field)),
                    None => "undefined".to_owned(),
                };
                object.insert("text".to_owned(), JsonValue::String(text));
            }
            if let Some(images) = object.get("images")
                && !images.is_array()
                && !images.is_null()
            {
                object.shift_remove("images");
            }
        }
        _ => {}
    }
    JsonValue::Object(object)
}

fn handler_result_from_json(
    kind: ExtensionEventKind,
    value: JsonValue,
) -> Result<Option<ExtensionEventResult>, JsCallbackError> {
    if value.is_null() {
        return Ok(None);
    }
    // TS 的 handler 结果是无类型的：调用方只读它需要的字段，`{ cancel: 1 }` 这样的真值
    // 也能取消。Rust 的结果类型是强类型的，因此先把 JS 语义（truthiness / String()）
    // 归一化，避免整条结果因字段类型不符被拒绝（`DispatchError` 会中断整次派发）。
    let value = coerce_handler_result(kind, value);
    let parse = || -> Result<Option<ExtensionEventResult>, serde_json::Error> {
        Ok(Some(match kind {
            ExtensionEventKind::ResourcesDiscover => {
                ExtensionEventResult::ResourcesDiscover(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::SessionBeforeSwitch => {
                ExtensionEventResult::SessionBeforeSwitch(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::SessionBeforeFork => {
                ExtensionEventResult::SessionBeforeFork(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::SessionBeforeCompact => {
                ExtensionEventResult::SessionBeforeCompact(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::SessionBeforeTree => {
                ExtensionEventResult::SessionBeforeTree(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::Context | ExtensionEventKind::ContextWithSystem => {
                ExtensionEventResult::Context(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::CacheWarmingDecision => {
                // TS 原样返回 handler 赋给 `result.action` 的值；消费者只认 `=== "stop"`。
                // `CacheWarmingDecisionEventResult` 只能表达两个字面量，因此把任何
                // 存在且非 "stop" 的值映射为 `Warm`（可观察语义相同），只有 `action`
                // 为 `undefined`（键缺失）才表示“不覆盖”。
                // 键缺失（JS 的 `undefined`，JSON 序列化时被丢弃）→ 不覆盖；
                // `null` 是显式值 → 非 "stop" → warm。
                let action = value.get("action").map(|action| match action.as_str() {
                    Some("stop") => kiana_config::cache::warmer::CacheWarmingAction::Stop,
                    _ => kiana_config::cache::warmer::CacheWarmingAction::Warm,
                });
                ExtensionEventResult::CacheWarming(
                    kiana_config::cache::warmer::CacheWarmingDecisionEventResult { action },
                )
            }
            ExtensionEventKind::BeforeProviderRequest => {
                ExtensionEventResult::BeforeProviderRequest(value.clone())
            }
            ExtensionEventKind::BeforeAgentStart => {
                ExtensionEventResult::BeforeAgentStart(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::TurnEnd => {
                ExtensionEventResult::TurnEnd(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::AgentBeforeSettle => {
                ExtensionEventResult::AgentBeforeSettle(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::MessageEnd => {
                ExtensionEventResult::MessageEnd(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::ToolCall => {
                ExtensionEventResult::ToolCall(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::ToolResult => {
                ExtensionEventResult::ToolResult(serde_json::from_value(value.clone())?)
            }
            ExtensionEventKind::UserBash => {
                // 生产路径在 `call_user_bash_js_handler` 里用原始 JS 值校验（保留
                // `{ operations }` 的函数）。这里只是形状正确的 `{ result }` 的兜底。
                let result = value.get("result").cloned().ok_or_else(|| {
                    serde_json::Error::io(std::io::Error::other(INVALID_USER_BASH_RESULT))
                })?;
                ExtensionEventResult::UserBash(kiana_ext_api::events::UserBashEventResult::Result(
                    serde_json::from_value(result)?,
                ))
            }
            ExtensionEventKind::Input => {
                ExtensionEventResult::Input(serde_json::from_value(value.clone())?)
            }
            // 没有结果类型的事件（`agent_start` 等）忽略返回值（TS 的 `void`）。
            _ => return Ok(None),
        }))
    };
    match parse() {
        Ok(result) => Ok(result),
        Err(error) => Err(JsCallbackError {
            name: "Error".to_string(),
            message: format!("invalid handler result: {error}"),
        }),
    }
}

/// 标准事件 handler 适配器（JS 函数 → [`ExtensionHandler::Standard`]）。
pub(super) fn js_standard_handler_adapter(
    callback: JsCallback,
    kind: ExtensionEventKind,
) -> ExtensionHandler {
    ExtensionHandler::Standard(Arc::new(move |event, ctx| {
        let callback = callback;
        Box::pin(async move {
            // 键序与 TS 的运行时事件对象一致（`Object.keys`/`JSON.stringify` 可观察）。
            let event_json = crate::runner::dispatch::ts_event_json(&event);
            // runner 每次 emit 只创建一个 ctx（TS 的 `this.createContext()`），同一个事件
            // 的所有 handler 共享它；直接使用调用方传入的 ctx，而不是每个 handler 重建。
            if kind == ExtensionEventKind::UserBash {
                return call_user_bash_js_handler(callback, event_json, Some(ctx)).await;
            }
            // TS 把**同一个**事件对象交给所有 handler：任何就地修改都对后续 handler 与
            // runner 的返回值可见。适配器在每次调用后读回整个事件对象，由 host 桥交回
            // dispatch.js 写回本地事件对象。`message_update` / `tool_execution_update` /
            // `provider_stream_event` 同样走这条路径：设计文档 §4.6 的 `Persistent` 句柄
            // 物化受 kiana-ext-api 冻结契约限制未实现，但它们与其它事件一样共享对象语义
            // （代价是每次 delta 多一次事件对象读回）。
            let (value, mutated_event, event_refs) = callback
                .call_with_event_capture(
                    event_json,
                    Some(ctx),
                    matches!(
                        kind,
                        ExtensionEventKind::Context | ExtensionEventKind::ContextWithSystem
                    ),
                )
                .await
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
            set_handler_event_mutation(mutated_event.clone());
            set_handler_event_refs(event_refs);
            let mut result = handler_result_from_json(kind, value)
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?;
            // `context` / `context_with_system`：handler 可以只就地修改 `event.messages`
            // 而不返回值。JS 侧还会收到读取回的事件对象；这里同时把它折进结果，保证
            // 直接调用适配器的路径（不经 dispatch.js）也成立。
            //
            // 只有**按引用**改动（splice/push/替换元素）才折进结果：TS 的
            // `sameMessages` 是引用比较，消息对象的原地内容修改不算“返回了新数组”
            // （内容修改通过共享对象语义生效，且不能触发首部 system 消息重建）。
            if matches!(
                kind,
                ExtensionEventKind::Context | ExtensionEventKind::ContextWithSystem
            ) {
                let mutated_messages = mutated_event
                    .get("messages")
                    .cloned()
                    .unwrap_or(JsonValue::Null);
                if mutated_messages.is_array() && handler_messages_changed() == Some(true) {
                    let messages: Vec<kiana_agent_core::AgentMessage> =
                        serde_json::from_value(mutated_messages).map_err(|error| {
                            Box::new(error) as Box<dyn std::error::Error + Send + Sync>
                        })?;
                    match &mut result {
                        None => {
                            result = Some(ExtensionEventResult::Context(
                                kiana_ext_api::events::ContextEventResult {
                                    messages: Some(messages),
                                },
                            ));
                        }
                        Some(ExtensionEventResult::Context(existing))
                            if existing.messages.is_none() =>
                        {
                            existing.messages = Some(messages);
                        }
                        _ => {}
                    }
                }
            }
            Ok(result)
        })
    }))
}
