use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak as RcWeak};
use std::sync::Arc;

use kiana_ai::types::JsonValue;
use kiana_ext_api::types::{
    ExtensionCommandContextApi, ExtensionContextApi, ExtensionToolContextApi,
};
use rquickjs::{Ctx, Exception, Function, Persistent, Promise, Value};

use crate::engine::{EngineResult, JsEngine};

use super::bridges::{COMMAND_CONTEXT_BRIDGE, CONTEXT_BRIDGE, TOOL_CONTEXT_BRIDGE};
use super::js_promises::{await_js_promise, await_js_promise_value};
use super::js_values::{js_error_from_ctx, json_value, value_to_json};

thread_local! {
    /// 当前线程登记的引擎（按安装顺序，末尾是当前引擎）。`Rc` 保证引擎地址稳定；
    /// 本 crate 必须跑在单线程 `LocalSet` 上（`docs/wiki/reference/ARCHITECTURE.md` §4.2）。
    ///
    /// 登记用 `Weak`：强引用只由装配方（`Generation`/`ExtensionHost`）持有，登记本身不
    /// 延长 JS 堆的生命周期。已销毁的登记由 [`current_engine`] 惰性剔除，因此同一线程上
    /// 同时存在多个宿主时，销毁后安装的那个会自然回落到前一个仍存活的引擎（TS 的 loader
    /// 之间没有进程级引擎，见 `packages/coding-agent/src/core/extensions/loader.ts`）。
    static CURRENT_ENGINES: RefCell<Vec<RcWeak<JsEngine>>> = const { RefCell::new(Vec::new()) };
    /// 回调 id 序号。
    static NEXT_JS_CALLBACK_ID: Cell<u64> = const { Cell::new(1) };
    /// 当前线程上活跃的派发表数量（`run_dispatch` 进入/离开时增减）。
    static DISPATCH_DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// 进入一次事件派发（`runner::dispatch::run_dispatch` 调用）。
///
/// 派发期间的退订把 JS 回调保留在所属引擎中，本次派发仍可调用；最后一层派发
/// 结束时统一释放。
pub(crate) fn begin_dispatch() {
    DISPATCH_DEPTH.with(|depth| depth.set(depth.get() + 1));
}

/// 离开一次事件派发；最外层结束时释放保留的 JS 回调。
pub(crate) fn end_dispatch() {
    DISPATCH_DEPTH.with(|depth| {
        let next = depth.get().saturating_sub(1);
        depth.set(next);
        if next == 0 {
            let _ = CURRENT_ENGINES.try_with(|engines| {
                let active: Vec<_> = engines
                    .borrow()
                    .iter()
                    .filter_map(RcWeak::upgrade)
                    .collect();
                for engine in active {
                    engine.clear_retained_callbacks();
                }
            });
        }
    });
}

fn next_js_callback_id() -> u64 {
    NEXT_JS_CALLBACK_ID.with(|cell| {
        let id = cell.get();
        cell.set(id.wrapping_add(1));
        id
    })
}

/// 一个 JS 回调的句柄：只有 id，因此 `Send + Sync`。
#[derive(Clone, Copy)]
pub(crate) struct JsCallback {
    pub(super) owner: usize,
    pub(super) id: u64,
}

impl std::fmt::Debug for JsCallback {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_tuple("JsCallback").field(&self.id).finish()
    }
}

/// `fn.bind(receiver)`：把一个 JS 函数固定到某个 `this`（TS 的方法调用语义）。
fn bind_function<'js>(
    ctx: &Ctx<'js>,
    function: Function<'js>,
    receiver: Value<'js>,
) -> EngineResult<Function<'js>> {
    let bind: Function<'js> = ctx.eval("(fn, receiver) => fn.bind(receiver)")?;
    bind.call((function, receiver))
}

impl JsCallback {
    /// 把 JS 函数寄存到**引擎**的持久槽（`JsEngine::put_persistent`；引擎 `Drop` 时统一
    /// 清理，`Persistent` 因此不会活过 runtime）。
    pub(super) fn new<'js>(ctx: &Ctx<'js>, function: Function<'js>) -> Self {
        let engine = engine_for_context(ctx.as_raw().as_ptr() as usize)
            .expect("JsEngine must be installed before registering callbacks");
        let id = next_js_callback_id();
        engine.put_persistent(callback_key(id), Persistent::save(ctx, function));
        Self {
            id,
            owner: ctx.as_raw().as_ptr() as usize,
        }
    }

    /// 以 `receiver` 为 `this` 寄存 JS 函数（TS 的方法调用语义）。
    ///
    /// TS 的这几个回调是**对象方法**：`command.handler(args, ctx)`
    /// （`agent-session.ts:2193`）、`definition.execute(...)`
    /// （`tools/tool-definition-wrapper.ts:22`）、`model.route(request, …)`
    /// （`extensions/loader.ts:509`）。Rust 适配器原先用 `Function::call_arg`（`this` 为
    /// `undefined`），实现里读 `this` 的扩展会抛 TypeError。这里用
    /// `Function.prototype.bind` 把函数绑定到物化后的对象，所有既有调用路径无需改动。
    /// 绑定失败时退回未绑定函数（与 TS 注册时不校验方法实现的宽松行为一致）。
    pub(super) fn new_with_this<'js>(
        ctx: &Ctx<'js>,
        function: Function<'js>,
        receiver: Value<'js>,
    ) -> Self {
        let bound = bind_function(ctx, function.clone(), receiver).unwrap_or_else(|_| {
            let _ = ctx.catch();
            function
        });
        Self::new(ctx, bound)
    }

    /// 在 `with_js` 事务内取出函数、调用 `f`、再把 `Persistent` 放回引擎槽。
    pub(super) fn with_function<'js, R>(
        &self,
        ctx: &Ctx<'js>,
        f: impl FnOnce(&Ctx<'js>, Function<'js>) -> R,
    ) -> Result<R, JsCallbackError> {
        let engine = engine_for_context(self.owner).ok_or_else(engine_missing_error)?;
        if self.owner != ctx.as_raw().as_ptr() as usize || self.owner != engine.context_id() {
            return Err(engine_missing_error());
        }
        let key = callback_key(self.id);
        // 引擎槽里的原件优先；派发期间被退订的回调仍保留在所属引擎
        // （本次派发仍要调用它，见 `remove_js_handler`）。
        let (persistent, retained): (Persistent<Function<'static>>, bool) =
            match engine.take_persistent::<Function<'static>>(&key) {
                Some(persistent) => (persistent, false),
                None => match engine.retained_callback(self.id) {
                    Some(persistent) => (persistent, true),
                    None => {
                        return Err(JsCallbackError {
                            name: "Error".to_string(),
                            message: "Extension callback is no longer registered".to_string(),
                        });
                    }
                },
            };
        // `Persistent` 是 `Clone`：先把原件放回槽，再恢复副本调用，同一 handler 的重入
        // （handler 里再 emit 同一事件）仍然能取到函数（保留表里的副本不回收）。
        let clone = persistent.clone();
        if !retained {
            engine.put_persistent(key, persistent);
        }
        match clone.restore(ctx) {
            Ok(function) => Ok(f(ctx, function)),
            Err(error) => Err(JsCallbackError {
                name: "Error".to_string(),
                message: error.to_string(),
            }),
        }
    }

    /// 同步调用；返回值可能是 Promise（由调用方决定是否等待）。
    pub(super) fn call(&self, args: Vec<JsArg>) -> Result<JsCallResult, JsCallbackError> {
        let engine = engine_for_context(self.owner).ok_or_else(engine_missing_error)?;
        crate::ui::adapter::with_engine_js(&engine, |ctx| self.call_in_ctx(&ctx, args))
    }

    fn call_in_ctx<'js>(
        &self,
        ctx: &Ctx<'js>,
        args: Vec<JsArg>,
    ) -> Result<JsCallResult, JsCallbackError> {
        self.with_function(ctx, |ctx, function| {
            let collected = build_js_args(ctx, args)?;
            match function.call_arg::<Value<'js>>(collected) {
                Ok(value) => match value.as_promise().cloned() {
                    Some(promise) => Ok(JsCallResult::Pending(Persistent::save(ctx, promise))),
                    None => value_to_json(ctx, value)
                        .map(JsCallResult::Value)
                        .map_err(|_| js_error_from_ctx(ctx)),
                },
                Err(_) => Err(js_error_from_ctx(ctx)),
            }
        })?
    }

    /// 异步调用：Promise 会被驱动到 settle。
    pub(super) async fn call_async(&self, args: Vec<JsArg>) -> Result<JsonValue, JsCallbackError> {
        let engine = engine_for_context(self.owner).ok_or_else(engine_missing_error)?;
        match self.call(args)? {
            JsCallResult::Value(value) => Ok(value),
            JsCallResult::Pending(promise) => await_js_promise(&engine, promise).await,
        }
    }

    /// 同步调用一个事件 handler，并保留**原始 JS 值**（区分 `undefined`/`null`，保留函数）。
    fn call_raw(&self, args: Vec<JsArg>) -> Result<JsRawCall, JsCallbackError> {
        let engine = engine_for_context(self.owner).ok_or_else(engine_missing_error)?;
        engine.with_js_handler_deadline(|ctx| self.call_raw_in_ctx(&ctx, args))
    }

    fn call_raw_in_ctx<'js>(
        &self,
        ctx: &Ctx<'js>,
        args: Vec<JsArg>,
    ) -> Result<JsRawCall, JsCallbackError> {
        self.with_function(ctx, |ctx, function| {
            let collected = build_js_args(ctx, args)?;
            match function.call_arg::<Value<'js>>(collected) {
                Ok(value) => match value.as_promise().cloned() {
                    Some(promise) => Ok(JsRawCall::Pending(Persistent::save(ctx, promise))),
                    None => Ok(JsRawCall::Value(Persistent::save(ctx, value))),
                },
                Err(_) => Err(js_error_from_ctx(ctx)),
            }
        })?
    }

    /// 异步调用一个事件 handler 并返回原始值句柄（Promise 会被驱动到 settle）。
    pub(super) async fn call_handler_raw(
        &self,
        args: Vec<JsArg>,
    ) -> Result<Persistent<Value<'static>>, JsCallbackError> {
        let engine = engine_for_context(self.owner).ok_or_else(engine_missing_error)?;
        match self.call_raw(args)? {
            JsRawCall::Value(value) => Ok(value),
            JsRawCall::Pending(promise) => await_js_promise_value(&engine, promise).await,
        }
    }

    /// `Send` 版本的异步调用：把 JS 工作投给同线程的 `LocalSet`（`spawn_local`），外层
    /// future 只持有 `oneshot::Receiver`（`Send`）。
    ///
    /// `ToolDefinitionExecute` / `VirtualModelRouteFn` 的返回值要求 `Send`
    /// （`docs/wiki/reference/ARCHITECTURE.md` §4.2），而 `Persistent`/`JsEngine` 是 `!Send`；调用方必须在
    /// `kiana-extensions` 的单线程 `LocalSet` 上轮询（本 crate 的既定运行方式）。
    pub(super) async fn call_async_send(
        &self,
        args: Vec<JsArg>,
    ) -> Result<JsonValue, JsCallbackError> {
        let callback = *self;
        // task-local 不跨 `spawn_local` 传播。JS 回调（工具 / handler）内部可能调用
        // `ctx.executeTool`：派生点必须把子代理的 cwd 覆盖与嵌套工具作用域带进
        // 新任务，否则嵌套调用会退回父会话工具表（SEC-01 授权旁路）。
        let cwd = crate::runner::current_cwd_override();
        let nested_scope = crate::runner::current_nested_tool_scope();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        tokio::task::spawn_local(async move {
            let call = async move { callback.call_async(args).await };
            let call = crate::runner::with_optional_nested_tool_scope(nested_scope, call);
            let result = match cwd {
                Some(cwd) => crate::runner::with_cwd_override(cwd, call).await,
                None => call.await,
            };
            let _ = sender.send(result);
        });
        receiver.await.map_err(|_| engine_missing_error())?
    }

    /// 释放引擎持久槽里的函数（注册被移除 / 一次性回调完成后调用）。
    ///
    /// TS 依赖 GC；Rust 的 `Persistent` 必须显式移除，否则槽位活到引擎销毁（reload /
    /// unsubscribe 会持续增长）。
    pub(super) fn release(&self) {
        if let Some(engine) = engine_for_context(self.owner) {
            engine.remove_persistent(&callback_key(self.id));
            engine.remove_retained_callback(self.id);
        }
    }

    /// 退订只改变后续派发；本次派发的快照仍可调用该函数。
    pub(super) fn unsubscribe(&self) {
        let Some(engine) = engine_for_context(self.owner) else {
            return;
        };
        let key = callback_key(self.id);
        if DISPATCH_DEPTH.with(|depth| depth.get()) > 0 {
            if let Some(callback) = engine.take_persistent::<Function<'static>>(&key) {
                engine.retain_callback(self.id, callback);
            }
        } else {
            engine.remove_persistent(&key);
        }
    }

    /// 在 `with_js` 事务内把 `Ctx` 与恢复后的函数一起交给 `f`。
    ///
    /// 渲染器需要构造多个互相引用的 JS 值（args、theme、context）并在调用后读回
    /// `context.state`，因此不能只走 `build_js_args`。
    pub(super) fn with_call<R>(
        &self,
        f: impl for<'js> FnOnce(&Ctx<'js>, Function<'js>) -> Result<R, JsCallbackError>,
    ) -> Result<R, JsCallbackError> {
        let engine = engine_for_context(self.owner).ok_or_else(engine_missing_error)?;
        crate::ui::adapter::with_engine_js(&engine, |ctx| self.with_function(&ctx, f)?)
    }
}

pub(super) fn callback_key(id: u64) -> String {
    format!("loader.api.callback.{id}")
}

/// 基础 `ctx` 的 JS 物化（未安装桥时 `undefined`）。
pub(super) fn context_arg_value<'js>(
    ctx: &Ctx<'js>,
    context: Option<Arc<dyn ExtensionContextApi>>,
) -> EngineResult<Value<'js>> {
    let Some(context) = context else {
        return Ok(Value::new_undefined(ctx.clone()));
    };
    match CONTEXT_BRIDGE.with(|bridge| bridge.borrow().as_ref().map(|bridge| bridge(ctx, context)))
    {
        Some(Ok(value)) => Ok(value),
        Some(Err(_)) => Err(Exception::throw_message(
            ctx,
            "failed to materialize extension context",
        )),
        None => Ok(Value::new_undefined(ctx.clone())),
    }
}

/// 构造 JS 调用实参（`this` 为 `undefined`）。
pub(super) fn build_js_args<'js>(
    ctx: &Ctx<'js>,
    args: Vec<JsArg>,
) -> Result<rquickjs::function::Args<'js>, JsCallbackError> {
    let mut collected = rquickjs::function::Args::new_unsized(ctx.clone());
    for arg in args {
        let pushed = match arg {
            JsArg::Json(json) => json_value(ctx, &json).and_then(|value| collected.push_arg(value)),
            JsArg::Undefined => collected.push_arg(Value::new_undefined(ctx.clone())),
            JsArg::Context(context) => match context_arg_value(ctx, Some(context)) {
                Ok(value) => collected.push_arg(value),
                Err(_) => return Err(js_error_from_ctx(ctx)),
            },
            JsArg::ToolContext(context) => {
                // 专用桥优先；只安装了基础桥时退回基础视图（多出的成员会缺失，但基线
                // `ExtensionContext` 仍然可用）。
                let tool = TOOL_CONTEXT_BRIDGE.with(|bridge| {
                    bridge
                        .borrow()
                        .as_ref()
                        .map(|bridge| bridge(ctx, context.clone()))
                });
                match tool {
                    Some(Ok(value)) => collected.push_arg(value),
                    Some(Err(_)) => return Err(js_error_from_ctx(ctx)),
                    None => {
                        let base: Arc<dyn ExtensionContextApi> = context;
                        match CONTEXT_BRIDGE
                            .with(|bridge| bridge.borrow().as_ref().map(|bridge| bridge(ctx, base)))
                        {
                            Some(Ok(value)) => collected.push_arg(value),
                            Some(Err(_)) => return Err(js_error_from_ctx(ctx)),
                            None => collected.push_arg(Value::new_undefined(ctx.clone())),
                        }
                    }
                }
            }
            JsArg::CommandContext(context) => {
                let command = COMMAND_CONTEXT_BRIDGE.with(|bridge| {
                    bridge
                        .borrow()
                        .as_ref()
                        .map(|bridge| bridge(ctx, context.clone()))
                });
                match command {
                    Some(Ok(value)) => collected.push_arg(value),
                    Some(Err(_)) => return Err(js_error_from_ctx(ctx)),
                    None => {
                        let base: Arc<dyn ExtensionContextApi> = context;
                        match CONTEXT_BRIDGE
                            .with(|bridge| bridge.borrow().as_ref().map(|bridge| bridge(ctx, base)))
                        {
                            Some(Ok(value)) => collected.push_arg(value),
                            Some(Err(_)) => return Err(js_error_from_ctx(ctx)),
                            None => collected.push_arg(Value::new_undefined(ctx.clone())),
                        }
                    }
                }
            }
            JsArg::Build(build) => match build(ctx) {
                Ok(value) => collected.push_arg(value),
                Err(_) => return Err(js_error_from_ctx(ctx)),
            },
            JsArg::LiveValue(pointer) => {
                // SAFETY: 只由 `call_event_handler` 在一次 `kiana.events.emit` 的同步调用栈内
                // 注入；`LiveEventGuard` 保证该 `Value<'js>` 在本调用期间存活。
                let value: &Value<'js> = unsafe { &*(pointer as *const Value<'js>) };
                collected.push_arg(value.clone())
            }
        };
        pushed.map_err(|_| js_error_from_ctx(ctx))?;
    }
    Ok(collected)
}

pub(super) fn engine_missing_error() -> JsCallbackError {
    JsCallbackError {
        name: "Error".to_string(),
        message: "Extension runtime engine is not installed".to_string(),
    }
}

/// 一次 JS 调用的结果：已完成的值，或待 settle 的 Promise。
pub(super) enum JsCallResult {
    Value(JsonValue),
    Pending(Persistent<Promise<'static>>),
}

/// 保留原始 JS 值的一次调用结果（`undefined` 与 `null` 可区分，函数不丢失）。
enum JsRawCall {
    Value(Persistent<Value<'static>>),
    Pending(Persistent<Promise<'static>>),
}

/// JS 调用的错误（`Error.message` / 非 Error 值的 `String(value)`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsCallbackError {
    /// `error.name`（非 Error 值为 `"Error"`）。
    pub name: String,
    /// `error.message`（非 Error 值为 `String(value)`）。
    pub message: String,
}

impl std::fmt::Display for JsCallbackError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for JsCallbackError {}

/// TS 注册了非函数值后，调用时的 V8 TypeError（`handler(...)` / `renderer(...)`）。
pub(super) fn invalid_handler_error(
    message: &'static str,
) -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(JsCallbackError {
        name: "TypeError".to_string(),
        message: message.to_string(),
    })
}

impl From<rquickjs::Error> for JsCallbackError {
    fn from(error: rquickjs::Error) -> Self {
        JsCallbackError {
            name: "Error".to_string(),
            message: error.to_string(),
        }
    }
}

/// 在 `Ctx` 里构造一个 JS 实参（用于主题、`onUpdate` 等无法 JSON 化的值）。
pub type JsArgBuilder = Arc<dyn for<'js> Fn(&Ctx<'js>) -> EngineResult<Value<'js>> + Send + Sync>;

/// JS 调用的参数（只能是 Rust 拥有类型；`Context` 经 [`ContextBridge`](super::bridges::ContextBridge) 物化）。
pub(super) enum JsArg {
    Json(JsonValue),
    Undefined,
    Context(Arc<dyn ExtensionContextApi>),
    /// 工具 `execute()` 的 `ctx`（保留 `ExtensionToolContextApi` 的完整 vtable）。
    ToolContext(Arc<dyn ExtensionToolContextApi>),
    /// 命令 handler 的 `ctx`（保留 `ExtensionCommandContextApi` 的完整 vtable）。
    CommandContext(Arc<dyn ExtensionCommandContextApi>),
    /// 在目标 `Ctx` 里构造任意 JS 值。
    Build(JsArgBuilder),
    /// `kiana.events.emit` 派发期间的活对象（只由 [`call_event_handler`](super::api_events::call_event_handler) 注入）。
    LiveValue(usize),
}

/// 当前线程最后一个仍存活的引擎（已销毁的登记顺手剔除）。
pub(super) fn engine_for_context(owner: usize) -> Option<Rc<JsEngine>> {
    CURRENT_ENGINES
        .try_with(|engines| {
            engines
                .try_borrow()
                .ok()?
                .iter()
                .filter_map(RcWeak::upgrade)
                .find(|engine| engine.context_id() == owner)
        })
        .ok()
        .flatten()
}

pub(super) fn current_engine() -> Option<Rc<JsEngine>> {
    CURRENT_ENGINES.with(|cell| {
        let mut engines = cell.borrow_mut();
        while let Some(weak) = engines.last() {
            if let Some(engine) = weak.upgrade() {
                return Some(engine);
            }
            engines.pop();
        }
        None
    })
}

/// 把 `engine` 登记为当前引擎：已登记的同一引擎移到末尾（恢复为当前），否则追加。
/// 同时剔除已销毁的登记。
pub(super) fn register_current_engine(engine: &Rc<JsEngine>) {
    CURRENT_ENGINES.with(|cell| {
        let mut engines = cell.borrow_mut();
        engines.retain(|candidate| {
            candidate
                .upgrade()
                .is_some_and(|candidate| !Rc::ptr_eq(&candidate, engine))
        });
        engines.push(Rc::downgrade(engine));
    });
}

pub(super) fn unregister_current_engine(engine: &Rc<JsEngine>) {
    let _ = CURRENT_ENGINES.try_with(|cell| {
        cell.borrow_mut().retain(|weak| {
            weak.upgrade()
                .is_some_and(|candidate| !Rc::ptr_eq(&candidate, engine))
        });
    });
}
