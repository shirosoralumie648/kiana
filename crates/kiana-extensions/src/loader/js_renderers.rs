use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use kiana_agent_core::AgentToolResult;
use kiana_ai::types::JsonValue;
use kiana_ext_api::tool_types::ToolRendererResolver;
use kiana_ext_api::types::{EntryRenderer, MessageRenderer};
use rquickjs::{Ctx, Exception, Function, Object, Value};

use crate::engine::EngineResult;

use super::bridges::{COMPONENT_BRIDGE, THEME_BRIDGE};
use super::js_callbacks::JsCallback;
use super::js_values::{js_error_from_ctx, json_value, value_to_json};
use super::loader_messages::lock;

/// JS 渲染器的通用调用：同步执行，非 null 值交给 [`ComponentBridge`](super::bridges::ComponentBridge)。
fn call_component_bridge<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> Option<Box<dyn kiana_tui::tui::Component>> {
    COMPONENT_BRIDGE.with(|bridge| {
        let bridge = bridge.borrow().clone()?;
        match bridge(ctx, value) {
            Ok(component) => Some(component),
            Err(_) => {
                let _ = ctx.catch();
                None
            }
        }
    })
}

/// 主题的 JS 物化（未安装 [`ThemeBridge`](super::bridges::ThemeBridge) 时为 `undefined`）。
fn theme_value<'js>(
    ctx: &Ctx<'js>,
    theme: &kiana_tui::theme::theme::Theme,
) -> EngineResult<Value<'js>> {
    let bridge = THEME_BRIDGE.with(|slot| slot.borrow().clone());
    match bridge {
        Some(bridge) => bridge(ctx, theme),
        None => Ok(Value::new_undefined(ctx.clone())),
    }
}

/// `ToolRenderContext` → JS 对象（字段名/顺序为当前稳定契约，改动需同步测试）。
fn tool_render_context_value<'js>(
    ctx: &Ctx<'js>,
    context: &kiana_ext_api::tool_types::ToolRenderContext,
) -> EngineResult<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set("args", json_value(ctx, &context.args)?)?;
    object.set("toolCallId", context.tool_call_id.clone())?;
    let invalidate = Arc::clone(&context.invalidate);
    object.set(
        "invalidate",
        Function::new(ctx.clone(), move || invalidate())?,
    )?;
    // TS `context.lastComponent`：Rust 组件无法反向物化成 JS，按 `undefined` 给出。
    object.set("lastComponent", Value::new_undefined(ctx.clone()))?;
    object.set("state", json_value(ctx, &lock(&context.state).clone())?)?;
    object.set("cwd", context.cwd.to_string_lossy().into_owned())?;
    object.set("executionStarted", context.execution_started)?;
    object.set("argsComplete", context.args_complete)?;
    object.set("isPartial", context.is_partial)?;
    object.set("expanded", context.expanded)?;
    object.set("showImages", context.show_images)?;
    object.set("isError", context.is_error)?;
    match context.duration_ms {
        Some(duration) => object.set("durationMs", duration)?,
        None => object.set("durationMs", Value::new_undefined(ctx.clone()))?,
    }
    object.set("outputPad", context.output_pad)?;
    Ok(object)
}

/// 渲染器可能就地修改 `context.state`（TS 的 `TState` 共享对象）；调用后写回。
fn store_render_state<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    context: &kiana_ext_api::tool_types::ToolRenderContext,
) {
    if let Ok(value) = object.get::<_, Value<'js>>("state")
        && let Ok(json) = value_to_json(ctx, value)
    {
        *lock(&context.state) = json;
    }
}

/// 调一个渲染器函数并物化组件（用调用方提供的 `Ctx`）。
fn render_component_with<'js>(
    ctx: &Ctx<'js>,
    function: &Function<'js>,
    args: rquickjs::function::Args<'js>,
) -> Option<Box<dyn kiana_tui::tui::Component>> {
    match function.call_arg::<Value<'js>>(args) {
        Ok(value) => {
            if value.is_null() || value.is_undefined() {
                return None;
            }
            call_component_bridge(ctx, value)
        }
        Err(_) => {
            let _ = ctx.catch();
            None
        }
    }
}

/// JS `renderCall(args, theme, context)` → 组件。
pub(super) fn js_render_call<'js>(
    ctx: &Ctx<'js>,
    function: Function<'js>,
) -> kiana_ext_api::tool_types::RenderCallFn {
    let callback = JsCallback::new(ctx, function);
    let renderer: kiana_ext_api::tool_types::RenderCallFn = Arc::new(
        move |args: &JsonValue,
              theme: &kiana_tui::theme::theme::Theme,
              context: &kiana_ext_api::tool_types::ToolRenderContext| {
            callback
                .with_call(|ctx, function| {
                    let theme = theme_value(ctx, theme).map_err(|_| js_error_from_ctx(ctx))?;
                    let render_context = tool_render_context_value(ctx, context)
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    let mut collected = rquickjs::function::Args::new_unsized(ctx.clone());
                    collected
                        .push_arg(json_value(ctx, args).map_err(|_| js_error_from_ctx(ctx))?)
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    collected
                        .push_arg(theme)
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    collected
                        .push_arg(render_context.clone())
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    let component = render_component_with(ctx, &function, collected);
                    store_render_state(ctx, &render_context, context);
                    Ok(component)
                })
                .ok()
                .flatten()
                .unwrap_or_else(|| Box::new(NullComponent))
        },
    );
    register_renderer(&renderer, callback);
    renderer
}

/// JS `renderResult(result, options, theme, context)` → 组件。
pub(super) fn js_render_result<'js>(
    ctx: &Ctx<'js>,
    function: Function<'js>,
) -> kiana_ext_api::tool_types::RenderResultFn {
    let callback = JsCallback::new(ctx, function);
    let renderer: kiana_ext_api::tool_types::RenderResultFn = Arc::new(
        move |result: &AgentToolResult<JsonValue>,
              options: &kiana_ext_api::tool_types::ToolRenderResultOptions,
              theme: &kiana_tui::theme::theme::Theme,
              context: &kiana_ext_api::tool_types::ToolRenderContext| {
            callback
                .with_call(|ctx, function| {
                    let theme = theme_value(ctx, theme).map_err(|_| js_error_from_ctx(ctx))?;
                    let render_context = tool_render_context_value(ctx, context)
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    let result_json = serde_json::to_value(result).unwrap_or(JsonValue::Null);
                    let options_json = serde_json::to_value(options).unwrap_or(JsonValue::Null);
                    let mut collected = rquickjs::function::Args::new_unsized(ctx.clone());
                    for value in [
                        json_value(ctx, &result_json),
                        json_value(ctx, &options_json),
                    ] {
                        collected
                            .push_arg(value.map_err(|_| js_error_from_ctx(ctx))?)
                            .map_err(|_| js_error_from_ctx(ctx))?;
                    }
                    collected
                        .push_arg(theme)
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    collected
                        .push_arg(render_context.clone())
                        .map_err(|_| js_error_from_ctx(ctx))?;
                    let component = render_component_with(ctx, &function, collected);
                    store_render_state(ctx, &render_context, context);
                    Ok(component)
                })
                .ok()
                .flatten()
                .unwrap_or_else(|| Box::new(NullComponent))
        },
    );
    register_renderer(&renderer, callback);
    renderer
}

thread_local! {
    /// JS 定义的渲染器闭包地址 → 原始 JS 函数。
    ///
    /// `ToolRendererResolver` 的 `next()` 需要把 Rust 的 `ToolRenderers` 还原成 JS 对象；
    /// 对 JS 注册的渲染器可以恢复原函数（引用身份一致）。Rust 内置渲染器没有 JS 函数，
    /// 在 `next()` 结果里按 `undefined` 给出（已记录的桥接缺口：需要 ui 单元的反向组件桥）。
    pub(super) static RENDERER_REGISTRY: RefCell<HashMap<usize, JsCallback>> = RefCell::new(HashMap::new());
}

pub(super) fn release_generation_renderers(owner: usize) {
    let removed = RENDERER_REGISTRY
        .try_with(|registry| {
            registry
                .borrow_mut()
                .extract_if(|_, callback| callback.owner == owner)
                .map(|(_, callback)| callback)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for callback in removed {
        callback.release();
    }
}

/// 泛型注册（两种渲染器闭包类型不同，指针都取数据地址）。
fn register_renderer<T: ?Sized>(renderer: &Arc<T>, callback: JsCallback) {
    RENDERER_REGISTRY.with(|registry| {
        registry
            .borrow_mut()
            .insert(Arc::as_ptr(renderer) as *const () as usize, callback);
    });
}

/// 渲染器闭包 → 当前 `Ctx` 里的 JS 函数（非 JS 注册的渲染器返回 `None`）。
fn renderer_js_function<'js>(ctx: &Ctx<'js>, key: usize) -> Option<Function<'js>> {
    let callback = RENDERER_REGISTRY.with(|registry| registry.borrow().get(&key).copied())?;
    callback.with_function(ctx, |_ctx, function| function).ok()
}

/// `ToolRenderers` → JS 值（resolver 的 `next()`）。
fn tool_renderers_value<'js>(
    ctx: &Ctx<'js>,
    renderers: &kiana_ext_api::tool_types::ToolRenderers,
) -> EngineResult<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    match &renderers.render_shell {
        Some(shell) => object.set(
            "renderShell",
            json_value(ctx, &serde_json::to_value(shell).unwrap_or(JsonValue::Null))?,
        )?,
        None => object.set("renderShell", Value::new_undefined(ctx.clone()))?,
    }
    match &renderers.render_call {
        Some(render_call) => {
            let key = Arc::as_ptr(render_call) as *const () as usize;
            match renderer_js_function(ctx, key) {
                Some(function) => object.set("renderCall", function)?,
                None => object.set("renderCall", Value::new_undefined(ctx.clone()))?,
            }
        }
        None => object.set("renderCall", Value::new_undefined(ctx.clone()))?,
    }
    match &renderers.render_result {
        Some(render_result) => {
            let key = Arc::as_ptr(render_result) as *const () as usize;
            match renderer_js_function(ctx, key) {
                Some(function) => object.set("renderResult", function)?,
                None => object.set("renderResult", Value::new_undefined(ctx.clone()))?,
            }
        }
        None => object.set("renderResult", Value::new_undefined(ctx.clone()))?,
    }
    Ok(object.into_value())
}

/// 无组件桥时的占位组件（空渲染）。渲染器桥接缺口在报告里单列。
struct NullComponent;

impl kiana_tui::tui::Component for NullComponent {
    fn render(&mut self, _width: usize) -> Vec<String> {
        Vec::new()
    }

    fn handles_input(&self) -> bool {
        false
    }
}

/// 渲染器调用 `f(value, options, theme)`，第三参是真实主题对象。
fn call_renderer_with_theme(
    callback: &JsCallback,
    value_json: JsonValue,
    options_json: JsonValue,
    theme: &kiana_tui::theme::theme::Theme,
) -> Option<Box<dyn kiana_tui::tui::Component>> {
    callback
        .with_call(|ctx, function| {
            let mut args = rquickjs::function::Args::new_unsized(ctx.clone());
            args.push_arg(json_value(ctx, &value_json).map_err(|_| js_error_from_ctx(ctx))?)
                .map_err(|_| js_error_from_ctx(ctx))?;
            args.push_arg(json_value(ctx, &options_json).map_err(|_| js_error_from_ctx(ctx))?)
                .map_err(|_| js_error_from_ctx(ctx))?;
            args.push_arg(theme_value(ctx, theme).map_err(|_| js_error_from_ctx(ctx))?)
                .map_err(|_| js_error_from_ctx(ctx))?;
            Ok(render_component_with(ctx, &function, args))
        })
        .ok()
        .flatten()
}

/// JS 消息渲染器适配器。
pub(super) fn js_message_renderer<'js>(ctx: &Ctx<'js>, function: Function<'js>) -> MessageRenderer {
    let callback = JsCallback::new(ctx, function);
    Arc::new(
        move |message: &kiana_session_core::messages::CustomMessage,
              options: &kiana_ext_api::types::MessageRenderOptions,
              theme: &kiana_tui::theme::theme::Theme| {
            let message_json = serde_json::to_value(message).unwrap_or(JsonValue::Null);
            let options_json = serde_json::to_value(options).unwrap_or(JsonValue::Null);
            call_renderer_with_theme(&callback, message_json, options_json, theme)
        },
    )
}

/// JS 条目渲染器适配器。
pub(super) fn js_entry_renderer<'js>(ctx: &Ctx<'js>, function: Function<'js>) -> EntryRenderer {
    let callback = JsCallback::new(ctx, function);
    Arc::new(
        move |entry: &kiana_session_core::session_manager::CustomEntry,
              options: &kiana_ext_api::types::EntryRenderOptions,
              theme: &kiana_tui::theme::theme::Theme| {
            let entry_json = serde_json::to_value(entry).unwrap_or(JsonValue::Null);
            let options_json = serde_json::to_value(options).unwrap_or(JsonValue::Null);
            call_renderer_with_theme(&callback, entry_json, options_json, theme)
        },
    )
}

/// JS 工具渲染器 resolver 适配器。
/// resolver 的 `next()` JS 函数（自有续延：JS 可以把函数保存到解析调用返回之后）。
fn next_renderers_function<'js>(
    ctx: &Ctx<'js>,
    next: Rc<crate::runner::renderers::NextContinuation>,
) -> EngineResult<Function<'js>> {
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>| -> EngineResult<Value<'js>> {
            // 该函数可能在 JS 事务里被调用（保存下来的 `next()`）：登记当前 `Ctx`，让解析器
            // 桥的 JS 回调同步重入，而不是再借一次 runtime。
            crate::ui::adapter::with_active_ctx(ctx.clone(), || match next.call() {
                Some(renderers) => tool_renderers_value(&ctx, &renderers),
                None => Ok(Value::new_undefined(ctx.clone())),
            })
        },
    )
}

/// 把「resolver 调用帧仍存活」标志在 drop（含 panic 展开）时置为 false。
struct AliveFlag(Rc<Cell<bool>>);

impl Drop for AliveFlag {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// 直接调用 resolver（不经 [`crate::runner::renderers::resolve_tool_renderers`]）时的
/// `next()` 兜底：借用只在本次 resolver 调用内有效，调用结束后再调用 `next()` 抛出
/// 可捕获的 JS 错误（而不是解引用已失效的栈帧）。
fn borrowed_next_renderers_function<'js>(
    ctx: &Ctx<'js>,
    next: &kiana_ext_api::tool_types::NextToolRenderersFn,
    alive: Rc<Cell<bool>>,
) -> EngineResult<Function<'js>> {
    let pointer = next as *const kiana_ext_api::tool_types::NextToolRenderersFn;
    Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>| -> EngineResult<Value<'js>> {
            if !alive.get() {
                return Err(Exception::throw_message(
                    &ctx,
                    "next() called after the tool renderer resolver returned",
                ));
            }
            // SAFETY: `alive` 只在 resolver 调用返回前置为 false，且 JS 引擎是单线程的；检查与
            // 调用之间不存在跨线程失效。调用发生在借用仍有效的窗口内。
            let next = unsafe { &*pointer };
            crate::ui::adapter::with_active_ctx(ctx.clone(), || match next() {
                Some(renderers) => tool_renderers_value(&ctx, &renderers),
                None => Ok(Value::new_undefined(ctx.clone())),
            })
        },
    )
}

pub(super) fn js_tool_renderer_resolver<'js>(
    ctx: &Ctx<'js>,
    function: Function<'js>,
) -> ToolRendererResolver {
    let callback = JsCallback::new(ctx, function);
    Arc::new(
        move |tool_name: &str, next: &kiana_ext_api::tool_types::NextToolRenderersFn| {
            let tool_name = JsonValue::String(tool_name.to_string());
            // `resolve_tool_renderers` 在调用 resolver 前把自有续延压栈；取到它就能让 JS
            // 函数在调用返回后仍然安全可调用（TS 的闭包语义）。
            let continuation = crate::runner::renderers::continuation_for(next);
            let alive = Rc::new(Cell::new(true));
            // resolver 借用的 `next` 随本函数返回失效（panic 也不例外）。
            let _alive_guard = AliveFlag(Rc::clone(&alive));
            let result = callback.with_call(|ctx, function| {
                let mut args = rquickjs::function::Args::new_unsized(ctx.clone());
                args.push_arg(json_value(ctx, &tool_name).map_err(|_| js_error_from_ctx(ctx))?)
                    .map_err(|_| js_error_from_ctx(ctx))?;
                let next_fn = match &continuation {
                    Some(continuation) => next_renderers_function(ctx, Rc::clone(continuation))?,
                    None => borrowed_next_renderers_function(ctx, next, Rc::clone(&alive))?,
                };
                args.push_arg(next_fn).map_err(|_| js_error_from_ctx(ctx))?;
                let value = function
                    .call_arg::<Value<'_>>(args)
                    .map_err(|_| js_error_from_ctx(ctx))?;
                if value.is_null() || value.is_undefined() {
                    return Ok(None);
                }
                let object = value
                    .as_object()
                    .cloned()
                    .ok_or_else(|| js_error_from_ctx(ctx))?;
                let render_shell = object
                    .get::<_, Option<String>>("renderShell")
                    .ok()
                    .flatten()
                    .and_then(|shell| serde_json::from_value(JsonValue::String(shell)).ok());
                let render_call = object
                    .get::<_, Option<Function<'_>>>("renderCall")
                    .ok()
                    .flatten()
                    .map(|function| js_render_call(ctx, function));
                let render_result = object
                    .get::<_, Option<Function<'_>>>("renderResult")
                    .ok()
                    .flatten()
                    .map(|function| js_render_result(ctx, function));
                Ok(Some(kiana_ext_api::tool_types::ToolRenderers {
                    render_shell,
                    render_call,
                    render_result,
                }))
            });
            match result {
                Ok(renderers) => renderers,
                Err(error) => {
                    tracing::warn!(%error, "Extension tool renderer resolver failed");
                    match continuation {
                        Some(continuation) => continuation.fallback(),
                        None => next(),
                    }
                }
            }
        },
    )
}
