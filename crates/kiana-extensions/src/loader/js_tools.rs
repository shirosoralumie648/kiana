use std::collections::HashMap;
use std::sync::Arc;

use kiana_agent_core::{AgentToolError, AgentToolResult, AgentToolUpdateCallback};
use kiana_ai::types::JsonValue;
use kiana_ext_api::BoxFuture;
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use rquickjs::{Ctx, Exception, Function, Object, Value};

use crate::engine::EngineResult;

use super::js_callbacks::{JsArg, JsArgBuilder, JsCallResult, JsCallback};
#[cfg(feature = "tui")]
use super::js_renderers::{js_render_call, js_render_result};
use super::js_values::{
    get_function, get_json, get_string, js_error_from_ctx, json_value, parse_json, value_to_json,
};
use super::tool_values::agent_tools_value;

/// 缺省 `execute` 的占位（JS 工具没写 execute 时调用会得到 TS TypeError 等价的错误）。
struct MissingToolExecute {
    name: String,
}

impl ToolDefinitionExecute for MissingToolExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        _params: JsonValue,
        _signal: Option<&'a tokio_util::sync::CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        let message = format!("tool.execute is not a function: {}", self.name);
        Box::pin(async move {
            Err(AgentToolError {
                message,
                name: Some("TypeError".to_string()),
                stack: None,
            })
        })
    }
}

/// 把 [`CancellationToken`](tokio_util::sync::CancellationToken) 物化成 JS `AbortSignal`。
///
/// 优先用 `js/context.js` 的 `__kiana_ctx.signal(handle)`（`instanceof AbortSignal`、`reason`、
/// `AbortSignal.any` 都成立；按 16 ms 轮询宿主 token）。context 单元未安装时退回一个普通的
/// `AbortController` + 一个 `spawn_local` 观察者（仅在 LocalSet 上可用）。
pub(super) fn abort_signal_value<'js>(
    ctx: &Ctx<'js>,
    token: &tokio_util::sync::CancellationToken,
) -> EngineResult<Value<'js>> {
    if let Ok(Some(kiana_ctx)) = ctx.globals().get::<_, Option<Object<'js>>>("__kiana_ctx")
        && let Ok(signal) = kiana_ctx.get::<_, Function<'js>>("signal")
    {
        let handle = crate::runner::context::register_signal_handle(token);
        return signal.call((handle,));
    }

    let controller: Object<'js> = ctx.eval("new AbortController()")?;
    let signal: Value<'js> = controller.get("signal")?;
    if token.is_cancelled() {
        let abort: Function<'js> = ctx.eval("(controller) => controller.abort()")?;
        abort.call::<_, ()>((controller,))?;
        return Ok(signal);
    }
    let make: Function<'js> = ctx.eval("(controller) => () => controller.abort()")?;
    let abort: Function<'js> = make.call((controller,))?;
    let callback = JsCallback::new(ctx, abort);
    let token = token.clone();
    tokio::task::spawn_local(async move {
        token.cancelled().await;
        let _ = callback.call(Vec::new());
        callback.release();
    });
    Ok(signal)
}

/// 把 `onUpdate` 物化成 JS 函数：JS 侧调用时把参数解析成 [`AgentToolResult`] 后转给宿主。
fn on_update_function<'js>(
    ctx: &Ctx<'js>,
    callback: AgentToolUpdateCallback,
) -> EngineResult<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, update: Value<'js>| -> EngineResult<()> {
            let json = value_to_json(&ctx, update)?;
            let result: AgentToolResult<JsonValue> =
                serde_json::from_value(json).map_err(|error| {
                    Exception::throw_message(&ctx, &format!("invalid tool update: {error}"))
                })?;
            callback(result);
            Ok(())
        },
    )
}

pub(super) fn on_update_value(on_update: AgentToolUpdateCallback) -> JsArgBuilder {
    Arc::new(move |ctx: &Ctx<'_>| -> EngineResult<Value<'_>> {
        Ok(on_update_function(ctx, Arc::clone(&on_update))?.into_value())
    })
}

/// JS `tool.execute(...)` 的适配器。
struct JsToolExecute {
    callback: JsCallback,
}

impl ToolDefinitionExecute for JsToolExecute {
    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a tokio_util::sync::CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
        ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        let callback = self.callback;
        let tool_call_id = tool_call_id.to_string();
        let signal = signal.cloned();
        Box::pin(async move {
            // `signal` / `onUpdate` 无法 JSON 化：用 `Build` 在目标 `Ctx` 里现造 JS 值。
            let signal_arg = match signal {
                Some(token) => JsArg::Build(Arc::new(move |ctx: &Ctx<'_>| {
                    abort_signal_value(ctx, &token)
                })),
                None => JsArg::Undefined,
            };
            let update_arg = match on_update {
                Some(on_update) => JsArg::Build(on_update_value(on_update)),
                None => JsArg::Undefined,
            };
            let args = vec![
                JsArg::Json(JsonValue::String(tool_call_id)),
                JsArg::Json(params),
                signal_arg,
                update_arg,
                JsArg::ToolContext(ctx),
            ];
            let value = callback
                .call_async_send(args)
                .await
                .map_err(|error| AgentToolError {
                    message: error.message,
                    name: Some(error.name),
                    stack: None,
                })?;
            // TS：`ToolResultMessage.content = finalized.result.content ?? []`（未类型化 JS
            // 工具可以省略 content，agent loop 用空数组兜底）。这里在反序列化前补齐，避免
            // 把缺 content 的工具结果误判为非法结果（lax-message-content.test.ts case 1）。
            let value = match value {
                JsonValue::Object(mut object) => {
                    if object.get("content").is_none_or(JsonValue::is_null) {
                        object.insert("content".to_owned(), JsonValue::Array(Vec::new()));
                    }
                    JsonValue::Object(object)
                }
                other => other,
            };
            serde_json::from_value::<AgentToolResult<JsonValue>>(value).map_err(|error| {
                AgentToolError {
                    message: format!("invalid tool result: {error}"),
                    name: Some("TypeError".to_string()),
                    stack: None,
                }
            })
        })
    }
}

/// JS `prepareLoadout(loadout)` 适配器。
///
/// 三个集合是 `AgentTool[]` 的 JS 视图；三个按名查询是同步函数。TS 的 `loadout` 在
/// 本次同步调用期间有效，但扩展可以把它保存下来（例如 `saved = loadout`）并在之后调用
/// 查询方法；因此这里把查询所需的映射**复制**进 JS 闭包，而不是捕获指向会话栈帧的
/// 借用。这样即使 `prepareLoadout` 已返回、`SessionToolLoadout` 已释放，闭包仍然只
/// 访问自己拥有的数据，不会出现 use-after-free。
fn js_prepare_loadout<'js>(
    ctx: &Ctx<'js>,
    function: Function<'js>,
) -> kiana_ext_api::tool_types::PrepareLoadoutFn {
    let callback = JsCallback::new(ctx, function);
    Arc::new(
        move |loadout: &dyn kiana_ext_api::tool_types::ToolLoadout| {
            callback
                .with_call(|ctx, function| {
                    let declared = loadout.declared().to_vec();
                    let callable = loadout.callable().to_vec();
                    let registered = loadout.registered().to_vec();

                    // 按工具名快照三个查询方法的返回值。`registered()` 覆盖全部已注册
                    // 工具；`declared()`/`callable()` 是它的子集，但仍显式并入，避免
                    // 某个实现让两者不同步时丢掉名字。
                    let mut names: std::collections::HashSet<String> =
                        std::collections::HashSet::new();
                    for tool in declared
                        .iter()
                        .chain(callable.iter())
                        .chain(registered.iter())
                    {
                        names.insert(tool.name.clone());
                    }
                    let mut exposures = HashMap::new();
                    let mut namespaces = HashMap::new();
                    let mut prompt_guidelines = HashMap::new();
                    for name in names {
                        exposures.insert(name.clone(), loadout.get_exposure(&name));
                        if let Some(namespace) = loadout.get_namespace(&name) {
                            namespaces.insert(name.clone(), namespace.clone());
                        }
                        prompt_guidelines
                            .insert(name.clone(), loadout.get_prompt_guidelines(&name).to_vec());
                    }

                    let object = Object::new(ctx.clone())?;
                    object.set("declared", agent_tools_value(ctx, &declared)?)?;
                    object.set("callable", agent_tools_value(ctx, &callable)?)?;
                    object.set("registered", agent_tools_value(ctx, &registered)?)?;
                    object.set(
                        "getExposure",
                        Function::new(ctx.clone(), move |name: String| -> EngineResult<String> {
                            let exposure = exposures
                                .get(&name)
                                .copied()
                                .unwrap_or(kiana_ext_api::tool_types::ToolExposure::Direct);
                            let value = serde_json::to_value(exposure).unwrap_or(JsonValue::Null);
                            Ok(value.as_str().unwrap_or("direct").to_string())
                        })?,
                    )?;
                    object.set("getNamespace", loadout_namespace_function(ctx, namespaces)?)?;
                    object.set(
                        "getPromptGuidelines",
                        loadout_guidelines_function(ctx, prompt_guidelines)?,
                    )?;
                    let mut args = rquickjs::function::Args::new_unsized(ctx.clone());
                    args.push_arg(object).map_err(|_| js_error_from_ctx(ctx))?;
                    let value = function
                        .call_arg::<Value<'_>>(args)
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    if value.is_null() || value.is_undefined() {
                        return Ok(None);
                    }
                    let json = value_to_json(ctx, value).map_err(|_| js_error_from_ctx(ctx))?;
                    serde_json::from_value(json)
                        .map(Some)
                        .map_err(|_| js_error_from_ctx(ctx))
                })
                .ok()
                .flatten()
        },
    )
}

/// `ToolLoadout.getNamespace(name)` 的 JS 函数。
fn loadout_namespace_function<'js>(
    ctx: &Ctx<'js>,
    namespaces: HashMap<String, kiana_ext_api::tool_types::ToolNamespace>,
) -> EngineResult<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, name: String| -> EngineResult<Value<'js>> {
            match namespaces.get(&name) {
                Some(namespace) => json_value(
                    &ctx,
                    &serde_json::to_value(namespace).unwrap_or(JsonValue::Null),
                ),
                None => Ok(Value::new_undefined(ctx.clone())),
            }
        },
    )
}

/// `ToolLoadout.getPromptGuidelines(name)` 的 JS 函数。
fn loadout_guidelines_function<'js>(
    ctx: &Ctx<'js>,
    guidelines: HashMap<String, Vec<String>>,
) -> EngineResult<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, name: String| -> EngineResult<Value<'js>> {
            let values = guidelines.get(&name).cloned().unwrap_or_default();
            json_value(
                &ctx,
                &serde_json::to_value(values).unwrap_or_else(|_| JsonValue::Array(Vec::new())),
            )
        },
    )
}

/// JS 工具定义 → [`ToolDefinition`]（TS 的 `registerTool({...})`）。
///
/// 逐字段读取；`execute` 缺省时用 `MissingToolExecute`（调用时返回 `TypeError` 等价的错误，
/// 与 TS 调用非函数成员一致），其余回调缺省即 `None`。`parameters` 缺省为
/// `JsonValue::Null`，对象校验由调用方（`register_tool_checked` / host `registerTool`）负责。
pub(super) fn tool_definition_from_js<'js>(
    ctx: &Ctx<'js>,
    tool: &Object<'js>,
) -> EngineResult<ToolDefinition> {
    let name = get_string(tool, "name")?.unwrap_or_default();
    let label = get_string(tool, "label")?.unwrap_or_else(|| name.clone());
    let description = get_string(tool, "description")?.unwrap_or_default();
    let prompt_snippet = get_string(tool, "promptSnippet")?;
    let prompt_guidelines = match get_json(ctx, tool, "promptGuidelines")? {
        Some(value) => Some(parse_json::<Vec<String>>(
            &ctx.clone(),
            value,
            "promptGuidelines",
        )?),
        None => None,
    };
    let parameters = get_json(ctx, tool, "parameters")?.unwrap_or(JsonValue::Null);
    let constrained_sampling = get_json(ctx, tool, "constrainedSampling")?
        .map(|value| parse_json(&ctx.clone(), value, "constrainedSampling"))
        .transpose()?;
    #[cfg(feature = "tui")]
    let render_shell = get_json(ctx, tool, "renderShell")?
        .map(|value| parse_json(&ctx.clone(), value, "renderShell"))
        .transpose()?;
    let prepare_arguments = get_function(tool, "prepareArguments")?.map(|function| {
        let callback = JsCallback::new(ctx, function);
        Arc::new(move |params: &mut JsonValue| -> Option<JsonValue> {
            let value = callback.call(vec![JsArg::Json(params.clone())]).ok()?;
            match value {
                JsCallResult::Value(JsonValue::Null) => None,
                JsCallResult::Value(value) => {
                    *params = value.clone();
                    Some(value)
                }
                JsCallResult::Pending(_) => None,
            }
        }) as kiana_ext_api::tool_types::PrepareArgumentsFn
    });
    let output_schema = get_json(ctx, tool, "outputSchema")?;
    let exposure = get_json(ctx, tool, "exposure")?
        .map(|value| parse_json(&ctx.clone(), value, "exposure"))
        .transpose()?;
    let namespace = get_json(ctx, tool, "namespace")?
        .map(|value| parse_json(&ctx.clone(), value, "namespace"))
        .transpose()?;
    let annotations = get_json(ctx, tool, "annotations")?
        .map(|value| parse_json(&ctx.clone(), value, "annotations"))
        .transpose()?;
    let default_active = match tool.get::<_, Option<Value<'js>>>("defaultActive")? {
        Some(value) => value.as_bool(),
        None => None,
    };
    let execution_mode = get_json(ctx, tool, "executionMode")?
        .map(|value| parse_json(&ctx.clone(), value, "executionMode"))
        .transpose()?;
    let reaches_tools = get_function(tool, "reachesTools")?.map(|function| {
        let callback = JsCallback::new(ctx, function);
        Arc::new(
            move |input: &JsonValue| -> kiana_ext_api::tool_types::ReachesToolsResult {
                match callback.call(vec![JsArg::Json(input.clone())]) {
                    Ok(JsCallResult::Value(JsonValue::String(text))) if text == "all" => {
                        kiana_ext_api::tool_types::ReachesToolsResult::All
                    }
                    Ok(JsCallResult::Value(JsonValue::Array(names))) => {
                        kiana_ext_api::tool_types::ReachesToolsResult::Names(
                            names
                                .into_iter()
                                .filter_map(|name| name.as_str().map(str::to_string))
                                .collect(),
                        )
                    }
                    _ => kiana_ext_api::tool_types::ReachesToolsResult::Names(Vec::new()),
                }
            },
        ) as kiana_ext_api::tool_types::ReachesToolsFn
    });
    let execute: Arc<dyn ToolDefinitionExecute> = match get_function(tool, "execute")? {
        Some(function) => Arc::new(JsToolExecute {
            // TS `definition.execute(...)`（tool-definition-wrapper.ts:22）以工具定义对象
            // 为 `this`；扩展把辅助数据挂在工具对象上时依赖它。
            callback: JsCallback::new_with_this(ctx, function, tool.clone().into_value()),
        }),
        None => Arc::new(MissingToolExecute { name: name.clone() }),
    };
    #[cfg(feature = "tui")]
    let render_call =
        get_function(tool, "renderCall")?.map(|function| js_render_call(ctx, function));
    #[cfg(feature = "tui")]
    let render_result =
        get_function(tool, "renderResult")?.map(|function| js_render_result(ctx, function));
    let prepare_loadout =
        get_function(tool, "prepareLoadout")?.map(|function| js_prepare_loadout(ctx, function));

    Ok(ToolDefinition {
        name,
        label,
        description,
        prompt_snippet,
        prompt_guidelines,
        parameters,
        constrained_sampling,
        #[cfg(feature = "tui")]
        render_shell,
        prepare_arguments,
        output_schema,
        exposure,
        namespace,
        reaches_tools,
        annotations,
        default_active,
        prepare_loadout,
        execution_mode,
        execute,
        #[cfg(feature = "tui")]
        render_call,
        #[cfg(feature = "tui")]
        render_result,
    })
}
