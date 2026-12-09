use std::sync::Arc;

use kiana_ai::types::JsonValue;
use kiana_ext_api::types::ExtensionContextApi;
use rquickjs::{Ctx, Function, Object, Persistent, Promise, Value};

use crate::engine::EngineResult;

use super::handler_state::{
    set_handler_event_mutation, set_handler_event_refs, set_handler_input_images_same_ref,
    set_handler_messages_changed,
};
use super::js_callbacks::{
    JsCallback, JsCallbackError, context_arg_value, engine_for_context, engine_missing_error,
};
use super::js_promises::await_js_promise_value;
use super::js_values::{js_error_from_ctx, json_value, value_to_json};

impl JsCallback {
    /// 调用一个事件 handler，保留原始返回值（函数不丢）并读回**同一个**事件对象。
    ///
    /// `user_bash` 的 `{ operations }` 携带 JS 函数，返回值不能 JSON 化；事件对象的共享
    /// 语义（TS 里 handler 与 runner 是同一个对象）仍需要读回。失败时事件对象同样读回
    /// 并放进线程本地槽（抛错前的就地修改不回滚）。
    #[allow(clippy::type_complexity)]
    pub(super) async fn call_handler_raw_with_event(
        &self,
        event_json: JsonValue,
        context: Option<Arc<dyn ExtensionContextApi>>,
    ) -> Result<(Persistent<Value<'static>>, JsonValue), JsCallbackError> {
        let engine = engine_for_context(self.owner).ok_or_else(engine_missing_error)?;
        let (promise, sync_value, event_handle, call_error) = engine.with_js_handler_deadline(
            |ctx| -> Result<
                (
                    Option<Persistent<Promise<'static>>>,
                    Option<Persistent<Value<'static>>>,
                    Persistent<Object<'static>>,
                    Option<JsCallbackError>,
                ),
                JsCallbackError,
            > {
                self.with_function(&ctx, |ctx, function| {
                    let event_object = json_value(ctx, &event_json)?
                        .as_object()
                        .cloned()
                        .ok_or_else(|| JsCallbackError {
                            name: "Error".to_string(),
                            message: "event is not an object".to_string(),
                        })?;
                    let ctx_value = context_arg_value(ctx, context.clone())
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    let mut args = rquickjs::function::Args::new_unsized(ctx.clone());
                    args.push_arg(event_object.clone())
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    args.push_arg(ctx_value)
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    let event_handle = Persistent::save(ctx, event_object);
                    match function.call_arg::<Value<'_>>(args) {
                        Ok(value) => match value.as_promise().cloned() {
                            Some(promise) => Ok((
                                Some(Persistent::save(ctx, promise)),
                                None,
                                event_handle,
                                None,
                            )),
                            None => {
                                Ok((None, Some(Persistent::save(ctx, value)), event_handle, None))
                            }
                        },
                        Err(_) => {
                            let error = js_error_from_ctx(ctx);
                            Ok((None, None, event_handle, Some(error)))
                        }
                    }
                })?
            },
        )?;
        let result = match call_error {
            Some(error) => Err(error),
            None => match promise {
                Some(promise) => await_js_promise_value(&engine, promise).await,
                None => Ok(sync_value.expect("sync handler value")),
            },
        };
        let event = engine.with_js(|ctx| -> Result<JsonValue, JsCallbackError> {
            let event = event_handle
                .clone()
                .restore(&ctx)
                .map_err(|error| JsCallbackError {
                    name: "Error".to_string(),
                    message: error.to_string(),
                })?;
            value_to_json(&ctx, event.into_value()).map_err(|_| js_error_from_ctx(&ctx))
        })?;
        match result {
            Ok(value) => Ok((value, event)),
            Err(error) => {
                set_handler_event_mutation(event);
                Err(error)
            }
        }
    }

    /// 调用一个标准事件 handler，并在返回后读回**同一个**事件对象（`context` 事件允许
    /// handler 就地修改 `event.messages`，TS 会把该修改合并给后续 handler）。
    ///
    /// 返回 `(handler 返回值, 事件对象当前的 messages 字段)`。
    #[allow(clippy::type_complexity)]
    #[cfg_attr(not(test), allow(dead_code))] // 只被 `regression_tests` 使用
    pub(super) async fn call_with_event_mutation(
        &self,
        event_json: JsonValue,
        context: Option<Arc<dyn ExtensionContextApi>>,
    ) -> Result<(JsonValue, JsonValue), JsCallbackError> {
        let (result, event, _) = self
            .call_with_event_capture(event_json, context, false)
            .await?;
        Ok((
            result,
            event.get("messages").cloned().unwrap_or(JsonValue::Null),
        ))
    }

    /// 调用标准事件 handler 并读回**整个**事件对象（TS 的共享对象语义）。
    ///
    /// 返回 `(handler 返回值, 事件对象当前的完整 JSON)`。事件上的 getter（如
    /// `before_agent_start.systemPrompt`）在 `json_stringify` 时求值，与 TS 每次读取
    /// 时求值的行为在跨 handler 的粒度上一致。
    #[allow(clippy::type_complexity)]
    pub(super) async fn call_with_event_capture(
        &self,
        event_json: JsonValue,
        context: Option<Arc<dyn ExtensionContextApi>>,
        track_messages: bool,
    ) -> Result<(JsonValue, JsonValue, JsonValue), JsCallbackError> {
        let engine = engine_for_context(self.owner).ok_or_else(engine_missing_error)?;
        let captured = engine.with_js_handler_deadline(|ctx| {
            self.with_function(&ctx, |ctx, function| {
                capture_event_call(ctx, function, &event_json, &context, track_messages)
            })?
        })?;
        let result: Result<Option<Persistent<Value<'static>>>, JsCallbackError> =
            match captured.error {
                Some(error) => Err(error),
                None => match captured.promise {
                    Some(promise) => await_js_promise_value(&engine, promise).await.map(Some),
                    None => Ok(captured.returned),
                },
            };
        // 调用后的第二个 JS 事务：恢复事件对象与 handler 返回值，做引用比较
        // （messages 数组、顶层属性、`images`），并把事件对象整体读回 JSON。
        // 失败路径也在这里读回（抛错前的就地修改不回滚），然后交给 host 桥。
        match result {
            Ok(returned) => {
                let (value, refs, event) = engine.with_js(
                    |ctx| -> Result<(JsonValue, JsonValue, JsonValue), JsCallbackError> {
                        let event = captured.event.clone().restore(&ctx).map_err(|error| {
                            JsCallbackError {
                                name: "Error".to_string(),
                                message: error.to_string(),
                            }
                        })?;
                        if let (Some(array), Some(snapshot)) =
                            (&captured.messages_array, &captured.messages_snapshot)
                        {
                            set_handler_messages_changed(messages_changed_for_saved_array(
                                &ctx, array, snapshot,
                            ));
                        }
                        let returned_value = match &returned {
                            Some(handle) => {
                                Some(handle.clone().restore(&ctx).map_err(|error| {
                                    JsCallbackError {
                                        name: "Error".to_string(),
                                        message: error.to_string(),
                                    }
                                })?)
                            }
                            None => None,
                        };
                        set_handler_input_images_same_ref(input_images_same_ref(
                            &ctx,
                            returned_value.as_ref(),
                            &captured.saved_values,
                        ));
                        let value = match returned_value {
                            Some(value) => {
                                value_to_json(&ctx, value).map_err(|_| js_error_from_ctx(&ctx))?
                            }
                            None => JsonValue::Null,
                        };
                        let refs = event_value_refs(&ctx, &event, &captured.saved_values);
                        let readback = value_to_json(&ctx, event.into_value())
                            .map_err(|_| js_error_from_ctx(&ctx))?;
                        Ok((value, refs, readback))
                    },
                )?;
                Ok((value, event, refs))
            }
            Err(error) => {
                let (refs, event) =
                    engine.with_js(|ctx| -> Result<(JsonValue, JsonValue), JsCallbackError> {
                        let event = captured.event.clone().restore(&ctx).map_err(|error| {
                            JsCallbackError {
                                name: "Error".to_string(),
                                message: error.to_string(),
                            }
                        })?;
                        if let (Some(array), Some(snapshot)) =
                            (&captured.messages_array, &captured.messages_snapshot)
                        {
                            set_handler_messages_changed(messages_changed_for_saved_array(
                                &ctx, array, snapshot,
                            ));
                        }
                        let refs = event_value_refs(&ctx, &event, &captured.saved_values);
                        let readback = value_to_json(&ctx, event.into_value())
                            .map_err(|_| js_error_from_ctx(&ctx))?;
                        Ok((refs, readback))
                    })?;
                // 失败路径：把读回的事件对象留给 host 桥（dispatch.js 先应用再抛出）。
                set_handler_event_mutation(event);
                set_handler_event_refs(refs);
                Err(error)
            }
        }
    }
}

fn capture_event_call<'js>(
    ctx: &Ctx<'js>,
    function: Function<'js>,
    event_json: &JsonValue,
    context: &Option<Arc<dyn ExtensionContextApi>>,
    track_messages: bool,
) -> Result<CapturedEvent, JsCallbackError> {
    let event_object = handler_event_object(ctx, event_json)?;
    // `context` 事件的 `sameMessages` 引用比较只能在 JS 运行时里做：
    // 记录调用前 `event.messages` 数组本体与元素引用，调用后比较**原数组**。
    let (messages_array, messages_snapshot) = if track_messages {
        match snapshot_message_refs(ctx, &event_object) {
            Some((array, refs)) => (Some(array), Some(refs)),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    // 顶层属性的 JS 值快照：区分「handler 原地修改共享对象」与「重新赋值」。
    // TS 对逐 handler 重建的事件对象只采纳前者的嵌套修改。
    let saved_values = snapshot_event_values(ctx, &event_object, event_json);
    let ctx_value = context_arg_value(ctx, context.clone()).map_err(|_| js_error_from_ctx(ctx))?;
    // `before_agent_start` 的 `ctx.getSystemPrompt()` 也必须按**当前**选项
    // 重渲染（TS 用 `() => buildSystemPrompt(currentOptions)` 覆盖该槽）。
    install_before_agent_start_ctx_override(ctx, &event_object, &ctx_value, event_json)?;
    let mut args = rquickjs::function::Args::new_unsized(ctx.clone());
    args.push_arg(event_object.clone())
        .map_err(|_| js_error_from_ctx(ctx))?;
    args.push_arg(ctx_value)
        .map_err(|_| js_error_from_ctx(ctx))?;
    let event_handle = Persistent::save(ctx, event_object);
    match function.call_arg::<Value<'_>>(args) {
        Ok(returned) => match returned.as_promise().cloned() {
            Some(promise) => Ok(CapturedEvent {
                promise: Some(Persistent::save(ctx, promise)),
                returned: None,
                event: event_handle,
                error: None,
                saved_values,
                messages_array,
                messages_snapshot,
            }),
            None => Ok(CapturedEvent {
                promise: None,
                returned: Some(Persistent::save(ctx, returned)),
                event: event_handle,
                error: None,
                saved_values,
                messages_array,
                messages_snapshot,
            }),
        },
        Err(_) => {
            // handler 同步抛错：事件对象仍然要读回（抛错前的就地修改）。
            let error = js_error_from_ctx(ctx);
            Ok(CapturedEvent {
                promise: None,
                returned: None,
                event: event_handle,
                error: Some(error),
                saved_values,
                messages_array,
                messages_snapshot,
            })
        }
    }
}

/// 构造 handler 收到的事件对象。
///
/// TS 的 `before_agent_start` 事件对象是 `{ ...trigger, type, get systemPrompt() {…},
/// systemPromptOptions }`：`systemPrompt` 是**访问器**（每次读取按当前选项重新渲染，且
/// 没有 setter），`images` 键在 user 触发器上始终存在（无图片时为 `undefined`）。Node/V8
/// 把访问器排在字面量里的数据属性之后，因此 getter 最后定义。
fn handler_event_object<'js>(ctx: &Ctx<'js>, event_json: &JsonValue) -> EngineResult<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    let is_before_agent_start =
        event_json.get("type").and_then(JsonValue::as_str) == Some("before_agent_start");
    let needs_images = is_before_agent_start
        && event_json.get("messageType").and_then(JsonValue::as_str) == Some("user")
        && event_json.get("images").is_none();
    if let Some(map) = event_json.as_object() {
        for (key, value) in map {
            if needs_images && key == "type" {
                object.set("images", Value::new_undefined(ctx.clone()))?;
            }
            object.set(key.clone(), json_value(ctx, value)?)?;
        }
    }
    if !is_before_agent_start {
        return Ok(object);
    }
    let original: Option<String> = object.get::<_, Option<String>>("systemPrompt")?;
    // TS 的 getter 闭包捕获 `currentOptions` 对象本身（不是 `this.systemPromptOptions`）：
    // handler 重新赋值 `event.systemPromptOptions` 不影响渲染，但对该对象的**原地修改**可见。
    let options: Value<'js> = object.get("systemPromptOptions")?;
    object.remove("systemPrompt")?;
    let getter = move |ctx: Ctx<'js>| -> EngineResult<Value<'js>> {
        // dispatch.js 在 `before_agent_start` 派发期间安装当前渲染器；把捕获的选项对象传给
        // 它，这样 handler 在读取前对选项做的原地修改也能看到。直接调用（不经 dispatch.js）
        // 时退回入口时的渲染值。
        let render: Option<Function<'js>> =
            ctx.globals().get("__kiana_before_agent_start_render")?;
        if let Some(render) = render {
            return render.call::<_, Value<'js>>((options.clone(),));
        }
        match &original {
            Some(text) => {
                rquickjs::String::from_str(ctx.clone(), text).map(|text| text.into_value())
            }
            None => Ok(Value::new_undefined(ctx.clone())),
        }
    };
    object.prop(
        "systemPrompt",
        rquickjs::object::Accessor::from(getter)
            .enumerable()
            .configurable(),
    )?;
    Ok(object)
}

/// `before_agent_start`：把物化出的 `ctx.getSystemPrompt` 换成按事件对象**当前**选项渲染。
///
/// TS: `ctx.getSystemPrompt = () => buildSystemPrompt(currentOptions)`；`currentOptions` 就是
/// handler 拿到的 `event.systemPromptOptions`（同一个对象）。跨 JSON 桥后选项是独立副本，
/// 因此在 handler 调用前覆盖 ctx 方法、读取本事件对象的选项（dispatch.js 安装在全局的
/// `__kiana_before_agent_start_render(options)`）。没有安装渲染器时调用原始方法。
fn install_before_agent_start_ctx_override<'js>(
    ctx: &Ctx<'js>,
    event: &Object<'js>,
    ctx_value: &Value<'js>,
    event_json: &JsonValue,
) -> EngineResult<()> {
    if event_json.get("type").and_then(JsonValue::as_str) != Some("before_agent_start") {
        return Ok(());
    }
    let Some(ctx_object) = ctx_value.as_object().cloned() else {
        return Ok(());
    };
    let original: Option<Function<'js>> = ctx_object.get("getSystemPrompt")?;
    if original.is_none() {
        return Ok(());
    }
    // 与事件 getter 一样捕获当前选项对象（重新赋值不影响渲染，原地修改可见）。
    let options: Value<'js> = event.get("systemPromptOptions")?;
    let getter = move |ctx: Ctx<'js>| -> EngineResult<Value<'js>> {
        let render: Option<Function<'js>> =
            ctx.globals().get("__kiana_before_agent_start_render")?;
        if let Some(render) = render {
            return render.call::<_, Value<'js>>((options.clone(),));
        }
        // `makeContext` 的方法闭包捕获 `native`，不依赖 `this`。
        match &original {
            Some(original) => original.call::<_, Value<'js>>(()),
            None => Ok(Value::new_undefined(ctx.clone())),
        }
    };
    ctx_object.set("getSystemPrompt", Function::new(ctx.clone(), getter)?)?;
    Ok(())
}

/// 调用前记录事件对象各顶层属性的 JS 值（`systemPrompt` 访问器除外）。
fn snapshot_event_values<'js>(
    ctx: &Ctx<'js>,
    event: &Object<'js>,
    event_json: &JsonValue,
) -> Vec<(String, Persistent<Value<'static>>)> {
    let mut saved = Vec::new();
    let Some(map) = event_json.as_object() else {
        return saved;
    };
    for key in map.keys() {
        if key == "systemPrompt" {
            continue;
        }
        let Ok(Some(value)) = event.get::<_, Option<Value<'js>>>(key.as_str()) else {
            continue;
        };
        saved.push((key.clone(), Persistent::save(ctx, value)));
    }
    saved
}

/// 调用后比较顶层属性：`same`（可能是原地修改）、`changed`（重新赋值）、`deleted`。
///
/// dispatch.js 对逐 handler 重建的事件对象只采纳 `same` 属性的嵌套内容；缺少的键
/// （handler 新加）按 `changed` 处理。
fn event_value_refs<'js>(
    ctx: &Ctx<'js>,
    event: &Object<'js>,
    saved: &[(String, Persistent<Value<'static>>)],
) -> JsonValue {
    let mut refs = serde_json::Map::new();
    for (key, saved_value) in saved {
        let status = match (
            saved_value.clone().restore(ctx),
            event.get::<_, Option<Value<'js>>>(key.as_str()),
        ) {
            (Ok(saved_value), Ok(Some(current))) if current == saved_value => "same",
            (Ok(_), Ok(Some(_))) => "changed",
            _ => "deleted",
        };
        refs.insert(key.clone(), JsonValue::String(status.to_owned()));
    }
    JsonValue::Object(refs)
}

/// `input` handler 返回的 `images` 与调用前事件的 `images` 是否为同一 JS 引用。
///
/// TS: `currentImages = result.images ?? currentImages` 之后按引用比较
/// `currentImages !== images`；跨 JSON 桥只有这里能测出「返回的就是原数组」。
fn input_images_same_ref<'js>(
    ctx: &Ctx<'js>,
    returned: Option<&Value<'js>>,
    saved: &[(String, Persistent<Value<'static>>)],
) -> Option<bool> {
    let object = returned?.as_object()?;
    let returned_images = object
        .get::<_, Option<Value<'js>>>("images")
        .ok()
        .flatten()?;
    let (_, original) = saved.iter().find(|(key, _)| key == "images")?;
    let original = original.clone().restore(ctx).ok()?;
    Some(returned_images == original)
}

/// 记录 `event.messages` 数组本体与元素引用（TS 的 `visibleMessages.slice()`）。
///
/// 只在 `context` / `context_with_system` 的适配器里使用：调用后比较**原数组对象**的
/// 元素引用。handler 重新赋值 `event.messages` 时原数组不变，`sameMessages` 仍为 true
/// （TS 也只观察 `visibleMessages` 本身）。
fn snapshot_message_refs<'js>(
    ctx: &Ctx<'js>,
    event: &Object<'js>,
) -> Option<(Persistent<Value<'static>>, Vec<Persistent<Value<'static>>>)> {
    let messages = event.get::<_, Value<'js>>("messages").ok()?;
    let array = messages.as_array()?;
    let mut snapshot = Vec::with_capacity(array.len());
    for index in 0..array.len() {
        let value = array.get::<Value<'js>>(index).ok()?;
        snapshot.push(Persistent::save(ctx, value));
    }
    Some((Persistent::save(ctx, messages), snapshot))
}

/// TS 的 `sameMessages(current, snapshot)`：长度相同且逐元素**引用**相等。
fn messages_same_refs<'js>(
    ctx: &Ctx<'js>,
    array_value: Value<'js>,
    snapshot: &[Persistent<Value<'static>>],
) -> bool {
    let Some(array) = array_value.as_array() else {
        return false;
    };
    if array.len() != snapshot.len() {
        return false;
    }
    for (index, saved) in snapshot.iter().enumerate() {
        let Ok(value) = array.get::<Value<'js>>(index) else {
            return false;
        };
        let Ok(saved) = saved.clone().restore(ctx) else {
            return false;
        };
        // `Value` 的 `PartialEq` 比较原始 JSValue（对象按指针，即 `===`）。
        if value != saved {
            return false;
        }
    }
    true
}

/// 调用前保存的 `messages` 数组是否按引用被改动（元素增删/替换）。
fn messages_changed_for_saved_array(
    ctx: &Ctx<'_>,
    array: &Persistent<Value<'static>>,
    snapshot: &[Persistent<Value<'static>>],
) -> bool {
    match array.clone().restore(ctx) {
        Ok(value) => !messages_same_refs(ctx, value, snapshot),
        Err(_) => true,
    }
}

/// 一次事件 handler 调用需要读回的状态（跨同步调用与 Promise settle 两个 JS 事务）。
struct CapturedEvent {
    /// handler 返回的 Promise（异步 handler）。
    promise: Option<Persistent<Promise<'static>>>,
    /// handler 的原始返回值（同步返回值或 Promise settle 后的值）。
    returned: Option<Persistent<Value<'static>>>,
    /// 同一个事件对象（调用后读回）。
    event: Persistent<Object<'static>>,
    /// 同步抛出物。
    error: Option<JsCallbackError>,
    /// 调用前各顶层属性的 JS 值。
    saved_values: Vec<(String, Persistent<Value<'static>>)>,
    /// 调用前 `event.messages` 数组本体。
    messages_array: Option<Persistent<Value<'static>>>,
    /// 调用前 `event.messages` 的元素引用。
    messages_snapshot: Option<Vec<Persistent<Value<'static>>>>,
}
