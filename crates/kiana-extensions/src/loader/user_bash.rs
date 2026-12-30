use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use kiana_ai::types::JsonValue;
use kiana_ext_api::BoxFuture;
use kiana_ext_api::events::ExtensionEventResult;
use kiana_ext_api::tool_result::{BashExecOptions, BashExecResult, BashOperations, BashResult};
use kiana_ext_api::types::ExtensionContextApi;
use rquickjs::{Ctx, Function, Object, Value};

use crate::engine::EngineResult;

use super::handler_state::set_handler_event_mutation;
use super::js_callbacks::{
    JsArg, JsCallback, JsCallbackError, current_engine, engine_missing_error,
};
use super::js_tools::abort_signal_value;
use super::js_values::json_value;
use super::loader_messages::lock;

thread_local! {
    /// `user_bash` 的 `exec` 输出表，按 id 查找 JS 任务持有的发送端。
    static BASH_ON_DATA: Arc<BashOnDataRegistry> = Arc::default();
}

/// `user_bash` 结果的【逐字】非法文案（`runner.ts:1278`）。
pub(super) const INVALID_USER_BASH_RESULT: &str = "Invalid user_bash handler result: return undefined for local execution or exactly one valid { operations } or { result } object";

fn user_bash_error() -> JsCallbackError {
    JsCallbackError {
        name: "Error".to_string(),
        message: INVALID_USER_BASH_RESULT.to_string(),
    }
}

fn boxed_callback_error(error: JsCallbackError) -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(error) as Box<dyn std::error::Error + Send + Sync>
}

/// 调用 JS `user_bash` handler 并把返回值按 TS 的 `isUserBashEventResult` 严格校验。
///
/// 与普通事件不同，`user_bash` 的 `{ operations }` 携带 JS 函数（`exec`），不能走 JSON；
/// 用 [`JsCallback::call_handler_raw`] 保留原始 JS 值：
/// - `undefined` → `None`（本地执行）；
/// - 合法 `{ operations: { exec } }` → [`ExtensionEventResult::UserBash`] 的
///   [`kiana_ext_api::events::UserBashEventResult::Operations`]（`exec` 由 [`JsBashOperations`]
///   桥回 JS）；
/// - 合法 `{ result }` → `Result`；
/// - 其余（含 `null`、`{}`、缺 `exitCode`、`exitCode: null`、XOR 违反）→
///   【逐字】`Invalid user_bash handler result: …`（调用方负责上报并向上抛）。
pub(super) async fn call_user_bash_js_handler(
    callback: JsCallback,
    event_json: JsonValue,
    context: Option<Arc<dyn ExtensionContextApi>>,
) -> Result<Option<ExtensionEventResult>, Box<dyn std::error::Error + Send + Sync>> {
    // 与其它标准事件一致：保留同一个 JS 事件对象并在调用后读回（共享对象语义）。
    let (value, mutated_event) = callback
        .call_handler_raw_with_event(event_json, context)
        .await
        .map_err(boxed_callback_error)?;
    set_handler_event_mutation(mutated_event);
    let engine = current_engine()
        .ok_or_else(engine_missing_error)
        .map_err(boxed_callback_error)?;
    engine
        .with_js(
            |ctx| -> Result<Option<ExtensionEventResult>, JsCallbackError> {
                let value = value.restore(&ctx).map_err(|error| JsCallbackError {
                    name: "Error".to_string(),
                    message: error.to_string(),
                })?;
                user_bash_result_from_js(&ctx, value)
            },
        )
        .map_err(boxed_callback_error)
}

/// TS `isUserBashEventResult` 的逐字移植（基于原始 JS 值，函数与 `undefined` 可区分）。
fn user_bash_result_from_js<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> Result<Option<ExtensionEventResult>, JsCallbackError> {
    if value.is_undefined() {
        return Ok(None);
    }
    if !value.is_object() || value.is_null() {
        return Err(user_bash_error());
    }
    let object = value.into_object().ok_or_else(user_bash_error)?;
    let operations = object
        .get::<_, Value<'js>>("operations")
        .map_err(|_| user_bash_error())?;
    let result = object
        .get::<_, Value<'js>>("result")
        .map_err(|_| user_bash_error())?;
    let has_operations = !operations.is_undefined();
    let has_result = !result.is_undefined();
    if has_operations == has_result {
        return Err(user_bash_error());
    }
    if has_operations {
        if !operations.is_object() || operations.is_null() {
            return Err(user_bash_error());
        }
        let operations = operations.into_object().ok_or_else(user_bash_error)?;
        let exec = operations
            .get::<_, Value<'js>>("exec")
            .map_err(|_| user_bash_error())?;
        let Some(exec) = exec.as_function().cloned() else {
            return Err(user_bash_error());
        };
        let callback = JsCallback::new(ctx, exec);
        return Ok(Some(ExtensionEventResult::UserBash(
            kiana_ext_api::events::UserBashEventResult::Operations(Arc::new(JsBashOperations {
                exec: callback,
            })),
        )));
    }
    if !result.is_object() || result.is_null() {
        return Err(user_bash_error());
    }
    let result_object = result.into_object().ok_or_else(user_bash_error)?;
    let output = result_object
        .get::<_, Value<'js>>("output")
        .map_err(|_| user_bash_error())?;
    let Some(output) = output.as_string().and_then(|text| text.to_string().ok()) else {
        return Err(user_bash_error());
    };
    let has_exit_code = result_object
        .contains_key("exitCode")
        .map_err(|_| user_bash_error())?;
    if !has_exit_code {
        return Err(user_bash_error());
    }
    let exit_code = result_object
        .get::<_, Value<'js>>("exitCode")
        .map_err(|_| user_bash_error())?;
    let exit_code = if exit_code.is_undefined() {
        None
    } else if let Some(number) = exit_code.as_number() {
        Some(number as i32)
    } else {
        return Err(user_bash_error());
    };
    let cancelled = result_object
        .get::<_, Value<'js>>("cancelled")
        .map_err(|_| user_bash_error())?;
    let Some(cancelled) = cancelled.as_bool() else {
        return Err(user_bash_error());
    };
    let truncated = result_object
        .get::<_, Value<'js>>("truncated")
        .map_err(|_| user_bash_error())?;
    let Some(truncated) = truncated.as_bool() else {
        return Err(user_bash_error());
    };
    let full_output_path = result_object
        .get::<_, Value<'js>>("fullOutputPath")
        .map_err(|_| user_bash_error())?;
    let full_output_path = if full_output_path.is_undefined() {
        None
    } else {
        match full_output_path
            .as_string()
            .and_then(|text| text.to_string().ok())
        {
            Some(path) => Some(path),
            None => return Err(user_bash_error()),
        }
    };
    Ok(Some(ExtensionEventResult::UserBash(
        kiana_ext_api::events::UserBashEventResult::Result(BashResult {
            output,
            exit_code,
            cancelled,
            truncated,
            full_output_path,
            execution_status: None,
        }),
    )))
}

// ---------------------------------------------------------------------------
// `user_bash` 的 `{ operations }`：JS `exec` → Rust [`BashOperations`]
// ---------------------------------------------------------------------------

type BashOnDataSender = tokio::sync::mpsc::Sender<Vec<u8>>;
type BashOnDataRegistry = Mutex<HashMap<u64, Weak<BashOnDataSender>>>;

/// 外层 `exec` future 持有此守卫，即使在别的线程被取消也能注销原线程的登记。
struct OnDataRegistration {
    registry: Arc<BashOnDataRegistry>,
    id: u64,
}

thread_local! {
    static NEXT_BASH_ON_DATA: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

impl OnDataRegistration {
    fn register(sender: &Arc<BashOnDataSender>) -> Self {
        let id = NEXT_BASH_ON_DATA.with(|cell| {
            let id = cell.get();
            cell.set(id.checked_add(1).expect("Bash onData id exhausted"));
            id
        });
        let registry = BASH_ON_DATA.with(Arc::clone);
        lock(&registry).insert(id, Arc::downgrade(sender));
        Self { registry, id }
    }
}

impl Drop for OnDataRegistration {
    fn drop(&mut self) {
        lock(&self.registry).remove(&self.id);
    }
}

/// 在对应的执行取消或 JS 任务结束后，保留的 `onData` 调用会直接返回。
fn send_bash_on_data(id: u64, value: &Value<'_>) {
    let sender = BASH_ON_DATA
        .try_with(|registry| lock(registry).get(&id).and_then(Weak::upgrade))
        .ok()
        .flatten();
    if let Some(sender) = sender {
        // 有界队列满时丢弃这块进度输出：onData 是同步 JS 回调，不能阻塞 JS 线程等待接收方。
        let _ = sender.try_send(js_data_bytes(value));
    }
}

/// TS `Buffer | Uint8Array | ArrayBuffer | string` → 字节。
fn js_data_bytes<'js>(value: &Value<'js>) -> Vec<u8> {
    if let Some(text) = value.as_string() {
        return text
            .to_string()
            .map(|text| text.into_bytes())
            .unwrap_or_default();
    }
    if let Ok(typed) = rquickjs::TypedArray::<u8>::from_value(value.clone()) {
        // SAFETY: 在返回前复制，期间不再运行 JS。
        if let Some(bytes) = unsafe { typed.as_bytes() } {
            return bytes.to_vec();
        }
    }
    if let Some(bytes) = value
        .as_object()
        .and_then(|object| object.as_array_buffer())
        .and_then(|buffer| buffer.as_raw())
    {
        // SAFETY: 同上，复制后立即返回。
        return unsafe { bytes.as_ref() }.to_vec();
    }
    Vec::new()
}

/// JS `{ operations }` 的 `exec` 桥。`exec(command, cwd, { onData, signal, timeout, env })`。
struct JsBashOperations {
    exec: JsCallback,
}

impl std::fmt::Debug for JsBashOperations {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("JsBashOperations(..)")
    }
}

impl BashOperations for JsBashOperations {
    fn exec<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a str,
        options: BashExecOptions<'a>,
    ) -> BoxFuture<'a, Result<BashExecResult, Box<dyn std::error::Error + Send + Sync>>> {
        let callback = self.exec;
        let command = command.to_string();
        let cwd = cwd.to_string();
        let timeout = options.timeout;
        let env = options.env.clone();
        let signal = options.signal.clone();
        let on_data = options.on_data;
        // JS 任务只发送拥有所有权的字节块；借用的回调始终由外层 future 调用。
        Box::pin(async move {
            let (sender, mut receiver) = tokio::sync::mpsc::channel(64);
            let sender = Arc::new(sender);
            let registration = OnDataRegistration::register(&sender);
            let on_data_id = registration.id;
            let task = tokio::task::spawn_local(async move {
                let args = vec![
                    JsArg::Json(JsonValue::String(command)),
                    JsArg::Json(JsonValue::String(cwd)),
                    JsArg::Build(Arc::new(move |ctx| {
                        let object = Object::new(ctx.clone())?;
                        let on_data = Function::new(
                            ctx.clone(),
                            move |_ctx: Ctx<'_>, value: Value<'_>| -> rquickjs::Result<()> {
                                send_bash_on_data(on_data_id, &value);
                                Ok(())
                            },
                        )?;
                        object.set("onData", on_data)?;
                        if let Some(timeout) = timeout {
                            object.set("timeout", timeout)?;
                        }
                        if let Some(env) = &env {
                            let value = serde_json::to_value(env).unwrap_or(JsonValue::Null);
                            object.set("env", json_value(ctx, &value)?)?;
                        }
                        if let Some(signal) = &signal {
                            object.set("signal", abort_signal_value(ctx, signal)?)?;
                        }
                        Ok(object.into_value())
                    })),
                ];
                let result = callback.call_async(args).await;
                drop(sender);
                result
            });
            // 有界队列按发送顺序转发；接收方慢时新进度块被丢弃，队列不会无界增长。
            while let Some(bytes) = receiver.recv().await {
                on_data(&bytes);
            }
            let result = task.await.map_err(|_| {
                Box::new(engine_missing_error()) as Box<dyn std::error::Error + Send + Sync>
            })??;
            let exit_code = result
                .get("exitCode")
                .and_then(JsonValue::as_i64)
                .map(|code| code as i32);
            Ok(BashExecResult {
                exit_code,
                execution_status: None,
                diagnostics: Vec::new(),
            })
        })
    }
}

/// 从 JS `AbortSignal` 造一个 [`CancellationToken`](tokio_util::sync::CancellationToken)（已中止时立即取消）。
pub(super) fn cancellation_token_from_js<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
) -> EngineResult<Option<tokio_util::sync::CancellationToken>> {
    let Some(value) = value else { return Ok(None) };
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let token = tokio_util::sync::CancellationToken::new();
    let aborted: bool = object.get::<_, Option<bool>>("aborted")?.unwrap_or(false);
    if aborted {
        token.cancel();
        return Ok(Some(token));
    }
    if let Ok(add) = object.get::<_, Function<'js>>("addEventListener") {
        let listener_token = token.clone();
        let listener = Function::new(ctx.clone(), move || listener_token.cancel())?;
        // `EventTarget.addEventListener` 需要 `this` 是 signal 对象。
        add.call::<_, ()>((rquickjs::function::This(object.clone()), "abort", listener))?;
    }
    Ok(Some(token))
}
