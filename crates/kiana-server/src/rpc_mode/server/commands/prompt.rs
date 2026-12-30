//! Validates and dispatches prompt, steering, and queued-input commands.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kiana_ai::types::{ImageContent, ImageKind};
use kiana_ext_api::events::{InputSource, StreamingBehavior};
use kiana_session::agent_session::{PromptDisposition, PromptOptions, QueuedInputDisposition};
use serde_json::{Map, Value};

use crate::legacy_output::{NullishReceiver, property_access_error};
use crate::rpc_mode::js_values::{
    command_field, is_truthy, js_number_string, required_text_field, text_field_type_error,
};
use crate::rpc_mode::wire::error_response;

use super::{AgentSessionFacade, RpcResponse, RpcServer, lock, success_response};

impl RpcServer {
    pub(super) fn spawn_prompt(
        self: &Arc<Self>,
        session: Arc<dyn AgentSessionFacade>,
        command: &Value,
        id: Option<Value>,
    ) {
        // TS 把**原始** `command.message` / `command.images` 交给 `session.prompt()`；
        // 非字符串 `text` 在 `text.startsWith(...)` 上抛出，畸形 `images` 在
        // `_normalizePromptImages` 的迭代/`Buffer.from`/`mimeType.split` 上抛出，
        // 都被 `.catch` 捕获（响应仍是 `prompt` 错误、不会启动 run）。
        // 因此在 spawn 的任务里校验，让 `handleCommand()` 正常返回 `undefined`
        // （随后 `checkShutdownRequested()` 仍会执行，关停请求不会被丢弃）。
        let message = command_field(command, "message").cloned();
        let images = prompt_images_from(command);
        let streaming_behavior = streaming_behavior_from(command);
        let preflight_succeeded = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&preflight_succeeded);
        let server = Arc::clone(self);
        let preflight_server = Arc::clone(self);
        let response_id = id.clone();
        let prompt_task = tokio::task::spawn_local(async move {
            let message = match message {
                Some(Value::String(text)) => text,
                other => {
                    server.output(&error_response(
                        id,
                        Some(Value::String("prompt".to_string())),
                        Some(text_field_type_error(other.as_ref(), "text", "startsWith")),
                    ));
                    return;
                }
            };
            let images = match images {
                Ok(images) => images,
                Err(error) => {
                    server.output(&error_response(
                        id,
                        Some(Value::String("prompt".to_string())),
                        Some(error),
                    ));
                    return;
                }
            };
            let options = PromptOptions {
                expand_prompt_templates: None,
                images,
                streaming_behavior,
                source: Some(InputSource::Rpc),
                preflight_result: Some(Arc::new(move |disposition: PromptDisposition| {
                    flag.store(true, Ordering::SeqCst);
                    preflight_server.output(&success_response(
                        response_id.clone(),
                        "prompt",
                        Some(disposition_data(disposition)),
                    ));
                })),
            };
            let prompt = session.prompt(message, options);
            let result = match (session.agent(), id.as_ref().and_then(Value::as_str)) {
                (Some(agent), Some(request_id)) => agent.with_prompt_id(request_id, prompt).await,
                _ => prompt.await,
            };
            if let Err(error) = result
                && !preflight_succeeded.load(Ordering::SeqCst)
            {
                server.output(&error_response(
                    id,
                    Some(Value::String("prompt".to_string())),
                    Some(error.to_string()),
                ));
            }
        });
        // 与 `spawn_line` 一样登记任务：EOF/关停后 `abort_line_tasks()` 要能取消
        // 在途的 prompt，否则它会在 `run_with_input` 返回后继续向 stdout 写记录。
        {
            let mut tasks = lock(&self.line_tasks);
            tasks.retain(|task| !task.is_finished());
            tasks.push(prompt_task);
        }
    }
}

pub(super) async fn steer(
    session: &dyn AgentSessionFacade,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let message = required_text_field(command, "message", "text", "startsWith")?;
    let images = queued_images_from(command)?;
    let disposition = session
        .steer(message, images, Some(InputSource::Rpc))
        .await
        .map_err(|error| error.to_string())?;
    Ok(Some(success_response(
        id,
        "steer",
        Some(queued_disposition_data(disposition)),
    )))
}

pub(super) async fn follow_up(
    session: &dyn AgentSessionFacade,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let message = required_text_field(command, "message", "text", "startsWith")?;
    let images = queued_images_from(command)?;
    let disposition = session
        .follow_up(message, images, Some(InputSource::Rpc))
        .await
        .map_err(|error| error.to_string())?;
    Ok(Some(success_response(
        id,
        "follow_up",
        Some(queued_disposition_data(disposition)),
    )))
}

pub(super) fn clear_queue(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let (steering, follow_up) = session.clear_queue();
    let mut data = Map::new();
    data.insert("steering".to_string(), string_array(&steering));
    data.insert("followUp".to_string(), string_array(&follow_up));
    Ok(Some(success_response(
        id,
        "clear_queue",
        Some(Value::Object(data)),
    )))
}

/// Node `Buffer.from(value, "base64")` 对不可接受首参抛出的 TypeError 文本。
const BUFFER_FROM_PREFIX: &str = "The first argument must be of type string or an instance of \
Buffer, ArrayBuffer, or Array or an Array-like Object. ";

/// `Buffer.from(<data>, "base64")` 的 TypeError；`None` = 属性缺失（JS `undefined`）。
///
/// 返回 `None` 表示该值可被 `Buffer.from` 接受（字符串按 base64 解码、数组按字节截断），
/// 调用方继续执行 `processImage`（`mimeType.split(...)`）那一步。
fn buffer_argument_error(data: Option<&Value>) -> Option<String> {
    let suffix = match data {
        None => "Received undefined".to_string(),
        Some(Value::Null) => "Received null".to_string(),
        Some(Value::Bool(value)) => format!("Received type boolean ({value})"),
        Some(Value::Number(number)) => {
            // Node 的错误文本对 -0 保留负号（`String(-0)` 会丢掉）。
            let text = match number.as_f64() {
                Some(value) if value == 0.0 && value.is_sign_negative() => "-0".to_string(),
                Some(value) => js_number_string(value),
                None => number.to_string(),
            };
            format!("Received type number ({text})")
        }
        Some(Value::Object(_)) => "Received an instance of Object".to_string(),
        // 字符串与数组都是 `Buffer.from` 的合法输入。
        Some(Value::String(_)) | Some(Value::Array(_)) => return None,
    };
    Some(format!("{BUFFER_FROM_PREFIX}{suffix}"))
}

/// `_normalizePromptImages(images)`：把 RPC 的原始 `images` 转成 [`ImageContent`]，
/// 并在 TS 会抛错的地方返回**逐字**的 `Error.message`（由调用方通过错误响应写出）。
///
/// TS 的循环是 `for (const image of images) { processImage(Buffer.from(image.data, "base64"),
/// image.mimeType, ...) }`：
///
/// - falsy（`undefined`/`null`/`false`/`0`/`""`）-> 空数组；
/// - 真值但不可迭代（对象、非零数字、`true`）-> `images is not iterable`（V8 用变量名）；
/// - 非空字符串可迭代，但每个元素是单字符串、`.data` 为 `undefined` -> Buffer TypeError；
/// - 元素为 `null` 时 `.data` 访问先抛 `Cannot read properties of null (reading 'data')`；
/// - 元素 `data` 不是字符串/数组 -> Buffer TypeError；`data` 是字符串后 `mimeType` 必须
///   是字符串，否则 `baseMimeType()` 的 `.split` 抛 TypeError。
///
/// `data` 是数组（`Buffer.from(array)` 合法）时 TS 会把它当字节序列处理；Rust 的
/// [`ImageContent::data`] 只能是 base64 字符串，无法承载，故跳过该元素（TS 侧通常落到
/// “Image omitted” 提示）。`type` 字段 TS 从不校验，这里同样忽略并统一写成 `"image"`。
fn prompt_images_from(command: &Value) -> Result<Option<Vec<ImageContent>>, String> {
    let Some(images) = command_field(command, "images") else {
        return Ok(None);
    };
    if !is_truthy(Some(images)) {
        return Ok(None);
    }
    match images {
        Value::Array(items) => {
            let mut normalized = Vec::new();
            for item in items {
                if let Some(image) = normalize_prompt_image(item)? {
                    normalized.push(image);
                }
            }
            Ok(Some(normalized))
        }
        // 非空字符串会被逐码点迭代；首个字符的 `.data` 是 undefined。
        Value::String(_) => Err(buffer_argument_error(None).expect("undefined is rejected")),
        _ => Err("images is not iterable".to_string()),
    }
}

/// `_normalizePromptImages` 循环体里的单个元素。
fn normalize_prompt_image(item: &Value) -> Result<Option<ImageContent>, String> {
    let Some(object) = item.as_object() else {
        if item.is_null() {
            return Err(property_access_error(NullishReceiver::Null, "data"));
        }
        return Err(buffer_argument_error(None).expect("undefined is rejected"));
    };
    match object.get("data") {
        Some(Value::String(_)) | Some(Value::Array(_)) => {}
        other => return Err(buffer_argument_error(other).expect("value is rejected")),
    }
    match object.get("mimeType") {
        Some(Value::String(_)) => {}
        None => return Err(property_access_error(NullishReceiver::Undefined, "split")),
        Some(Value::Null) => return Err(property_access_error(NullishReceiver::Null, "split")),
        Some(_) => return Err("mimeType.split is not a function".to_string()),
    }
    match (object.get("data"), object.get("mimeType")) {
        (Some(Value::String(data)), Some(Value::String(mime_type))) => Ok(Some(ImageContent {
            kind_image: ImageKind::Image,
            data: data.clone(),
            mime_type: mime_type.clone(),
        })),
        // `data` 是数组：Buffer 接受，但 Rust 的 base64 字符串无法承载。
        _ => Ok(None),
    }
}

/// `steer` / `follow_up` 的 `images`：TS 只做 `content.push(...images)`，不校验元素。
///
/// - falsy -> `None`；
/// - 真值但不可迭代 -> `Spread syntax requires ...iterable[Symbol.iterator] to be a function`；
/// - 数组 -> 保留能表示为 [`ImageContent`] 的元素（TS 把原始元素塞进消息 content，
///   非图片元素无法用 Rust 的消息类型承载）；
/// - 字符串可迭代（逐字符），Rust 无法承载这些字符，按无图片处理。
fn queued_images_from(command: &Value) -> Result<Option<Vec<ImageContent>>, String> {
    let Some(images) = command_field(command, "images") else {
        return Ok(None);
    };
    if !is_truthy(Some(images)) {
        return Ok(None);
    }
    match images {
        Value::Array(items) => Ok(Some(
            items
                .iter()
                .filter_map(|item| {
                    let object = item.as_object()?;
                    let data = object.get("data")?.as_str()?;
                    let mime_type = object.get("mimeType")?.as_str()?;
                    Some(ImageContent {
                        kind_image: ImageKind::Image,
                        data: data.to_string(),
                        mime_type: mime_type.to_string(),
                    })
                })
                .collect(),
        )),
        Value::String(_) => Ok(None),
        _ => {
            Err("Spread syntax requires ...iterable[Symbol.iterator] to be a function".to_string())
        }
    }
}

/// `streamingBehavior`：falsy -> `None`；`"followUp"` -> follow-up；其它真值 -> steer。
fn streaming_behavior_from(command: &Value) -> Option<StreamingBehavior> {
    match command_field(command, "streamingBehavior") {
        Some(Value::String(value)) if value == "followUp" => Some(StreamingBehavior::FollowUp),
        Some(value) if is_truthy(Some(value)) => Some(StreamingBehavior::Steer),
        _ => None,
    }
}

fn string_array(values: &[String]) -> Value {
    Value::Array(values.iter().cloned().map(Value::String).collect())
}

fn disposition_data(disposition: PromptDisposition) -> Value {
    let text = match disposition {
        PromptDisposition::Handled => "handled",
        PromptDisposition::Queued => "queued",
        PromptDisposition::Started => "started",
    };
    let mut data = Map::new();
    data.insert("disposition".to_string(), Value::String(text.to_string()));
    Value::Object(data)
}

fn queued_disposition_data(disposition: QueuedInputDisposition) -> Value {
    let text = match disposition {
        QueuedInputDisposition::Handled => "handled",
        QueuedInputDisposition::Queued => "queued",
    };
    let mut data = Map::new();
    data.insert("disposition".to_string(), Value::String(text.to_string()));
    Value::Object(data)
}
