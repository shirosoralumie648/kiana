use std::sync::Arc;

use kiana_ai::types::{JsonValue, Model, ModelInputModality, ModelThinkingLevel};
use kiana_ext_api::types::{ExtensionContextApi, ExtensionVirtualModel};
use kiana_session_core::virtual_models::{
    ModelRoute, ModelRouteRequest, RouteFuture, VirtualModelRouteError,
};
use rquickjs::{Ctx, Function, Object, Value};

use crate::engine::EngineResult;

use super::js_callbacks::{JsArg, JsArgBuilder, JsCallback};
use super::js_tools::abort_signal_value;
use super::js_values::{get_function, get_json, get_string, json_value, parse_json};

/// `ModelRouteRequest` → JS 对象（**逐字** TS 形状；`ModelRouteRequest` 没有实现 `Serialize`）。
///
/// 可选字段在 TS 里是 `undefined`（不是 `null`），`signal` 是真实 `AbortSignal`；这些都必须
/// 在 `Ctx` 里直接构造，不能走 JSON。
pub(super) fn route_request_value<'js>(
    ctx: &Ctx<'js>,
    request: &ModelRouteRequest,
) -> EngineResult<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    // 键顺序对齐 TS `model-runtime.resolveModel` 的对象字面量：
    // `{ ...request, model, previous, failed, messages }`，其中 request 依次带
    // reason / thinkingLevel / signal / state（可选属性以 `undefined` 存在）。
    object.set(
        "reason",
        json_value(
            ctx,
            &serde_json::to_value(request.reason).unwrap_or(JsonValue::Null),
        )?,
    )?;
    object.set(
        "thinkingLevel",
        json_value(
            ctx,
            &serde_json::to_value(request.thinking_level).unwrap_or(JsonValue::Null),
        )?,
    )?;
    match &request.signal {
        Some(scope) => object.set("signal", abort_signal_value(ctx, &scope.token())?)?,
        None => object.set("signal", Value::new_undefined(ctx.clone()))?,
    }
    match &request.state {
        Some(state) => object.set("state", json_value(ctx, state)?)?,
        None => object.set("state", Value::new_undefined(ctx.clone()))?,
    }
    object.set(
        "model",
        json_value(
            ctx,
            &serde_json::to_value(&request.model).unwrap_or(JsonValue::Null),
        )?,
    )?;
    match &request.previous {
        Some(previous) => {
            let value = Object::new(ctx.clone())?;
            value.set(
                "model",
                json_value(
                    ctx,
                    &serde_json::to_value(&previous.model).unwrap_or(JsonValue::Null),
                )?,
            )?;
            match previous.thinking_level {
                Some(level) => value.set(
                    "thinkingLevel",
                    json_value(ctx, &serde_json::to_value(level).unwrap_or(JsonValue::Null))?,
                )?,
                None => value.set("thinkingLevel", Value::new_undefined(ctx.clone()))?,
            }
            object.set("previous", value)?;
        }
        None => object.set("previous", Value::new_undefined(ctx.clone()))?,
    }
    match &request.failed {
        Some(failed) => {
            let value = Object::new(ctx.clone())?;
            value.set(
                "model",
                json_value(
                    ctx,
                    &serde_json::to_value(&failed.model).unwrap_or(JsonValue::Null),
                )?,
            )?;
            match failed.thinking_level {
                Some(level) => value.set(
                    "thinkingLevel",
                    json_value(ctx, &serde_json::to_value(level).unwrap_or(JsonValue::Null))?,
                )?,
                None => value.set("thinkingLevel", Value::new_undefined(ctx.clone()))?,
            }
            value.set(
                "message",
                json_value(
                    ctx,
                    &serde_json::to_value(&failed.message).unwrap_or(JsonValue::Null),
                )?,
            )?;
            object.set("failed", value)?;
        }
        None => object.set("failed", Value::new_undefined(ctx.clone()))?,
    }
    object.set(
        "messages",
        json_value(
            ctx,
            &serde_json::to_value(&request.messages).unwrap_or(JsonValue::Null),
        )?,
    )?;
    Ok(object.into_value())
}

fn route_from_json(value: JsonValue) -> Result<ModelRoute, VirtualModelRouteError> {
    let object = value
        .as_object()
        .ok_or_else(|| VirtualModelRouteError::new("Virtual model route must return an object"))?;
    let model: Model = serde_json::from_value(
        object
            .get("model")
            .cloned()
            .ok_or_else(|| VirtualModelRouteError::new("Virtual model route is missing model"))?,
    )
    .map_err(|error| VirtualModelRouteError::new(format!("invalid route model: {error}")))?;
    let thinking_level: ModelThinkingLevel =
        serde_json::from_value(object.get("thinkingLevel").cloned().ok_or_else(|| {
            VirtualModelRouteError::new("Virtual model route is missing thinkingLevel")
        })?)
        .map_err(|error| {
            VirtualModelRouteError::new(format!("invalid route thinkingLevel: {error}"))
        })?;
    Ok(ModelRoute {
        model,
        thinking_level,
        state: object.get("state").cloned(),
    })
}

/// JS `route(request, ctx)` 适配器。
///
/// TS 的 `definition.route` 包装调用 `model.route(request, …)`（`loader.ts:509`），`this`
/// 是扩展传入的虚拟模型对象；实现里读 `this` 的路由函数在 Rust 侧曾收到 `undefined`。
fn js_route_fn<'js>(
    ctx: &Ctx<'js>,
    function: Function<'js>,
    receiver: Option<Object<'js>>,
) -> kiana_ext_api::types::VirtualModelRouteFn {
    let callback = match receiver {
        Some(receiver) => JsCallback::new_with_this(ctx, function, receiver.into_value()),
        None => JsCallback::new(ctx, function),
    };
    Arc::new(
        move |request: ModelRouteRequest, context: Arc<dyn ExtensionContextApi>| {
            let callback = callback;
            let request_arg: JsArgBuilder =
                Arc::new(move |ctx: &Ctx<'_>| route_request_value(ctx, &request));
            Box::pin(async move {
                let value = callback
                    .call_async_send(vec![JsArg::Build(request_arg), JsArg::Context(context)])
                    .await
                    .map_err(|error| VirtualModelRouteError {
                        name: error.name,
                        message: error.message,
                    })?;
                route_from_json(value)
            }) as RouteFuture
        },
    )
}

/// 虚拟模型定义 → [`ExtensionVirtualModel`]（JS 形状）。
pub(crate) fn virtual_model_from_js<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> EngineResult<ExtensionVirtualModel> {
    // TS 的 `{...model, route}` 用对象展开：`null`/`undefined`/原始值都不会抛错，展开后
    // `provider`/`id` 等字段是 `undefined`。Rust 的字符串字段用空串表达 `undefined`。
    let object = value.as_object();
    let provider = match &object {
        Some(object) => get_string(object, "provider")?.unwrap_or_default(),
        None => String::new(),
    };
    let id = match &object {
        Some(object) => get_string(object, "id")?.unwrap_or_default(),
        None => String::new(),
    };
    let name = match &object {
        Some(object) => get_string(object, "name")?.unwrap_or_default(),
        None => String::new(),
    };
    let thinking_levels = match &object {
        Some(object) => match get_json(ctx, object, "thinkingLevels")? {
            Some(value) => Some(parse_json::<Vec<ModelThinkingLevel>>(
                ctx,
                value,
                "thinkingLevels",
            )?),
            None => None,
        },
        None => None,
    };
    let input = match &object {
        Some(object) => match get_json(ctx, object, "input")? {
            Some(value) => Some(parse_json::<Vec<ModelInputModality>>(ctx, value, "input")?),
            None => None,
        },
        None => None,
    };
    let context_window = match &object {
        Some(object) => object
            .get::<_, Option<Value<'js>>>("contextWindow")?
            .and_then(|value| value.as_number())
            .map(|value| value as u64),
        None => None,
    };
    let max_tokens = match &object {
        Some(object) => object
            .get::<_, Option<Value<'js>>>("maxTokens")?
            .and_then(|value| value.as_number())
            .map(|value| value as u64),
        None => None,
    };
    let route = match &object {
        Some(object) => match get_function(object, "route")? {
            Some(function) => js_route_fn(ctx, function, Some((*object).clone())),
            None => Arc::new(|_, _| {
                Box::pin(async { Err(VirtualModelRouteError::new("route is not a function")) })
                    as RouteFuture
            }),
        },
        None => Arc::new(|_, _| {
            Box::pin(async { Err(VirtualModelRouteError::new("route is not a function")) })
                as RouteFuture
        }),
    };
    Ok(ExtensionVirtualModel {
        provider,
        id,
        name,
        thinking_levels,
        context_window,
        max_tokens,
        input,
        route,
    })
}
