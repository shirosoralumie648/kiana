use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_agent_core::{AgentTool, AgentToolResult, AgentToolUpdateCallback};
use kiana_ai::types::JsonValue;
use kiana_ext_api::{ExtensionCapability, check_capability};
use rquickjs::class::Trace;
use rquickjs::function::Opt;
use rquickjs::{Class, Ctx, Exception, Function, JsLifetime, Object, Value};

use super::{install_function, js_to_json, json_to_js, set_opt_json};
use crate::engine::{EngineResult, HostCall, HostValue};
use crate::loader::js_host::{
    JsHostConfig,
    policy::{Access, FsAccess},
};

pub(super) const TOOL_EXECUTE_KIND: &str = "kiana.codex.tool-execute";

/// Native tool handle and the nested scope active when the tool was created.
#[derive(Clone, Trace, JsLifetime)]
#[rquickjs::class]
struct RegisteredNativeTool {
    #[qjs(skip_trace)]
    tool: Arc<AgentTool>,
    #[qjs(skip_trace)]
    access: NativeToolAccess,
    #[qjs(skip_trace)]
    cwd: String,
    #[qjs(skip_trace)]
    nested_scope: Option<crate::runner::NestedToolScopeValue>,
    #[qjs(skip_trace)]
    cwd_override: Option<PathBuf>,
}

#[derive(Clone, Copy)]
enum NativeToolAccess {
    Shell,
    Filesystem(Access),
}

impl NativeToolAccess {
    fn check_cwd(self, config: &Arc<JsHostConfig>, cwd: &str) -> Result<String, String> {
        if config.is_trusted_compatibility() {
            return std::path::absolute(if cwd.is_empty() { "." } else { cwd })
                .map_err(|error| error.to_string())?
                .into_os_string()
                .into_string()
                .map_err(|_| "tool working directory is not Unicode".to_owned());
        }
        let fs = FsAccess::for_tools(config, None);
        match self {
            Self::Shell => {
                check_capability(&config.capabilities, ExtensionCapability::ShellExec)
                    .map_err(|error| error.to_string())?;
                fs.checked_path_text(cwd, Access::Read, true)
                    .or_else(|error| {
                        if error.kind() == std::io::ErrorKind::PermissionDenied {
                            fs.checked_path_text(cwd, Access::Write, true)
                        } else {
                            Err(error)
                        }
                    })
            }
            Self::Filesystem(access) => fs.checked_path_text(cwd, access, true),
        }
        .map_err(|error| error.to_string())
    }
}

pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    target: &Object<'js>,
    config: &Arc<JsHostConfig>,
) -> EngineResult<()> {
    // 工具工厂。`create*Tool` 返回 TS 的 AgentTool 形状；`create*ToolDefinition` 返回
    // ToolDefinition 形状（含 promptSnippet/promptGuidelines，渲染器在 Rust 侧无法暴露，写成
    // undefined）。`createBashTool` 与 TS 一样额外带 promptSnippet/promptGuidelines。
    use NativeToolAccess::{Filesystem, Shell};
    macro_rules! tool_factory {
        ($name:literal, $create:path, $access:expr) => {{
            let config = Arc::clone(config);
            install_function(
                ctx,
                target,
                $name,
                move |ctx: Ctx<'js>, cwd: String| -> EngineResult<Value<'js>> {
                    let access = $access;
                    let cwd = checked_tool_cwd(&ctx, &config, access, &cwd)?;
                    let tool = $create(cwd.clone(), None);
                    agent_tool_to_js(&ctx, tool, None, access, cwd)
                },
            )?;
        }};
    }
    macro_rules! tool_definition_factory {
        ($name:literal, $definition:path, $access:expr) => {{
            let config = Arc::clone(config);
            install_function(
                ctx,
                target,
                $name,
                move |ctx: Ctx<'js>, cwd: String| -> EngineResult<Value<'js>> {
                    let access = $access;
                    let cwd = checked_tool_cwd(&ctx, &config, access, &cwd)?;
                    let definition = $definition(cwd.clone(), None);
                    tool_definition_to_js(&ctx, definition, access, cwd)
                },
            )?;
        }};
    }
    install_bash_factory(ctx, target, config)?;
    tool_definition_factory!(
        "createBashToolDefinition",
        kiana_tools::bash::create_bash_tool_definition,
        Shell
    );
    tool_factory!(
        "createEditTool",
        kiana_tools::edit::create_edit_tool,
        Filesystem(Access::Write)
    );
    tool_definition_factory!(
        "createEditToolDefinition",
        kiana_tools::edit::create_edit_tool_definition,
        Filesystem(Access::Write)
    );
    tool_factory!(
        "createFindTool",
        kiana_tools::find::create_find_tool,
        Filesystem(Access::Read)
    );
    tool_definition_factory!(
        "createFindToolDefinition",
        kiana_tools::find::create_find_tool_definition,
        Filesystem(Access::Read)
    );
    tool_factory!(
        "createGrepTool",
        kiana_tools::grep::create_grep_tool,
        Filesystem(Access::Read)
    );
    tool_definition_factory!(
        "createGrepToolDefinition",
        kiana_tools::grep::create_grep_tool_definition,
        Filesystem(Access::Read)
    );
    tool_factory!(
        "createLsTool",
        kiana_tools::ls::create_ls_tool,
        Filesystem(Access::Read)
    );
    tool_definition_factory!(
        "createLsToolDefinition",
        kiana_tools::ls::create_ls_tool_definition,
        Filesystem(Access::Read)
    );
    tool_factory!(
        "createReadTool",
        kiana_tools::read::create_read_tool,
        Filesystem(Access::Read)
    );
    tool_definition_factory!(
        "createReadToolDefinition",
        kiana_tools::read::create_read_tool_definition,
        Filesystem(Access::Read)
    );
    tool_factory!(
        "createWriteTool",
        kiana_tools::write::create_write_tool,
        Filesystem(Access::Write)
    );
    tool_definition_factory!(
        "createWriteToolDefinition",
        kiana_tools::write::create_write_tool_definition,
        Filesystem(Access::Write)
    );
    Ok(())
}

fn install_bash_factory<'js>(
    ctx: &Ctx<'js>,
    target: &Object<'js>,
    config: &Arc<JsHostConfig>,
) -> EngineResult<()> {
    use NativeToolAccess::Shell;
    let bash_config = Arc::clone(config);
    install_function(
        ctx,
        target,
        "createBashTool",
        move |ctx: Ctx<'js>, cwd: String| -> EngineResult<Value<'js>> {
            let cwd = checked_tool_cwd(&ctx, &bash_config, Shell, &cwd)?;
            let tool = kiana_tools::bash::create_bash_tool(cwd.clone(), None);
            let definition = kiana_tools::bash::create_bash_tool_definition(cwd.clone(), None);
            agent_tool_to_js(
                &ctx,
                tool,
                Some((definition.prompt_snippet, definition.prompt_guidelines)),
                Shell,
                cwd,
            )
        },
    )
}

fn checked_tool_cwd(
    ctx: &Ctx<'_>,
    config: &Arc<JsHostConfig>,
    access: NativeToolAccess,
    cwd: &str,
) -> EngineResult<String> {
    access
        .check_cwd(config, cwd)
        .map_err(|message| Exception::throw_message(ctx, &message))
}

/// 把一个 `AgentTool` 暴露成 TS 的 AgentTool 对象（字段顺序同 `wrapToolDefinition`）。
///
/// `prompt` 是 TS `createBashTool` 的 `Object.assign(tool, {promptSnippet, promptGuidelines})`。
///
/// `prepareArguments` 是包装函数：参数先转成 JSON、调用 Rust 回调，再把回调改写后的值（或
/// 原值）转回 JS；对象身份与 TS 不同（见该闭包内的注释）。`signal` 会放进 payload，但当前
/// 执行器不把它传给工具实现。
fn agent_tool_to_js<'js>(
    ctx: &Ctx<'js>,
    tool: AgentTool,
    prompt: Option<(Option<String>, Option<Vec<String>>)>,
    access: NativeToolAccess,
    cwd: String,
) -> EngineResult<Value<'js>> {
    let tool = Arc::new(tool);
    let entry = RegisteredNativeTool {
        tool: Arc::clone(&tool),
        access,
        cwd,
        nested_scope: crate::runner::current_nested_tool_scope(),
        cwd_override: crate::runner::current_cwd_override(),
    };
    let object = Object::new(ctx.clone())?;
    object.set("name", tool.name.clone())?;
    object.set("label", tool.label.clone())?;
    object.set("description", tool.description.clone())?;
    object.set("parameters", json_to_js(ctx, &tool.parameters)?)?;
    set_opt_json(ctx, &object, "outputSchema", tool.output_schema.as_ref())?;
    let constrained = tool
        .constrained_sampling
        .as_ref()
        .and_then(|value| serde_json::to_value(value).ok());
    set_opt_json(ctx, &object, "constrainedSampling", constrained.as_ref())?;
    match tool.prepare_arguments.clone() {
        Some(prepare) => {
            object.set(
                "prepareArguments",
                Function::new(
                    ctx.clone(),
                    move |ctx: Ctx<'js>, arguments: Value<'js>| -> EngineResult<Value<'js>> {
                        let mut json = js_to_json(&ctx, &arguments)?;
                        match prepare(&mut json) {
                            Some(prepared) => json_to_js(&ctx, &prepared),
                            // TS 的闭包通常原地改写并返回同一个对象；Rust 的值语义把改写后的
                            // 副本返回给 JS（内容一致，只有对象身份不同）。
                            None => json_to_js(&ctx, &json),
                        }
                    },
                )?,
            )?;
        }
        None => object.set("prepareArguments", Value::new_undefined(ctx.clone()))?,
    }
    let execution_mode = tool
        .execution_mode
        .as_ref()
        .and_then(|value| serde_json::to_value(value).ok());
    set_opt_json(ctx, &object, "executionMode", execution_mode.as_ref())?;

    let execute = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>,
              tool_call_id: String,
              params: Value<'js>,
              signal: Opt<Value<'js>>,
              on_update: Opt<Function<'js>>|
              -> EngineResult<Value<'js>> {
            let payload = Object::new(ctx.clone())?;
            payload.set("tool", Class::instance(ctx.clone(), entry.clone())?)?;
            payload.set("toolCallId", tool_call_id)?;
            payload.set("params", params)?;
            if let Some(signal) = signal.0
                && !signal.is_undefined()
            {
                payload.set("signal", signal)?;
            }
            if let Some(on_update) = on_update.0
                && !on_update.is_undefined()
            {
                payload.set("onUpdate", on_update)?;
            }
            let kiana: Object = ctx.globals().get("__kiana")?;
            let promise: Function = kiana.get("promise")?;
            promise.call((
                rquickjs::function::This(kiana.clone()),
                TOOL_EXECUTE_KIND,
                payload,
            ))
        },
    )?;
    object.set("execute", execute)?;
    if let Some((snippet, guidelines)) = prompt {
        set_opt_json(
            ctx,
            &object,
            "promptSnippet",
            snippet
                .as_ref()
                .map(|value| serde_json::Value::String(value.clone()))
                .as_ref(),
        )?;
        let guidelines = guidelines
            .as_ref()
            .and_then(|lines| serde_json::to_value(lines).ok());
        set_opt_json(ctx, &object, "promptGuidelines", guidelines.as_ref())?;
    }

    Ok(object.into_value())
}

/// 把一个 `ToolDefinition` 暴露成 TS 的 ToolDefinition 对象（AgentTool 字段 + prompt 元数据）。
///
/// 渲染器（`renderCall`/`renderResult`）是 Rust 回调，TS 扩展无法调用，写成 `undefined`。
/// prompt 元数据在 `wrap_tool_definition` 消耗 `definition` 之前克隆出来，随后交给
/// [`agent_tool_to_js`] 附加。
fn tool_definition_to_js<'js>(
    ctx: &Ctx<'js>,
    definition: kiana_ext_api::tool_types::ToolDefinition,
    access: NativeToolAccess,
    cwd: String,
) -> EngineResult<Value<'js>> {
    let prompt = (
        definition.prompt_snippet.clone(),
        definition.prompt_guidelines.clone(),
    );
    let tool = kiana_tools::definition::wrap_tool_definition(definition, None);
    let value = agent_tool_to_js(ctx, tool, Some(prompt), access, cwd)?;
    let object = value
        .clone()
        .into_object()
        .ok_or_else(|| Exception::throw_message(ctx, "tool definition is not an object"))?;
    object.set("renderCall", Value::new_undefined(ctx.clone()))?;
    object.set("renderResult", Value::new_undefined(ctx.clone()))?;
    Ok(value)
}

/// `kiana.codex.tool-execute` 的宿主处理器：JS 的 `tool.execute(...)` 经 `__kiana.promise`
/// 回调到这里。
///
/// payload：`{tool, toolCallId, params, signal?, onUpdate?}`。无效的工具句柄直接 reject；`params` 转 JSON 失败时错误返回，
/// 宿主协议会把它变成对 `__kiana.promise` 调用方的同步异常。成功时在 `spawn_local` 里执行
/// `AgentTool::execute`，完成时 resolve 结果的 JSON，失败时 reject `{name, message}`
/// （`name` 缺省为 `"Error"`）。
///
/// `onUpdate` 的处理分两段：`HostCallback` 是 `!Send`，而 `AgentToolUpdateCallback` 要求
/// `Send + Sync`，所以先建一条 tokio 通道，由同线程的转发任务把每条更新 `invoke` 回 JS。每次
/// 更新单独序列化为 JSON；序列化失败退化为 `null`。
///
/// 注意：payload 里的 `signal` 没有被读取，传给 `execute` 的取消令牌固定是 `None`。
pub(super) fn start_tool_execute(
    call: HostCall<'_>,
    config: &Arc<JsHostConfig>,
) -> EngineResult<()> {
    let ctx = call.ctx();
    let payload = call.payload();
    let Some(payload) = payload.as_object() else {
        call.completion_sender()
            .reject_message(call.id(), "kiana: invalid tool execute payload");
        return Ok(());
    };
    let Ok(entry) = payload.get::<_, Class<RegisteredNativeTool>>("tool") else {
        let _ = ctx.catch();
        call.completion_sender()
            .reject_message(call.id(), "kiana: invalid native tool handle");
        return Ok(());
    };
    let entry = entry.borrow().clone();
    let tool_call_id = payload.get::<_, String>("toolCallId").unwrap_or_default();
    let mut params = match payload.get::<_, Value>("params") {
        Ok(value) if !value.is_undefined() => js_to_json(ctx, &value)?,
        _ => serde_json::Value::Null,
    };
    let nested_scope = crate::runner::current_nested_tool_scope().or(entry.nested_scope);
    let cwd_override = crate::runner::current_cwd_override().or(entry.cwd_override);
    let effective_cwd = if nested_scope.is_some() {
        cwd_override
            .as_deref()
            .and_then(Path::to_str)
            .unwrap_or(&entry.cwd)
    } else {
        &entry.cwd
    };
    let tool = entry.tool;
    let cwd = checked_tool_cwd(ctx, config, entry.access, effective_cwd)?;
    check_tool_target(ctx, config, entry.access, &cwd, &tool.name, &mut params)?;
    let permission = if nested_scope.is_some() {
        None
    } else {
        let permission = crate::runner::check_tool_permission(
            call.tool_permission_check.as_ref(),
            &tool.name,
            &params,
            Some(PathBuf::from(&cwd)),
        );
        if permission.is_none() {
            call.completion_sender().reject_message(
                call.id(),
                "permission context unavailable: tools cannot execute outside an active session",
            );
            return Ok(());
        }
        permission
    };
    let update = tool_update_callback(&call, payload)?;
    let sender = call.completion_sender();
    let promise_id = call.id();
    // 子代理作用域：`create*Tool()` 造出的工具实例绕过子代理工具池，直接执行会让
    // `disallowedTools` 失效。作用域存在时按工具名交给发起者的 dispatcher（同一套
    // tools/disallowedTools 与权限上下文）；不存在时保持原宿主行为。
    let scope_for_run = nested_scope.clone();
    tokio::task::spawn_local(async move {
        let run = async move {
            if let Some(check) = permission
                && let Some(reason) = check.await
            {
                sender.reject_message(promise_id, reason);
                return;
            }
            let result = if let Some(scope) = scope_for_run {
                scope
                    .dispatcher
                    .execute(&tool_call_id, &tool.name, params, None, update)
                    .await
            } else {
                tool.execute
                    .execute(&tool_call_id, params, None, update)
                    .await
            };
            match result {
                Ok(result) => {
                    let json = serde_json::to_value(&result).unwrap_or(serde_json::Value::Null);
                    sender.resolve(promise_id, HostValue::Json(json));
                }
                Err(error) => {
                    sender.reject(
                        promise_id,
                        HostValue::Error {
                            name: error.name.unwrap_or_else(|| "Error".to_owned()),
                            message: error.message,
                        },
                    );
                }
            }
        };
        let run = crate::runner::with_optional_nested_tool_scope(nested_scope, run);
        match cwd_override {
            Some(cwd) => crate::runner::with_cwd_override(cwd, run).await,
            None => run.await,
        }
    });
    Ok(())
}
fn check_tool_target(
    ctx: &Ctx<'_>,
    config: &Arc<JsHostConfig>,
    access: NativeToolAccess,
    cwd: &str,
    tool_name: &str,
    params: &mut JsonValue,
) -> EngineResult<()> {
    if let NativeToolAccess::Filesystem(mode) = access
        && !config.is_trusted_compatibility()
        && let Some(path) = params.get_mut("path")
        && let Some(path_text) = path.as_str()
    {
        let resolved = if tool_name == "read" {
            kiana_tools::path_utils::resolve_read_path(path_text, cwd)
        } else {
            kiana_tools::path_utils::resolve_to_cwd(path_text, cwd)
        };
        let resolved = resolved
            .to_str()
            .ok_or_else(|| Exception::throw_type(ctx, "resolved tool path is not Unicode"))?;
        let checked = FsAccess::for_tools(config, Some(PathBuf::from(cwd)))
            .checked_path_text(resolved, mode, true)
            .map_err(|error| Exception::throw_message(ctx, &error.to_string()))?;
        *path = serde_json::Value::String(checked);
    }
    Ok(())
}

fn tool_update_callback<'js>(
    call: &HostCall<'js>,
    payload: &Object<'js>,
) -> EngineResult<Option<AgentToolUpdateCallback>> {
    let Some(on_update) = payload.get::<_, Option<Function>>("onUpdate")? else {
        return Ok(None);
    };
    let callback = call.completion_sender().capture(on_update);
    // AgentTool requires a Send + Sync callback. Forward updates on the JS thread through a
    // bounded queue; when the JS thread falls behind, new partial updates are dropped.
    let (sender, mut receiver) = tokio::sync::mpsc::channel::<JsonValue>(32);
    tokio::task::spawn_local(async move {
        while let Some(json) = receiver.recv().await {
            callback.invoke(vec![HostValue::Json(json)]);
        }
    });
    Ok(Some(Arc::new(move |result: AgentToolResult<JsonValue>| {
        let json = serde_json::to_value(&result).unwrap_or(serde_json::Value::Null);
        let _ = sender.try_send(json);
    })))
}
