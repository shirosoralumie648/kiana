use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use kiana_ai::types::{JsonValue, Model};
use rquickjs::{Ctx, Exception, Function, Object, Value};
use serde_json::json;

use crate::engine::{EngineResult, HostCall, HostValue};

use super::host_object::throw_message;
use super::js_callbacks::{JsArg, JsArgBuilder, JsCallResult, JsCallback};
use super::js_tools::abort_signal_value;
use super::js_values::{get_function, get_string, value_to_json};
use super::project_trust::call_kiana_promise;

// ---- OAuth 桥 --------------------------------------------------------------

enum OAuthUiHandler {
    Prompt(kiana_ai::compat::extension_oauth_types::OAuthPromptHandler),
    Select(kiana_ai::compat::extension_oauth_types::OAuthSelectHandler),
    Manual(kiana_ai::compat::extension_oauth_types::OAuthManualCodeInputHandler),
}

thread_local! {
    static OAUTH_UI_HANDLERS: RefCell<HashMap<u64, OAuthUiHandler>> = RefCell::new(HashMap::new());
}

pub(super) fn clear_oauth_ui_handlers() {
    OAUTH_UI_HANDLERS.with(|handlers| handlers.borrow_mut().clear());
}

fn store_oauth_ui_handler(handler: OAuthUiHandler) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    OAUTH_UI_HANDLERS.with(|handlers| {
        handlers.borrow_mut().insert(id, handler);
    });
    id
}

/// `loader.oauth` host kind：驱动 `onPrompt` / `onSelect` / `onManualCodeInput` 的 future。
///
/// 与 `loader.projectTrustUi` 相同的一次性语义：handler 按 `handler` id 取走后即失效
/// （重复调用被拒绝）。三种 `op` 分别对应 prompt（必返回值）、select（`None` → `undefined`）
/// 与 manual（无入参）；失败以 `error.message` 拒绝 Promise。
pub(super) fn handle_oauth_ui(call: HostCall<'_>) -> EngineResult<()> {
    let payload: JsonValue = call.payload_json()?;
    let id = call.id();
    let sender = call.completion_sender();
    let Some(handler_id) = payload.get("handler").and_then(JsonValue::as_u64) else {
        sender.reject_message(id, "invalid oauth ui call");
        return Ok(());
    };
    let Some(handler) =
        OAUTH_UI_HANDLERS.with(|handlers| handlers.borrow_mut().remove(&handler_id))
    else {
        sender.reject_message(id, "oauth ui handler is no longer available");
        return Ok(());
    };
    match handler {
        OAuthUiHandler::Prompt(handler) => {
            let prompt = payload.get("prompt").cloned().unwrap_or(JsonValue::Null);
            tokio::task::spawn_local(async move {
                match serde_json::from_value(prompt) {
                    Ok(prompt) => match handler(prompt).await {
                        Ok(value) => {
                            sender.resolve(id, HostValue::String(value));
                        }
                        Err(error) => {
                            sender.reject_message(id, error.message);
                        }
                    },
                    Err(error) => {
                        sender.reject_message(id, error.to_string());
                    }
                }
            });
        }
        OAuthUiHandler::Select(handler) => {
            let prompt = payload.get("prompt").cloned().unwrap_or(JsonValue::Null);
            tokio::task::spawn_local(async move {
                match serde_json::from_value(prompt) {
                    Ok(prompt) => match handler(prompt).await {
                        Ok(Some(value)) => {
                            sender.resolve(id, HostValue::String(value));
                        }
                        Ok(None) => {
                            sender.resolve(id, HostValue::Undefined);
                        }
                        Err(error) => {
                            sender.reject_message(id, error.message);
                        }
                    },
                    Err(error) => {
                        sender.reject_message(id, error.to_string());
                    }
                }
            });
        }
        OAuthUiHandler::Manual(handler) => {
            tokio::task::spawn_local(async move {
                match handler().await {
                    Ok(value) => {
                        sender.resolve(id, HostValue::String(value));
                    }
                    Err(error) => {
                        sender.reject_message(id, error.message);
                    }
                }
            });
        }
    }
    Ok(())
}

/// `OAuthLoginCallbacks` → JS 回调对象。
fn oauth_callbacks_value<'js>(
    ctx: &Ctx<'js>,
    callbacks: &kiana_ai::compat::extension_oauth_types::OAuthLoginCallbacks,
) -> EngineResult<Object<'js>> {
    use kiana_ai::compat::extension_oauth_types::{
        OAuthAuthInfo, OAuthDeviceCodeInfo, OAuthPrompt, OAuthSelectPrompt,
    };

    let object = Object::new(ctx.clone())?;

    let on_auth = Arc::clone(&callbacks.on_auth);
    object.set(
        "onAuth",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, info: Value<'js>| {
            if let Ok(info) = serde_json::from_value::<OAuthAuthInfo>(
                value_to_json(&ctx, info).unwrap_or(JsonValue::Null),
            ) {
                on_auth(info);
            }
        })?,
    )?;
    let on_device_code = Arc::clone(&callbacks.on_device_code);
    object.set(
        "onDeviceCode",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, info: Value<'js>| {
            if let Ok(info) = serde_json::from_value::<OAuthDeviceCodeInfo>(
                value_to_json(&ctx, info).unwrap_or(JsonValue::Null),
            ) {
                on_device_code(info);
            }
        })?,
    )?;
    if let Some(on_progress) = callbacks.on_progress.clone() {
        object.set(
            "onProgress",
            Function::new(ctx.clone(), move |message: String| {
                on_progress(message);
            })?,
        )?;
    }
    let on_prompt = Arc::clone(&callbacks.on_prompt);
    object.set(
        "onPrompt",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, prompt: Value<'js>| -> EngineResult<Value<'js>> {
                let prompt: OAuthPrompt = serde_json::from_value(value_to_json(&ctx, prompt)?)
                    .map_err(|error| {
                        Exception::throw_message(&ctx, &format!("invalid OAuthPrompt: {error}"))
                    })?;
                let id = store_oauth_ui_handler(OAuthUiHandler::Prompt(Arc::clone(&on_prompt)));
                call_kiana_promise(
                    &ctx,
                    "loader.oauth",
                    json!({ "handler": id, "op": "prompt", "prompt": prompt }),
                )
            },
        )?,
    )?;
    let on_select = Arc::clone(&callbacks.on_select);
    object.set(
        "onSelect",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, prompt: Value<'js>| -> EngineResult<Value<'js>> {
                let prompt: OAuthSelectPrompt =
                    serde_json::from_value(value_to_json(&ctx, prompt)?).map_err(|error| {
                        Exception::throw_message(
                            &ctx,
                            &format!("invalid OAuthSelectPrompt: {error}"),
                        )
                    })?;
                let id = store_oauth_ui_handler(OAuthUiHandler::Select(Arc::clone(&on_select)));
                call_kiana_promise(
                    &ctx,
                    "loader.oauth",
                    json!({ "handler": id, "op": "select", "prompt": prompt }),
                )
            },
        )?,
    )?;
    if let Some(on_manual) = callbacks.on_manual_code_input.clone() {
        object.set(
            "onManualCodeInput",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>| -> EngineResult<Value<'js>> {
                    let id = store_oauth_ui_handler(OAuthUiHandler::Manual(Arc::clone(&on_manual)));
                    call_kiana_promise(
                        &ctx,
                        "loader.oauth",
                        json!({ "handler": id, "op": "manual" }),
                    )
                },
            )?,
        )?;
    }
    if let Some(signal) = &callbacks.signal {
        object.set("signal", abort_signal_value(ctx, &signal.token())?)?;
    } else {
        object.set("signal", Value::new_undefined(ctx.clone()))?;
    }
    Ok(object)
}

/// JS `oauth` 配置 → [`kiana_ext_api::types::ProviderOAuthConfig`]。
///
/// `login` / `refreshToken` / `getApiKey` 缺失时抛 JS 异常；`modifyModels` 可选，
/// 缺省为 `None`。
pub(super) fn provider_oauth_from_js<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> EngineResult<kiana_ext_api::types::ProviderOAuthConfig> {
    use kiana_ai::compat::extension_oauth_types::OAuthCredentials;

    let object = match value.as_object() {
        Some(object) => object,
        None => return throw_message(ctx, "Provider oauth must be an object"),
    };
    let name = get_string(object, "name")?.unwrap_or_default();
    let is_subscription = object
        .get::<_, Option<Value<'js>>>("isSubscription")?
        .and_then(|value| value.as_bool());
    let uses_callback_server = object
        .get::<_, Option<Value<'js>>>("usesCallbackServer")?
        .and_then(|value| value.as_bool());
    let login_function = get_function(object, "login")?
        .ok_or_else(|| Exception::throw_message(ctx, "Provider oauth must define login()"))?;
    let login_callback = JsCallback::new(ctx, login_function);
    let login: kiana_ext_api::types::OAuthLoginFn = Arc::new(move |callbacks| {
        let login_callback = login_callback;
        Box::pin(async move {
            let args_builder: JsArgBuilder = Arc::new(move |ctx: &Ctx<'_>| {
                let object = oauth_callbacks_value(ctx, &callbacks)?;
                Ok(object.into_value())
            });
            let value = login_callback
                .call_async_send(vec![JsArg::Build(args_builder)])
                .await
                .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })?;
            serde_json::from_value::<OAuthCredentials>(value)
                .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })
        })
    });
    let refresh_function = get_function(object, "refreshToken")?.ok_or_else(|| {
        Exception::throw_message(ctx, "Provider oauth must define refreshToken()")
    })?;
    let refresh_callback = JsCallback::new(ctx, refresh_function);
    let refresh_token: kiana_ext_api::types::OAuthRefreshTokenFn = Arc::new(
        move |credentials: OAuthCredentials, signal: tokio_util::sync::CancellationToken| {
            let refresh_callback = refresh_callback;
            Box::pin(async move {
                let credentials = serde_json::to_value(&credentials).unwrap_or(JsonValue::Null);
                let token = signal.clone();
                let signal_arg: JsArgBuilder =
                    Arc::new(move |ctx: &Ctx<'_>| abort_signal_value(ctx, &token));
                let value = refresh_callback
                    .call_async_send(vec![JsArg::Json(credentials), JsArg::Build(signal_arg)])
                    .await
                    .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> {
                        Box::new(error)
                    })?;
                serde_json::from_value::<OAuthCredentials>(value).map_err(
                    |error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) },
                )
            })
        },
    );
    let get_api_key_function = get_function(object, "getApiKey")?
        .ok_or_else(|| Exception::throw_message(ctx, "Provider oauth must define getApiKey()"))?;
    let get_api_key_callback = JsCallback::new(ctx, get_api_key_function);
    let get_api_key: Arc<dyn Fn(&OAuthCredentials) -> String + Send + Sync> =
        Arc::new(move |credentials: &OAuthCredentials| {
            let json = serde_json::to_value(credentials).unwrap_or(JsonValue::Null);
            match get_api_key_callback.call(vec![JsArg::Json(json)]) {
                Ok(JsCallResult::Value(JsonValue::String(value))) => value,
                _ => String::new(),
            }
        });
    let modify_models = get_function(object, "modifyModels")?.map(|function| {
        let callback = JsCallback::new(ctx, function);
        Arc::new(move |models: Vec<Model>, credentials: &OAuthCredentials| {
            let models = serde_json::to_value(&models).unwrap_or(JsonValue::Null);
            let credentials = serde_json::to_value(credentials).unwrap_or(JsonValue::Null);
            match callback.call(vec![JsArg::Json(models), JsArg::Json(credentials)]) {
                Ok(JsCallResult::Value(value)) => serde_json::from_value(value).unwrap_or_default(),
                _ => Vec::new(),
            }
        }) as Arc<dyn Fn(Vec<Model>, &OAuthCredentials) -> Vec<Model> + Send + Sync>
    });
    Ok(kiana_ext_api::types::ProviderOAuthConfig {
        name,
        is_subscription,
        uses_callback_server,
        login,
        refresh_token,
        get_api_key,
        modify_models,
    })
}
