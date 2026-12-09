use std::sync::Arc;

use indexmap::IndexMap;
use kiana_ai::AssistantMessageEventStream;
use kiana_ai::types::{JsonValue, Model};
use kiana_ext_api::types::ProviderConfig;
use rquickjs::{Ctx, Function, Value};
use serde_json::json;

use crate::engine::EngineResult;

use super::host_object::throw_message;
use super::js_callbacks::{JsArg, JsCallback, JsCallbackError};
use super::js_values::{get_function, get_json, get_string, value_to_json};
use super::provider_oauth::provider_oauth_from_js;
use super::provider_stream::{
    end_js_stream_with_error, provider_stream_simple_from_js, pump_js_stream,
    simple_stream_options_arg, stream_options_arg,
};

/// JS `refreshModels(context)` → provider 模型列表。
fn provider_refresh_models_from_js<'js>(
    ctx: &Ctx<'js>,
    function: Function<'js>,
) -> kiana_ext_api::types::RefreshModelsFn {
    let callback = JsCallback::new(ctx, function);
    Arc::new(move |context: kiana_ai::models::RefreshModelsContext| {
        let callback = callback;
        let payload = json!({
            "credential": context.credential,
            "stored": context.stored,
            "allowNetwork": context.allow_network,
            "force": context.force,
            "baseUrl": context.base_url,
        });
        Box::pin(async move {
            let value = callback
                .call_async_send(vec![JsArg::Json(payload)])
                .await
                .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })?;
            serde_json::from_value::<Vec<kiana_ext_api::types::ProviderModelConfig>>(value)
                .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { Box::new(error) })
        })
    })
}

/// JS 图像生成实现（`images[api] = { generateImages(...) }`）。
struct JsProviderImages {
    callback: JsCallback,
}

#[async_trait::async_trait]
impl kiana_ai::models::ProviderImages for JsProviderImages {
    async fn generate_images(
        &self,
        model: &kiana_ai::types::Model,
        context: &kiana_ai::types::ImagesContext,
        options: Option<&kiana_ai::models::ImagesOptions>,
    ) -> kiana_ai::types::AssistantImages {
        let model_json = serde_json::to_value(model).unwrap_or(JsonValue::Null);
        let args = vec![
            JsArg::Json(model_json.clone()),
            JsArg::Json(serde_json::to_value(context).unwrap_or(JsonValue::Null)),
            stream_options_arg(options),
        ];
        match self.callback.call_async_send(args).await {
            Ok(value) => serde_json::from_value(value)
                .unwrap_or_else(|error| images_error_result(&model_json, error.to_string())),
            Err(error) => images_error_result(&model_json, error.message),
        }
    }
}

fn images_error_result(
    model_json: &JsonValue,
    message: String,
) -> kiana_ai::types::AssistantImages {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);
    serde_json::from_value(json!({
        "api": model_json.get("api").cloned().unwrap_or(JsonValue::Null),
        "provider": model_json.get("provider").cloned().unwrap_or(JsonValue::Null),
        "model": model_json.get("id").cloned().unwrap_or(JsonValue::Null),
        "output": [],
        "stopReason": "error",
        "errorMessage": message,
        "timestamp": timestamp,
    }))
    .unwrap_or_else(|_| {
        serde_json::from_value(json!({
            "api": "kiana-virtual",
            "provider": "unknown",
            "model": "unknown",
            "output": [],
            "stopReason": "error",
            "errorMessage": message,
            "timestamp": timestamp,
        }))
        .expect("minimal AssistantImages")
    })
}

/// JS 分类实现（`classifiers[api] = { classify(...) }`）。
struct JsProviderClassifier {
    callback: JsCallback,
}

#[async_trait::async_trait]
impl kiana_ai::models::ProviderClassifier for JsProviderClassifier {
    async fn classify(
        &self,
        model: &kiana_ai::types::Model,
        context: &kiana_ai::types::ClassifierContext,
        options: Option<&kiana_ai::models::ClassifierOptions>,
    ) -> kiana_ai::types::ClassifierResult {
        let model_json = serde_json::to_value(model).unwrap_or(JsonValue::Null);
        let args = vec![
            JsArg::Json(model_json.clone()),
            JsArg::Json(serde_json::to_value(context).unwrap_or(JsonValue::Null)),
            stream_options_arg(options),
        ];
        match self.callback.call_async_send(args).await {
            Ok(value) => serde_json::from_value(value)
                .unwrap_or_else(|error| classifier_error_result(&model_json, error.to_string())),
            Err(error) => classifier_error_result(&model_json, error.message),
        }
    }
}

fn classifier_error_result(
    model_json: &JsonValue,
    message: String,
) -> kiana_ai::types::ClassifierResult {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0);
    serde_json::from_value(json!({
        "api": model_json.get("api").cloned().unwrap_or(JsonValue::Null),
        "provider": model_json.get("provider").cloned().unwrap_or(JsonValue::Null),
        "model": model_json.get("id").cloned().unwrap_or(JsonValue::Null),
        "answers": {},
        "stopReason": "error",
        "errorMessage": message,
        "timestamp": timestamp,
    }))
    .unwrap_or_else(|_| {
        serde_json::from_value(json!({
            "api": "kiana-virtual",
            "provider": "unknown",
            "model": "unknown",
            "answers": {},
            "stopReason": "error",
            "errorMessage": message,
            "timestamp": timestamp,
        }))
        .expect("minimal ClassifierResult")
    })
}

/// JS 定义的**原生 provider 对象**（`kiana.registerProvider(provider)`）的 Rust 适配。
///
/// TS 直接把扩展给的 provider 对象放进 `pendingNativeProviderRegistrations`（bindCore 时
/// 交给 model registry）；Rust 的队列元素是 `Arc<dyn Provider>`，因此这里在注册时物化：
///
/// - `id` / `name` / `baseUrl` / `headers` 直接读取；
/// - `getModels()` 在注册时同步调用一次并缓存（`get_models` 允许在任意线程同步调用，
///   JS 引擎只在主线程可用，因此不保留实时回调）；
/// - `stream` / `streamSimple` 保留 `JsCallback`，经 [`pump_js_stream`] 驱动（与本文件对
///   `ProviderConfig.streamSimple` 的桥一致）；
/// - `auth` 固定为 `ProviderAuth::default()`：扩展自带的 auth 方法（OAuth/API-key 交互）
///   属于 kiana-ai 绑定单元的桥接范围；依赖 auth 回调的原生 provider 暂不解析凭据。
struct JsNativeProvider {
    id: String,
    name: String,
    base_url: Option<String>,
    headers: Option<kiana_ai::types::ProviderHeaders>,
    auth: kiana_ai::auth::types::ProviderAuth,
    models: Vec<Model>,
    stream: Option<JsCallback>,
    stream_simple: Option<JsCallback>,
}

fn native_js_stream(
    callback: Option<JsCallback>,
    args: Vec<JsArg>,
    model: &kiana_ai::types::Model,
    method: &'static str,
) -> AssistantMessageEventStream {
    let stream = AssistantMessageEventStream::new();
    let output = stream.clone();
    let model = model.clone();
    match callback {
        Some(callback) => {
            tokio::task::spawn_local(async move {
                pump_js_stream(output, callback, args, model).await;
            });
        }
        None => {
            tokio::task::spawn_local(async move {
                end_js_stream_with_error(
                    &output,
                    &model,
                    JsCallbackError {
                        name: "Error".to_string(),
                        message: format!("provider does not implement {method}"),
                    },
                );
            });
        }
    }
    stream
}

impl kiana_ai::models::Provider for JsNativeProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn base_url(&self) -> Option<&str> {
        self.base_url.as_deref()
    }

    fn headers(&self) -> Option<&kiana_ai::types::ProviderHeaders> {
        self.headers.as_ref()
    }

    fn auth(&self) -> &kiana_ai::auth::types::ProviderAuth {
        &self.auth
    }

    fn get_models(&self) -> Vec<Model> {
        self.models.clone()
    }

    fn stream(
        &self,
        model: &Model,
        context: &kiana_ai::types::TranscriptContext,
        options: kiana_ai::types::StreamOptions,
    ) -> AssistantMessageEventStream {
        let args = vec![
            JsArg::Json(serde_json::to_value(model).unwrap_or(JsonValue::Null)),
            JsArg::Json(serde_json::to_value(context).unwrap_or(JsonValue::Null)),
            stream_options_arg(Some(&options)),
        ];
        native_js_stream(self.stream, args, model, "stream")
    }

    fn stream_simple(
        &self,
        model: &Model,
        context: &kiana_ai::types::TranscriptContext,
        options: kiana_ai::types::SimpleStreamOptions,
    ) -> AssistantMessageEventStream {
        let args = vec![
            JsArg::Json(serde_json::to_value(model).unwrap_or(JsonValue::Null)),
            JsArg::Json(serde_json::to_value(context).unwrap_or(JsonValue::Null)),
            simple_stream_options_arg(options),
        ];
        native_js_stream(self.stream_simple, args, model, "streamSimple")
    }
}

/// JS provider 对象 → [`JsNativeProvider`]。
pub(crate) fn native_provider_from_js<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> EngineResult<Arc<dyn kiana_ai::models::Provider>> {
    let object = match value.as_object() {
        Some(object) => object,
        None => {
            return throw_message(ctx, "registerProvider(provider) requires a provider object");
        }
    };
    let id = get_string(object, "id")?.unwrap_or_default();
    let name = get_string(object, "name")?.unwrap_or_else(|| id.clone());
    let base_url = get_string(object, "baseUrl")?;
    let headers = match get_json(ctx, object, "headers")? {
        Some(JsonValue::Object(map)) => Some(IndexMap::from_iter(map.into_iter().filter_map(
            |(key, value)| match value {
                JsonValue::String(text) => Some((key, Some(text))),
                JsonValue::Null => Some((key, None)),
                _ => None,
            },
        ))),
        _ => None,
    };
    // `getModels()` / `getAllModels()`：注册时同步取一次（此时仍在 JS 事务里）。
    // TS 以 provider 对象为 `this` 调用（`provider.getModels()`）；扩展常把数据挂在
    // 对象上（`getModels() { return this.models; }`），未绑定的调用会得到
    // `this=undefined` 并抛 TypeError。
    let models = match get_function(object, "getModels")? {
        Some(function) => {
            match function.call::<_, Value<'js>>((rquickjs::function::This(object.clone()),)) {
                Ok(value) => value_to_json(ctx, value)
                    .ok()
                    .and_then(|json| serde_json::from_value::<Vec<Model>>(json).ok())
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        }
        None => Vec::new(),
    };
    let stream = get_function(object, "stream")?
        .map(|function| JsCallback::new_with_this(ctx, function, object.clone().into_value()));
    let stream_simple = get_function(object, "streamSimple")?
        .map(|function| JsCallback::new_with_this(ctx, function, object.clone().into_value()));
    Ok(Arc::new(JsNativeProvider {
        id,
        name,
        base_url,
        headers,
        auth: kiana_ai::auth::types::ProviderAuth::default(),
        models,
        stream,
        stream_simple,
    }))
}

/// `images` / `classifiers` 映射 → Rust 实现表。
fn provider_impl_map<'js, T: ?Sized>(
    ctx: &Ctx<'js>,
    value: Option<Value<'js>>,
    method: &str,
    wrap: impl Fn(JsCallback) -> Arc<T>,
) -> EngineResult<Option<IndexMap<String, Arc<T>>>> {
    let Some(value) = value.filter(|value| value.is_object()) else {
        return Ok(None);
    };
    let object = value.as_object().expect("checked object");
    let mut map = IndexMap::new();
    for key in object.keys::<String>() {
        let key = key?;
        let entry: Value<'js> = object.get(key.as_str())?;
        let Some(entry) = entry.as_object() else {
            continue;
        };
        let Some(function) = get_function(entry, method)? else {
            continue;
        };
        map.insert(key, wrap(JsCallback::new(ctx, function)));
    }
    Ok(Some(map))
}

/// JS `ProviderConfig` → [`ProviderConfig`]。
///
/// `models` 的解析是**延迟校验**的一部分：TS 在加载期只保存原始配置，校验发生在
/// `runner.bindCore` 的冲刷循环（抛错只产生一条扩展错误，扩展保持已加载）。Rust 的
/// `ProviderConfig` 是类型化的，无法携带原始对象，因此解析失败时返回
/// `(config, Some(message))`，由调用方记录到
/// [`RuntimeShared::provider_config_errors`](super::RuntimeShared::provider_config_errors) 并
/// 跳过该注册（效果等同于 bind 时抛错、provider 未注册）。
pub(crate) fn provider_config_from_js<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
) -> EngineResult<(ProviderConfig, Option<String>)> {
    let object = match value.as_object() {
        Some(object) => object,
        None => return throw_message(ctx, "Provider config is required when registering by name"),
    };
    let headers = match get_json(ctx, object, "headers")? {
        Some(JsonValue::Object(map)) => Some(IndexMap::from_iter(
            map.into_iter()
                .filter_map(|(key, value)| value.as_str().map(|text| (key, text.to_string()))),
        )),
        _ => None,
    };
    let (models, models_error) = match get_json(ctx, object, "models")? {
        Some(value) => {
            match serde_json::from_value::<Vec<kiana_ext_api::types::ProviderModelConfig>>(value) {
                Ok(models) => (Some(models), None),
                Err(error) => (None, Some(format!("invalid models: {error}"))),
            }
        }
        None => (None, None),
    };
    let api = get_string(object, "api")?;
    let stream_simple = get_function(object, "streamSimple")?
        .map(|function| provider_stream_simple_from_js(ctx, function));
    let refresh_models = get_function(object, "refreshModels")?
        .map(|function| provider_refresh_models_from_js(ctx, function));
    let images = provider_impl_map(
        ctx,
        object.get::<_, Option<Value<'js>>>("images")?,
        "generateImages",
        |callback| {
            Arc::new(JsProviderImages { callback }) as Arc<dyn kiana_ai::models::ProviderImages>
        },
    )?;
    let classifiers = provider_impl_map(
        ctx,
        object.get::<_, Option<Value<'js>>>("classifiers")?,
        "classify",
        |callback| {
            Arc::new(JsProviderClassifier { callback })
                as Arc<dyn kiana_ai::models::ProviderClassifier>
        },
    )?;
    let oauth = match object.get::<_, Option<Value<'js>>>("oauth")? {
        Some(value) if !value.is_undefined() && !value.is_null() => {
            Some(provider_oauth_from_js(ctx, value)?)
        }
        _ => None,
    };
    Ok((
        ProviderConfig {
            name: get_string(object, "name")?,
            base_url: get_string(object, "baseUrl")?,
            api_key: get_string(object, "apiKey")?,
            api,
            stream_simple,
            images,
            classifiers,
            headers,
            auth_header: match object.get::<_, Option<Value<'js>>>("authHeader")? {
                Some(value) => value.as_bool(),
                None => None,
            },
            models,
            refresh_models,
            oauth,
        },
        models_error,
    ))
}
