use std::sync::Arc;

use kiana_ai::types::JsonValue;
use rquickjs::{Ctx, Function, Object, Persistent, Promise, Value};

use crate::engine::EngineResult;

use super::js_callbacks::{
    JsArg, JsCallback, JsCallbackError, build_js_args, current_engine, engine_missing_error,
};
use super::js_promises::await_js_promise;
use super::js_tools::abort_signal_value;
use super::js_values::{js_error_from_ctx, json_value, value_to_json};

// ---------------------------------------------------------------------------
// Provider 回调桥（streamSimple / images / classifiers / refreshModels / oauth）
// ---------------------------------------------------------------------------

/// `SimpleStreamOptions` → JS 对象。`StreamOptions` 整体不实现 `Serialize`（含回调/令牌），
/// 因此逐字段序列化，并把 `extra`（provider 专属顶层选项）展开到对象上。
fn stream_options_json(base: &kiana_ai::types::StreamOptions) -> JsonValue {
    let mut object = serde_json::Map::new();
    let mut put = |key: &str, value: JsonValue| {
        if !value.is_null() {
            object.insert(key.to_string(), value);
        }
    };
    put(
        "apiKey",
        serde_json::to_value(&base.api_key).unwrap_or(JsonValue::Null),
    );
    put(
        "env",
        serde_json::to_value(&base.env).unwrap_or(JsonValue::Null),
    );
    put(
        "headers",
        serde_json::to_value(&base.headers).unwrap_or(JsonValue::Null),
    );
    put(
        "identity",
        serde_json::to_value(&base.identity).unwrap_or(JsonValue::Null),
    );
    put(
        "timeoutMs",
        serde_json::to_value(base.timeout_ms).unwrap_or(JsonValue::Null),
    );
    put(
        "maxRetries",
        serde_json::to_value(base.max_retries).unwrap_or(JsonValue::Null),
    );
    put(
        "maxRetryDelayMs",
        serde_json::to_value(base.max_retry_delay_ms).unwrap_or(JsonValue::Null),
    );
    put(
        "temperature",
        serde_json::to_value(base.temperature).unwrap_or(JsonValue::Null),
    );
    put(
        "samplingParams",
        serde_json::to_value(&base.sampling_params).unwrap_or(JsonValue::Null),
    );
    put(
        "maxTokens",
        serde_json::to_value(base.max_tokens).unwrap_or(JsonValue::Null),
    );
    put(
        "transport",
        serde_json::to_value(base.transport).unwrap_or(JsonValue::Null),
    );
    put(
        "cacheRetention",
        serde_json::to_value(base.cache_retention).unwrap_or(JsonValue::Null),
    );
    put(
        "sessionId",
        serde_json::to_value(&base.session_id).unwrap_or(JsonValue::Null),
    );
    put(
        "websocketConnectTimeoutMs",
        serde_json::to_value(base.websocket_connect_timeout_ms).unwrap_or(JsonValue::Null),
    );
    put(
        "metadata",
        serde_json::to_value(&base.metadata).unwrap_or(JsonValue::Null),
    );
    // `extra` 的键是 TS 顶层字段（provider 专属选项）。
    for (key, value) in &base.extra {
        object.insert(key.clone(), value.clone());
    }
    JsonValue::Object(object)
}

fn simple_stream_options_json(options: &kiana_ai::types::SimpleStreamOptions) -> JsonValue {
    let mut object = match stream_options_json(&options.base) {
        JsonValue::Object(object) => object,
        _ => serde_json::Map::new(),
    };
    for (key, value) in [
        ("toolChoice", serde_json::to_value(options.tool_choice)),
        ("reasoning", serde_json::to_value(options.reasoning)),
        ("deferred", serde_json::to_value(options.deferred)),
        (
            "thinkingBudgets",
            serde_json::to_value(&options.thinking_budgets),
        ),
    ] {
        if let Ok(value) = value
            && !value.is_null()
        {
            object.insert(key.to_string(), value);
        }
    }
    JsonValue::Object(object)
}

/// 把 Rust 侧的 provider 回调注入扩展 provider 的 options 对象。
///
/// TS 的 `StreamOptions` 契约要求扩展 provider 能调用
/// `options.onPayload(payload, model)` / `options.onResponse(response, model)` /
/// `options.onProviderStreamEvent(data, model)`；只序列化数据字段会让这些钩子静默失效
/// （provider 里 `options.onPayload?.(...)` 得到 `undefined`）。
fn add_provider_callbacks<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    on_payload: Option<kiana_ai::types::OnPayloadFn>,
    on_response: Option<kiana_ai::types::OnResponseFn>,
    on_stream_event: Option<kiana_ai::types::OnProviderStreamEventFn>,
) -> EngineResult<()> {
    if let Some(on_payload) = on_payload {
        object.set(
            "onPayload",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      payload: Value<'js>,
                      model: Value<'js>|
                      -> EngineResult<Value<'js>> {
                    let payload = value_to_json(&ctx, payload)?;
                    let Ok(model) = serde_json::from_value::<kiana_ai::types::Model>(
                        value_to_json(&ctx, model)?,
                    ) else {
                        return Ok(Value::new_undefined(ctx.clone()));
                    };
                    match on_payload(payload, &model) {
                        Some(next) => json_value(&ctx, &next),
                        None => Ok(Value::new_undefined(ctx.clone())),
                    }
                },
            )?,
        )?;
    }
    if let Some(on_response) = on_response {
        object.set(
            "onResponse",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      response: Value<'js>,
                      model: Value<'js>|
                      -> EngineResult<Value<'js>> {
                    let Ok(response) = serde_json::from_value::<kiana_ai::types::ProviderResponse>(
                        value_to_json(&ctx, response)?,
                    ) else {
                        return Ok(Value::new_undefined(ctx.clone()));
                    };
                    let Ok(model) = serde_json::from_value::<kiana_ai::types::Model>(
                        value_to_json(&ctx, model)?,
                    ) else {
                        return Ok(Value::new_undefined(ctx.clone()));
                    };
                    on_response(response, &model);
                    Ok(Value::new_undefined(ctx.clone()))
                },
            )?,
        )?;
    }
    if let Some(on_stream_event) = on_stream_event {
        object.set(
            "onProviderStreamEvent",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      data: Value<'js>,
                      model: Value<'js>|
                      -> EngineResult<Value<'js>> {
                    let data = value_to_json(&ctx, data)?;
                    let Ok(model) = serde_json::from_value::<kiana_ai::types::Model>(
                        value_to_json(&ctx, model)?,
                    ) else {
                        return Ok(Value::new_undefined(ctx.clone()));
                    };
                    on_stream_event(data, &model);
                    Ok(Value::new_undefined(ctx.clone()))
                },
            )?,
        )?;
    }
    Ok(())
}

/// `StreamOptions` → JS 实参（JSON + 真实 `AbortSignal`，后者无法 JSON 化）。
pub(super) fn stream_options_arg(options: Option<&kiana_ai::types::StreamOptions>) -> JsArg {
    let json = options.map(stream_options_json).unwrap_or(JsonValue::Null);
    let token = options.and_then(|options| options.signal.clone());
    let on_payload = options.and_then(|options| options.on_payload.clone());
    let on_response = options.and_then(|options| options.on_response.clone());
    let on_stream_event = options.and_then(|options| options.on_provider_stream_event.clone());
    JsArg::Build(Arc::new(move |ctx: &Ctx<'_>| {
        let value = json_value(ctx, &json)?;
        if let Some(object) = value.as_object() {
            if let Some(token) = token.as_ref() {
                object.set("signal", abort_signal_value(ctx, token)?)?;
            }
            add_provider_callbacks(
                ctx,
                object,
                on_payload.clone(),
                on_response.clone(),
                on_stream_event.clone(),
            )?;
        }
        Ok(value)
    }))
}

/// `SimpleStreamOptions` → JS 实参（含真实 `AbortSignal`）。
pub(super) fn simple_stream_options_arg(options: kiana_ai::types::SimpleStreamOptions) -> JsArg {
    let json = simple_stream_options_json(&options);
    let token = options.base.signal.clone();
    let on_payload = options.base.on_payload.clone();
    let on_response = options.base.on_response.clone();
    let on_stream_event = options.base.on_provider_stream_event.clone();
    JsArg::Build(Arc::new(move |ctx: &Ctx<'_>| {
        let value = json_value(ctx, &json)?;
        if let Some(object) = value.as_object() {
            if let Some(token) = token.as_ref() {
                object.set("signal", abort_signal_value(ctx, token)?)?;
            }
            add_provider_callbacks(
                ctx,
                object,
                on_payload.clone(),
                on_response.clone(),
                on_stream_event.clone(),
            )?;
        }
        Ok(value)
    }))
}

impl JsCallback {
    /// 调用并保存**原始**返回值（用于 `streamSimple` 返回的 JS 流对象）。
    fn call_persistent(
        &self,
        args: Vec<JsArg>,
    ) -> Result<Persistent<Value<'static>>, JsCallbackError> {
        let engine = current_engine().ok_or_else(engine_missing_error)?;
        engine.with_js(|ctx| {
            self.with_function(&ctx, |ctx, function| {
                let collected = build_js_args(ctx, args)?;
                match function.call_arg::<Value<'_>>(collected) {
                    Ok(value) => Ok(Persistent::save(ctx, value)),
                    Err(_) => Err(js_error_from_ctx(ctx)),
                }
            })?
        })
    }
}

/// 驱动一个 JS `AssistantMessageEventStream`（async iterable），把事件推入 Rust 流。
///
/// 按 async iterable 协议驱动：先取 `[Symbol.asyncIterator]()`，
/// 再反复 `next()` 直到 `done`。JS 回调、迭代器创建或 `next()` 失败时会记录日志并发出
/// 标准终态错误事件，让事件消费者和 `result()` 等待者都能结束。`done`、缺 `value`、Rust
/// 流已关闭时直接结束循环；无法反序列化的事件记录 `tracing::warn!` 后跳过（TS 里自定义事件
/// 是透传的，Rust 的枚举没有对应形态）。
pub(super) async fn pump_js_stream(
    stream: kiana_ai::event_stream::AssistantMessageEventStream,
    callback: JsCallback,
    args: Vec<JsArg>,
    model: kiana_ai::types::Model,
) {
    let Some(engine) = current_engine() else {
        end_js_stream_with_error(&stream, &model, engine_missing_error());
        return;
    };
    let value = match callback.call_persistent(args) {
        Ok(value) => value,
        Err(error) => {
            tracing::error!(target: super::LOG_TARGET, "extension streamSimple failed: {}", error.message);
            end_js_stream_with_error(&stream, &model, error);
            return;
        }
    };
    let iterator: Persistent<Object<'static>> = match engine.with_js(|ctx| {
        let value = value.restore(&ctx).map_err(|_| js_error_from_ctx(&ctx))?;
        if value.is_null() || value.is_undefined() {
            return Err(JsCallbackError {
                name: "TypeError".to_string(),
                message: "streamSimple did not return an event stream".to_string(),
            });
        }
        let get_iterator: Function<'_> =
            ctx.eval("(value) => { const method = value[Symbol.asyncIterator]; return method ? method.call(value) : undefined; }")?;
        let iterator: Value<'_> = get_iterator.call((value,))?;
        let iterator = iterator.as_object().cloned().ok_or_else(|| JsCallbackError {
            name: "TypeError".to_string(),
            message: "streamSimple result is not async iterable".to_string(),
        })?;
        Ok(Persistent::save(&ctx, iterator))
    }) {
        Ok(iterator) => iterator,
        Err(error) => {
            tracing::error!(target: super::LOG_TARGET, "extension streamSimple failed: {}", error.message);
            end_js_stream_with_error(&stream, &model, error);
            return;
        }
    };

    loop {
        let promise = match engine.with_js(
            |ctx| -> Result<Persistent<Promise<'static>>, JsCallbackError> {
                let iterator = iterator
                    .clone()
                    .restore(&ctx)
                    .map_err(|error| JsCallbackError {
                        name: "Error".to_string(),
                        message: error.to_string(),
                    })?;
                let get_next: Function<'_> = ctx
                    .eval("(iterator) => iterator.next")
                    .map_err(|_| js_error_from_ctx(&ctx))?;
                let next: Function<'_> = get_next
                    .call((iterator.clone(),))
                    .map_err(|_| js_error_from_ctx(&ctx))?;
                let promise: Promise<'_> = next
                    .call((rquickjs::function::This(iterator),))
                    .map_err(|_| js_error_from_ctx(&ctx))?;
                Ok(Persistent::save(&ctx, promise))
            },
        ) {
            Ok(promise) => promise,
            Err(error) => {
                tracing::error!(target: super::LOG_TARGET, "extension streamSimple failed: {}", error.message);
                end_js_stream_with_error(&stream, &model, error);
                return;
            }
        };
        let item = match await_js_promise(&engine, promise).await {
            Ok(item) => item,
            Err(error) => {
                tracing::error!(target: super::LOG_TARGET, "extension streamSimple failed: {}", error.message);
                end_js_stream_with_error(&stream, &model, error);
                return;
            }
        };
        let done = item
            .get("done")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        if done {
            break;
        }
        let Some(value) = item.get("value") else {
            break;
        };
        match serde_json::from_value::<kiana_ai::types::AssistantMessageEvent>(value.clone()) {
            Ok(event) => {
                if stream.push(event).is_err() {
                    break;
                }
            }
            Err(_error) => {
                // 无法识别的（自定义）事件在 TS 里是透传的；Rust 的枚举没有对应形态。
                tracing::warn!(target: super::LOG_TARGET, "extension streamSimple emitted an unrecognized event");
            }
        }
    }
}

pub(super) fn end_js_stream_with_error(
    stream: &kiana_ai::event_stream::AssistantMessageEventStream,
    model: &kiana_ai::types::Model,
    error: JsCallbackError,
) {
    let message = kiana_ai::error::AiError::new(
        kiana_ai::error::AiErrorKind::Other,
        format!(
            "Extension provider stream failed ({}): {}",
            error.name, error.message
        ),
    );
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64);
    let result = kiana_ai::api::lazy::create_setup_error_message(model, &message, timestamp);
    let event = kiana_ai::types::AssistantMessageEvent::Error {
        reason: kiana_ai::types::ErrorReason::Error,
        error: Box::new(result),
    };
    let _ = stream.push(event);
}

/// JS `streamSimple(model, context, options)` → Rust 流（同步返回，后台驱动 JS 迭代器）。
pub(super) fn provider_stream_simple_from_js<'js>(
    ctx: &Ctx<'js>,
    function: Function<'js>,
) -> kiana_ai::compat::ApiStreamSimpleFunction {
    let callback = JsCallback::new(ctx, function);
    Arc::new(
        move |model: &kiana_ai::types::Model,
              context: &kiana_ai::types::TranscriptContext,
              options: kiana_ai::types::SimpleStreamOptions| {
            let stream = kiana_ai::event_stream::AssistantMessageEventStream::new();
            let output = stream.clone();
            let args = vec![
                JsArg::Json(serde_json::to_value(model).unwrap_or(JsonValue::Null)),
                JsArg::Json(serde_json::to_value(context).unwrap_or(JsonValue::Null)),
                simple_stream_options_arg(options),
            ];
            let model = model.clone();
            tokio::task::spawn_local(async move {
                pump_js_stream(output, callback, args, model).await;
            });
            stream
        },
    )
}
