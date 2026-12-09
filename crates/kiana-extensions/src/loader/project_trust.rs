use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kiana_ai::types::JsonValue;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::events::{
    ExtensionHandler, ProjectTrustContext, ProjectTrustEvent, ProjectTrustEventResult,
};
use rquickjs::{Ctx, Function, Object, Value};
use serde_json::json;

use crate::engine::{EngineResult, HostCall, HostValue};

use super::handler_state::set_project_trust_handler_failure;
use super::js_callbacks::{JsArg, JsArgBuilder, JsCallback, current_engine, engine_missing_error};
use super::js_values::{json_value, legacy_property_read_error, value_to_json};
use super::runtime_state::RuntimeShared;
use super::user_bash::cancellation_token_from_js;

/// `project_trust` 的 `ctx.ui` 处理器表（`js_project_trust_handler_adapter` 的 JS 函数在
/// 调用时按 id 找回 Rust 回调）。
#[allow(clippy::type_complexity)]
pub(super) enum ProjectTrustUiHandler {
    Select(
        Arc<
            dyn Fn(
                    String,
                    Vec<String>,
                    Option<kiana_ext_api::ui::ExtensionUIDialogOptions>,
                ) -> LocalBoxFuture<'static, Option<String>>
                + Send
                + Sync,
        >,
    ),
    Confirm(
        Arc<
            dyn Fn(
                    String,
                    String,
                    Option<kiana_ext_api::ui::ExtensionUIDialogOptions>,
                ) -> LocalBoxFuture<'static, bool>
                + Send
                + Sync,
        >,
    ),
    Input(
        Arc<
            dyn Fn(
                    String,
                    Option<String>,
                    Option<kiana_ext_api::ui::ExtensionUIDialogOptions>,
                ) -> LocalBoxFuture<'static, Option<String>>
                + Send
                + Sync,
        >,
    ),
}

thread_local! {
    pub(super) static PROJECT_TRUST_UI_HANDLERS: RefCell<HashMap<u64, ProjectTrustUiHandler>> =
        RefCell::new(HashMap::new());
}

fn store_project_trust_ui_handler(handler: ProjectTrustUiHandler) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    PROJECT_TRUST_UI_HANDLERS.with(|handlers| {
        handlers.borrow_mut().insert(id, handler);
    });
    id
}

fn dialog_options_from_json<'js>(
    ctx: &Ctx<'js>,
    options: Option<&Value<'js>>,
) -> EngineResult<Option<kiana_ext_api::ui::ExtensionUIDialogOptions>> {
    let Some(options) = options.filter(|value| value.is_object()) else {
        return Ok(None);
    };
    let object = options.as_object().expect("checked object");
    let timeout = object
        .get::<_, Option<f64>>("timeout")?
        .filter(|timeout| timeout.is_finite());
    let signal = object.get::<_, Option<Value<'js>>>("signal")?;
    let signal = cancellation_token_from_js(ctx, signal.as_ref())?;
    Ok(Some(kiana_ext_api::ui::ExtensionUIDialogOptions {
        signal,
        timeout,
    }))
}

fn notify_kind_from_value(value: Option<&Value<'_>>) -> Option<kiana_ext_api::ui::NotifyKind> {
    let value = value?;
    let text = value.as_string()?.to_string().ok()?;
    Some(match text.as_str() {
        "warning" => kiana_ext_api::ui::NotifyKind::Warning,
        "error" => kiana_ext_api::ui::NotifyKind::Error,
        _ => kiana_ext_api::ui::NotifyKind::Info,
    })
}

/// 建 `project_trust` handler 的 `ctx.ui` JS 对象。
fn project_trust_ui_value<'js>(
    ctx: &Ctx<'js>,
    ui: &kiana_ext_api::events::ProjectTrustUi,
) -> EngineResult<Object<'js>> {
    let object = Object::new(ctx.clone())?;

    let select = Arc::clone(&ui.select);
    object.set(
        "select",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  title: String,
                  options: Value<'js>,
                  opts: rquickjs::function::Opt<Value<'js>>|
                  -> EngineResult<Value<'js>> {
                let options: Vec<String> = options_to_strings(&ctx, options)?;
                let dialog = dialog_options_from_json(&ctx, opts.0.as_ref())?;
                let id = store_project_trust_ui_handler(ProjectTrustUiHandler::Select(
                    Arc::clone(&select),
                ));
                call_ui_promise(
                    &ctx,
                    "select",
                    json!({ "handler": id, "title": title, "options": options, "dialog": dialog_to_json(dialog) }),
                )
            },
        )?,
    )?;

    let confirm = Arc::clone(&ui.confirm);
    object.set(
        "confirm",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  title: String,
                  message: String,
                  opts: rquickjs::function::Opt<Value<'js>>|
                  -> EngineResult<Value<'js>> {
                let dialog = dialog_options_from_json(&ctx, opts.0.as_ref())?;
                let id = store_project_trust_ui_handler(ProjectTrustUiHandler::Confirm(
                    Arc::clone(&confirm),
                ));
                call_ui_promise(
                    &ctx,
                    "confirm",
                    json!({ "handler": id, "title": title, "message": message, "dialog": dialog_to_json(dialog) }),
                )
            },
        )?,
    )?;

    let input = Arc::clone(&ui.input);
    object.set(
        "input",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  title: String,
                  placeholder: rquickjs::function::Opt<Value<'js>>,
                  opts: rquickjs::function::Opt<Value<'js>>|
                  -> EngineResult<Value<'js>> {
                let placeholder = placeholder
                    .0
                    .as_ref()
                    .and_then(|value| value.as_string())
                    .and_then(|text| text.to_string().ok());
                let dialog = dialog_options_from_json(&ctx, opts.0.as_ref())?;
                let id = store_project_trust_ui_handler(ProjectTrustUiHandler::Input(
                    Arc::clone(&input),
                ));
                call_ui_promise(
                    &ctx,
                    "input",
                    json!({ "handler": id, "title": title, "placeholder": placeholder, "dialog": dialog_to_json(dialog) }),
                )
            },
        )?,
    )?;

    let notify = Arc::clone(&ui.notify);
    object.set(
        "notify",
        Function::new(
            ctx.clone(),
            move |message: String, kind: rquickjs::function::Opt<Value<'_>>| {
                let kind = notify_kind_from_value(kind.0.as_ref());
                notify(message, kind);
            },
        )?,
    )?;

    Ok(object)
}

fn options_to_strings<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> EngineResult<Vec<String>> {
    let json = value_to_json(ctx, value)?;
    match json {
        JsonValue::Array(values) => Ok(values
            .into_iter()
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect()),
        _ => Ok(Vec::new()),
    }
}

fn dialog_to_json(options: Option<kiana_ext_api::ui::ExtensionUIDialogOptions>) -> JsonValue {
    match options {
        Some(options) => {
            let mut object = serde_json::Map::new();
            if let Some(timeout) = options.timeout {
                object.insert("timeout".to_string(), json!(timeout));
            }
            let signal = store_dialog_token(options.signal);
            if signal != 0 {
                object.insert("signal".to_string(), json!(signal));
            }
            JsonValue::Object(object)
        }
        None => JsonValue::Null,
    }
}

/// `__kiana.promise(kind, payload)`。
pub(super) fn call_kiana_promise<'js>(
    ctx: &Ctx<'js>,
    kind: &str,
    payload: JsonValue,
) -> EngineResult<Value<'js>> {
    let kiana: Object<'js> = ctx.globals().get("__kiana")?;
    let promise: Function<'js> = kiana.get("promise")?;
    let payload = json_value(ctx, &payload)?;
    promise.call((rquickjs::function::This(kiana), kind, payload))
}

/// `ctx.ui.select/confirm/input` → `__kiana.promise("loader.projectTrustUi", payload)`。
fn call_ui_promise<'js>(
    ctx: &Ctx<'js>,
    op: &str,
    mut payload: JsonValue,
) -> EngineResult<Value<'js>> {
    if let JsonValue::Object(object) = &mut payload {
        object.insert("op".to_string(), JsonValue::String(op.to_string()));
    }
    call_kiana_promise(ctx, "loader.projectTrustUi", payload)
}

thread_local! {
    /// 进行中的项目信任对话框取消令牌（`ctx.ui.select/confirm/input` 的 `options.signal`）。
    pub(super) static DIALOG_TOKENS: RefCell<HashMap<u64, tokio_util::sync::CancellationToken>> =
        RefCell::new(HashMap::new());
}

fn store_dialog_token(token: Option<tokio_util::sync::CancellationToken>) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let Some(token) = token else { return 0 };
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    DIALOG_TOKENS.with(|tokens| {
        tokens.borrow_mut().insert(id, token);
    });
    id
}

fn take_dialog_token(id: u64) -> Option<tokio_util::sync::CancellationToken> {
    if id == 0 {
        return None;
    }
    DIALOG_TOKENS.with(|tokens| tokens.borrow_mut().remove(&id))
}

/// `loader.projectTrustUi` 的 host kind 处理器。
///
/// handler 按 payload 里的 `handler` id 从线程本地表**取走**（一次性）：同一 id 第二次调用
/// 会以 `"project_trust ui handler is no longer available"` 拒绝。`select` / `input` 的
/// `None` 结果映射为 JS `undefined`，`confirm` 映射为布尔。
pub(super) fn handle_project_trust_ui(call: HostCall<'_>) -> EngineResult<()> {
    let payload: JsonValue = call.payload_json()?;
    let id = call.id();
    let sender = call.completion_sender();
    let Some(handler_id) = payload.get("handler").and_then(JsonValue::as_u64) else {
        sender.reject_message(id, "invalid project_trust ui call");
        return Ok(());
    };
    let Some(handler) =
        PROJECT_TRUST_UI_HANDLERS.with(|handlers| handlers.borrow_mut().remove(&handler_id))
    else {
        sender.reject_message(id, "project_trust ui handler is no longer available");
        return Ok(());
    };
    let dialog = payload.get("dialog").cloned().unwrap_or(JsonValue::Null);
    let dialog = if dialog.is_null() {
        None
    } else {
        Some(kiana_ext_api::ui::ExtensionUIDialogOptions {
            signal: take_dialog_token(
                dialog
                    .get("signal")
                    .and_then(JsonValue::as_u64)
                    .unwrap_or(0),
            ),
            timeout: dialog.get("timeout").and_then(JsonValue::as_f64),
        })
    };
    match handler {
        ProjectTrustUiHandler::Select(handler) => {
            let title = payload
                .get("title")
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_string();
            let options = payload
                .get("options")
                .and_then(JsonValue::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| value.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            tokio::task::spawn_local(async move {
                let result = handler(title, options, dialog).await;
                match result {
                    Some(value) => {
                        sender.resolve(id, HostValue::String(value));
                    }
                    None => {
                        sender.resolve(id, HostValue::Undefined);
                    }
                }
            });
        }
        ProjectTrustUiHandler::Confirm(handler) => {
            let title = payload
                .get("title")
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_string();
            let message = payload
                .get("message")
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_string();
            tokio::task::spawn_local(async move {
                let result = handler(title, message, dialog).await;
                sender.resolve(id, HostValue::Bool(result));
            });
        }
        ProjectTrustUiHandler::Input(handler) => {
            let title = payload
                .get("title")
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_string();
            let placeholder = payload
                .get("placeholder")
                .and_then(JsonValue::as_str)
                .map(str::to_string);
            tokio::task::spawn_local(async move {
                let result = handler(title, placeholder, dialog).await;
                match result {
                    Some(value) => {
                        sender.resolve(id, HostValue::String(value));
                    }
                    None => {
                        sender.resolve(id, HostValue::Undefined);
                    }
                }
            });
        }
    }
    Ok(())
}

pub(super) fn js_project_trust_handler_adapter(
    callback: JsCallback,
    _shared: Arc<RuntimeShared>,
) -> ExtensionHandler {
    ExtensionHandler::ProjectTrust(Arc::new(
        move |event: ProjectTrustEvent, ctx: ProjectTrustContext| {
            Box::pin(async move {
                let event_json = serde_json::to_value(&event).unwrap_or(JsonValue::Null);
                let ui = ctx.ui.clone();
                let cwd = ctx.cwd.clone();
                let mode = match ctx.mode {
                    kiana_ext_api::types::ExtensionMode::Tui => "tui",
                    kiana_ext_api::types::ExtensionMode::Rpc => "rpc",
                    kiana_ext_api::types::ExtensionMode::Json => "json",
                    kiana_ext_api::types::ExtensionMode::Print => "print",
                };
                let has_ui = ctx.has_ui;
                // `ctx.ui` 需要真实函数对象，不能 JSON 化：在目标事务里现造整个 context。
                let context_arg: JsArgBuilder = Arc::new(move |js_ctx: &Ctx<'_>| {
                    let object = Object::new(js_ctx.clone())?;
                    object.set("cwd", cwd.clone())?;
                    object.set("mode", mode)?;
                    object.set("hasUI", has_ui)?;
                    object.set("ui", project_trust_ui_value(js_ctx, &ui)?)?;
                    Ok(object.into_value())
                });
                let args = vec![JsArg::Json(event_json), JsArg::Build(context_arg)];
                // `ProjectTrustHandler`（kiana-ext-api 冻结契约）没有错误返回通道。TS 的
                // handler 抛错 / 返回 null 会被 `emitProjectTrustEvent` 收进 `errors` 并
                // 继续；这里把失败文本放进线程本地槽，`runner/dispatch.rs` 的 host 桥在
                // 同一个 handler 调用返回后取走并拒绝该 Promise（dispatch.js 捕获后按
                // `extensionPath`/`event` 上报，语义与 TS 相同）。
                let raw = callback.call_handler_raw(args).await;
                let Some(engine) = current_engine() else {
                    set_project_trust_handler_failure(engine_missing_error().message);
                    return ProjectTrustEventResult::default();
                };
                match raw {
                    Err(error) => {
                        set_project_trust_handler_failure(error.message);
                        ProjectTrustEventResult::default()
                    }
                    Ok(value) => engine
                        .with_js(|ctx| -> Result<ProjectTrustEventResult, String> {
                            let value = value.restore(&ctx).map_err(|error| error.to_string())?;
                            project_trust_result_from_js(value)
                        })
                        .unwrap_or_else(|message| {
                            set_project_trust_handler_failure(message);
                            ProjectTrustEventResult::default()
                        }),
                }
            })
        },
    ))
}

/// TS `emitProjectTrustEvent` 的返回读取语义：`handlerResult.trusted`。
///
/// - `undefined` / `null` → TS 读取 `.trusted` 抛 TypeError（由调用方收集为错误，继续）；
/// - 对象 / 其它值 → 只有字面量 `"undecided"` 继续下一个 handler；其余（包括缺失
///   `trusted` 与非法值）都作为决定返回，调用方按 `trusted === "yes"` 解释——Rust 的
///   类型化 `ProjectTrustEventDecision` 用 [`ProjectTrustEventDecision::No`](kiana_ext_api::events::ProjectTrustEventDecision::No) 表达
///   “非 yes”的同一可观察结果。
fn project_trust_result_from_js<'js>(value: Value<'js>) -> Result<ProjectTrustEventResult, String> {
    if value.is_undefined() {
        return Err(legacy_property_read_error("undefined", "trusted"));
    }
    if value.is_null() {
        return Err(legacy_property_read_error("null", "trusted"));
    }
    if !value.is_object() || value.is_function() {
        // 原始值读取 `.trusted` 是 `undefined`（不抛错）→ 作为“非 yes”的决定。
        return Ok(ProjectTrustEventResult {
            trusted: kiana_ext_api::events::ProjectTrustEventDecision::No,
            remember: None,
        });
    }
    let object = value
        .into_object()
        .ok_or_else(|| legacy_property_read_error("null", "trusted"))?;
    let trusted = object
        .get::<_, Value<'js>>("trusted")
        .map_err(|error| error.to_string())?;
    let trusted = match trusted
        .as_string()
        .and_then(|text| text.to_string().ok())
        .as_deref()
    {
        Some("undecided") => kiana_ext_api::events::ProjectTrustEventDecision::Undecided,
        Some("yes") => kiana_ext_api::events::ProjectTrustEventDecision::Yes,
        Some("no") => kiana_ext_api::events::ProjectTrustEventDecision::No,
        // TS: `handlerResult.trusted === "undecided"` 为假即作为决定返回；调用方只认
        // `"yes"`，因此缺失/非法值等价于 deny。
        _ => kiana_ext_api::events::ProjectTrustEventDecision::No,
    };
    let remember = object
        .get::<_, Value<'js>>("remember")
        .ok()
        .and_then(|value| value.as_bool());
    Ok(ProjectTrustEventResult { trusted, remember })
}

/// `project_trust` 的事件名（`ExtensionEventKind::ProjectTrust.as_str()`）。
pub(super) const PROJECT_TRUST_EVENT: &str = "project_trust";
