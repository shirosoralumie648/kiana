//! 将 Bedrock 的 HTTP 错误、异常帧和本地失败转换为调用方可用的诊断，限制附带文本的长度。

use super::event_stream::DESERIALIZATION_ERROR_HINT;
use crate::types::{AssistantMessage, AssistantMessageDiagnostic, JsonObject};
use crate::utils::diagnostics::append_assistant_message_diagnostic;
use crate::utils::error_body::{
    ProviderErrorFields, ProviderErrorValue, ResponseBody, normalize_provider_error,
};
use indexmap::IndexMap;
use serde_json::{Map, Value};

// ---------------------------------------------------------------------------
// 错误
// ---------------------------------------------------------------------------

/// `MAX_BEDROCK_DIAGNOSTIC_VALUE_CHARS`。
///
/// 诊断里 requestId 这类值的长度上限，单位是 UTF-16 码元（与 JS `string.length` 一致），
/// 超过就当作缺失，避免把超长/异常值写进消息诊断。
const MAX_BEDROCK_DIAGNOSTIC_VALUE_CHARS: usize = 200;
/// `BEDROCK_DATA_RETENTION_DOCS_URL`。
///
/// 错误文本包含 “data retention mode” 时附带的官方文档链接。
const BEDROCK_DATA_RETENTION_DOCS_URL: &str =
    "https://docs.aws.amazon.com/bedrock/latest/userguide/data-retention.html";

/// `BEDROCK_ERROR_PREFIXES`。
///
/// 把 modeled 的异常 `name` 映射成面向用户的英文前缀（`ThrottlingException` →
/// “Throttling error”）。未知名字原样作为前缀；这个映射只影响展示文本，不影响诊断里的
/// `errorCode`。
fn bedrock_error_prefix(name: &str) -> Option<&'static str> {
    match name {
        "InternalServerException" => Some("Internal server error"),
        "ModelStreamErrorException" => Some("Model stream error"),
        "ValidationException" => Some("Validation error"),
        "ThrottlingException" => Some("Throttling error"),
        "ServiceUnavailableException" => Some("Service unavailable"),
        _ => None,
    }
}

/// Bedrock `$metadata` 的可观察字段。
///
/// 两个字段都对应 SDK 错误对象上的 `$metadata`；`http_status_code` 用 `f64` 是为了
/// 保留 JS number 的语义（诊断与比较都按 number 处理）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BedrockErrorMetadata {
    /// HTTP 状态码；流内解析出的服务异常没有真实响应，保持 `None`。
    pub http_status_code: Option<f64>,
    /// 服务端请求 id，来自 `x-amzn-requestid` 响应头（或非 2xx 的响应头）。
    pub request_id: Option<String>,
}

/// 流内/请求阶段的失败形态。
///
/// 对应 TS 里可能被 `throw` 的几类值：SDK 的 `BedrockRuntimeServiceException`、
/// 普通 `Error`（含 `SyntaxError`）、流内直接抛出的裸对象，以及中止。保留下这些
/// 形状才能复刻错误文本、诊断字段与可重试判定；转成统一的 `AiError` 无法直接保留
/// `$metadata` 与这些分类信息（重试依赖 name/status）。
#[derive(Debug, Clone, PartialEq)]
pub enum BedrockFailure {
    /// `BedrockRuntimeServiceException`（HTTP 非 2xx 或 modeled 服务错误）。
    Service {
        /// modeled 异常名（PascalCase，如 `ThrottlingException`）。
        name: String,
        /// 异常对象上的 message。
        message: String,
        /// HTTP 状态码与 requestId；流内异常没有真实响应时是默认值。
        metadata: BedrockErrorMetadata,
        /// `$response.body` 的字符串形态（SDK 未把它折进 message 时用于展示）。
        body: Option<String>,
    },
    /// 真实的 `Error`（非 ServiceException），`name` 可能是 `:error-code`。
    Named {
        /// 普通 Error 的 name；流内 `error` 帧取 `:error-code`，JSON 解析失败是
        /// `SyntaxError`。
        name: String,
        /// 错误文本。
        message: String,
        /// 普通 Error 通常没有；反序列化失败路径会补 `status = 200` 与 requestId。
        metadata: Option<BedrockErrorMetadata>,
        /// 响应正文（非 2xx 的 REST JSON 错误体里取出）。
        body: Option<String>,
    },
    /// 流内裸对象（modeled mid-stream exception）。
    ///
    /// TS 的 `throw item.throttlingException` 抛的是普通对象；`message` 是
    /// `JSON.stringify(value)` 的结果。没有 name/status，因此不参与重试分类，
    /// 也不会产生 `errorCode` 诊断。
    Value { message: String },
    /// 中止。
    Aborted(String),
}

impl BedrockFailure {
    /// 构造普通 `Error`（没有 `$metadata`，不会带 body/status）。
    pub fn named(name: impl Into<String>, message: impl Into<String>) -> Self {
        BedrockFailure::Named {
            name: name.into(),
            message: message.into(),
            metadata: None,
            body: None,
        }
    }

    /// 返回底层的 message 文本。
    ///
    /// `Value` 变体返回 stringify 后的 JSON。重试分类里的 `"Signature expired"`
    /// 判断与最终展示都依赖它。
    pub fn message(&self) -> String {
        match self {
            BedrockFailure::Service { message, .. }
            | BedrockFailure::Named { message, .. }
            | BedrockFailure::Value { message }
            | BedrockFailure::Aborted(message) => message.clone(),
        }
    }

    // 只有 Service/Named 可能带元数据；Value/Aborted 没有。
    pub(super) fn metadata(&self) -> Option<&BedrockErrorMetadata> {
        match self {
            BedrockFailure::Service { metadata, .. } => Some(metadata),
            BedrockFailure::Named { metadata, .. } => metadata.as_ref(),
            _ => None,
        }
    }

    // 只有 Service/Named 有 error name；重试分类与 errorCode 诊断依赖它。
    pub(super) fn name(&self) -> Option<&str> {
        match self {
            BedrockFailure::Service { name, .. } | BedrockFailure::Named { name, .. } => Some(name),
            _ => None,
        }
    }

    // 服务异常决定 formatBedrockError 是否追加 "<友好前缀>: "。
    pub(super) fn is_service_exception(&self) -> bool {
        matches!(self, BedrockFailure::Service { .. })
    }

    // 中止不参与重试，也不追加诊断。
    pub(super) fn is_aborted(&self) -> bool {
        matches!(self, BedrockFailure::Aborted(_))
    }
}

/// `normalizeDiagnosticValue(value)`。
///
/// 诊断字段的清洗：`None`、空串或纯空白 → `None`；按 JS `trim` 去空白；UTF-16 码元数
/// 超过 `MAX_BEDROCK_DIAGNOSTIC_VALUE_CHARS` → `None`。用码元而不是字符数，是为了与
/// JS `string.length` 一致（非 BMP 字符算 2）。
pub fn normalize_diagnostic_value(value: Option<&str>) -> Option<String> {
    let value = value?;
    let trimmed = kiana_json::js_string::js_trim(value);
    if trimmed.is_empty() || trimmed.encode_utf16().count() > MAX_BEDROCK_DIAGNOSTIC_VALUE_CHARS {
        return None;
    }
    Some(trimmed.to_string())
}

/// `extractBedrockErrorCode(error)`。
///
/// 只有 name 以 `Exception` 结尾的失败才算“错误码”（SDK 的 modeled 异常）；传输类
/// 名字（`TimeoutError`、`Error`、`SyntaxError`）不算，避免诊断里出现误导性的
/// errorCode。结果再经 [`normalize_diagnostic_value`] 清洗。
fn extract_bedrock_error_code(failure: &BedrockFailure) -> Option<String> {
    let name = failure.name()?;
    if !name.ends_with("Exception") {
        return None;
    }
    normalize_diagnostic_value(Some(name))
}

/// `formatBedrockError(error)`。
///
/// 生成写进 `AssistantMessage::error_message` 的展示文本：
///
/// 1. 把失败形态转成 `ProviderErrorFields`（Service 带 status/body，Named 带可能的
///    metadata/body），再交给 `normalize_provider_error` 得到统一的 message/status/body。
/// 2. 若 message 本身不含 body、而 status 与 body 都有值，则拼成
///    `"<status>: <body>"`（status 按 JS 数字转字符串，`400.0` 输出 `400`）。
/// 3. 文本含 “data retention mode”（大小写不敏感）时追加官方文档链接。
/// 4. Service 异常加友好前缀（见 `bedrock_error_prefix`）；普通 `Error`（包括
///    `SyntaxError`）不加前缀。
///
/// 这段文本同时参与上层的可重试判定，不要随意改动格式。
pub fn format_bedrock_error(failure: &BedrockFailure) -> String {
    let fields = match failure {
        BedrockFailure::Service {
            message,
            metadata,
            body,
            ..
        } => ProviderErrorFields {
            message: message.clone(),
            metadata_status_code: metadata.http_status_code,
            response_body: body
                .clone()
                .map(ResponseBody::Text)
                .or(Some(ResponseBody::Stream)),
            ..Default::default()
        },
        BedrockFailure::Named {
            message,
            metadata,
            body,
            ..
        } => ProviderErrorFields {
            message: message.clone(),
            metadata_status_code: metadata.as_ref().and_then(|m| m.http_status_code),
            response_body: body.clone().map(ResponseBody::Text),
            ..Default::default()
        },
        other => ProviderErrorFields {
            message: other.message(),
            ..Default::default()
        },
    };
    let norm = normalize_provider_error(&ProviderErrorValue::Error(fields));
    let core = match (norm.message_carries_body, norm.status, norm.body.as_deref()) {
        (false, Some(status), Some(body)) => {
            format!(
                "{}: {}",
                kiana_json::js_num::to_radix_string(status, 10),
                body
            )
        }
        _ => norm.message.clone(),
    };
    let data_retention_hint = if core.to_lowercase().contains("data retention mode") {
        format!(" See {BEDROCK_DATA_RETENTION_DOCS_URL} for supported data retention modes.")
    } else {
        String::new()
    };
    if failure.is_service_exception() {
        let name = failure.name().unwrap_or("Unknown");
        let prefix = bedrock_error_prefix(name).unwrap_or(name);
        format!("{prefix}: {core}{data_retention_hint}")
    } else {
        format!("{core}{data_retention_hint}")
    }
}

/// `appendBedrockFailureDiagnostic(output, error, fallbackRequestId)`。
///
/// 往消息诊断里追加一条 `kind = "bedrock_response_failure"` 的记录，details 只包含
/// 可得的字段：
///
/// - `status`：HTTP 状态码；
/// - `errorCode`：name 以 `Exception` 结尾时的 name；
/// - `requestId`：优先错误自身的 `$metadata.requestId`，其次调用方给的
///   `fallback_request_id`（响应头里的 `x-amzn-requestid`）。
///
/// 三个字段都拿不到时直接返回，不产生空诊断。只在最终 `stop_reason == error` 时调用
/// （aborted 不追加），见 `finish_stream_error`。
pub fn append_bedrock_failure_diagnostic(
    output: &mut AssistantMessage,
    failure: &BedrockFailure,
    fallback_request_id: Option<&str>,
) {
    let mut details = JsonObject::new();
    if let Some(metadata) = failure.metadata()
        && let Some(status) = metadata.http_status_code
    {
        details.insert("status".into(), status_json(status));
    }
    if let Some(error_code) = extract_bedrock_error_code(failure) {
        details.insert("errorCode".into(), Value::String(error_code));
    }
    let request_id = failure
        .metadata()
        .and_then(|metadata| normalize_diagnostic_value(metadata.request_id.as_deref()))
        .or_else(|| fallback_request_id.map(str::to_string));
    if let Some(request_id) = request_id {
        details.insert("requestId".into(), Value::String(request_id));
    }
    if details.is_empty() {
        return;
    }
    append_assistant_message_diagnostic(
        output,
        AssistantMessageDiagnostic {
            kind: "bedrock_response_failure".into(),
            timestamp: now_unix_ms(),
            error: None,
            details: Some(details),
        },
    );
}

/// 整数值的 f64 用整数 JSON 表示（`serde_json` 的 `Number` 区分 400 与 400.0）。
///
/// 诊断 details 最终会被序列化成 JSON，TS 的 `JSON.stringify(400)` 输出 `400`；
/// 若这里保留 400.0，输出会变成 `400.0`，与 TS 的可观察结果不一致。
fn status_json(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        Value::from(value as i64)
    } else {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

/// 当前 Unix 时间戳（毫秒）。时钟早于 epoch 或系统错误时返回 0。
pub(super) fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// 非 2xx：`AwsRestJsonProtocol#deserializeResponse` + `handleError` + `decorateServiceException`。
///
/// 步骤：空 body 不解析；否则按 JSON 解析（失败则返回带反序列化提示的 `SyntaxError`，
/// 不是服务异常）。错误码依次从 `x-amzn-errortype`、body 的 `code`、body 的 `__type`
/// 提取；message 按 `message || Message || "UnknownError"` 取。响应 JSON 的 `body`/
/// `error` 字段会被复制到失败对象上，供 [`format_bedrock_error`] 展示。
pub(super) fn non_2xx_failure(
    status: u16,
    headers: &IndexMap<String, String>,
    body_text: &str,
) -> BedrockFailure {
    let metadata = BedrockErrorMetadata {
        http_status_code: Some(status as f64),
        request_id: find_header(headers, "x-amzn-requestid"),
    };
    // 空 body 不解析（`deserializer.read(15, bytes)` 仅在 `bytes.byteLength > 0` 时执行）。
    let parsed = if body_text.is_empty() {
        Value::Object(Map::new())
    } else {
        match kiana_json::js_parse::parse(body_text) {
            Ok(parsed) => parsed,
            Err(error) => {
                // JSON.parse 的 SyntaxError 不是 ErrorCtor 实例：`formatBedrockError` 不加前缀。
                return BedrockFailure::Named {
                    name: "SyntaxError".into(),
                    message: format!("{}{DESERIALIZATION_ERROR_HINT}", error.message),
                    metadata: Some(metadata),
                    body: None,
                };
            }
        }
    };
    let object = parsed.as_object();
    let name = rest_json_error_code(headers, object).unwrap_or_else(|| "Unknown".into());
    // `decorateServiceException(exception, dataObject)` 把响应 JSON 的 `body`/`error`
    // 字段复制到异常对象上；normalizeProviderError 从那里取 body（`$response.body` 是流）。
    // decorateServiceException 会把响应 JSON 的 body/error 字段挂到异常上。
    let body = object
        .and_then(|object| object.get("body"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            object
                .and_then(|object| object.get("error"))
                .filter(|value| is_plain_non_empty_object(value))
                .map(kiana_json::js_object::stringify)
        });
    BedrockFailure::Service {
        name,
        message: response_error_message(object),
        metadata,
        body,
    }
}

/// `loadRestJsonErrorCode`：header → body `code` → body `__type`。
fn rest_json_error_code(
    headers: &IndexMap<String, String>,
    object: Option<&Map<String, Value>>,
) -> Option<String> {
    if let Some(value) = find_header(headers, "x-amzn-errortype") {
        return Some(sanitize_error_code(&value));
    }
    let object = object?;
    if let Some((_, value)) = object
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("code"))
        && !value.is_null()
    {
        return Some(sanitize_error_code(
            &crate::api::google_shared::js_string_of_value(Some(value)),
        ));
    }
    let value = object.get("__type").filter(|value| !value.is_null())?;
    Some(sanitize_error_code(
        &crate::api::google_shared::js_string_of_value(Some(value)),
    ))
}

/// `sanitizeErrorCode`：先按 `,`，再按 `:`，最后按 `#` 截断。
///
/// 前两个分隔符取**之前**的部分（去掉 `Error,foo` / `ns:Error` 的后缀）；`#` 取
/// **之后**的部分（`ns#Error` → `Error`），与 TS 的 `split("#")[1]` 一致。
fn sanitize_error_code(raw: &str) -> String {
    let mut clean = raw;
    if let Some((head, _)) = clean.split_once(',') {
        clean = head;
    }
    if let Some((head, _)) = clean.split_once(':') {
        clean = head;
    }
    if let Some(tail) = clean.split('#').nth(1) {
        clean = tail;
    }
    clean.to_string()
}

/// `findKey(headers, name)`（大小写不敏感）。
pub(super) fn find_header(headers: &IndexMap<String, String>, name: &str) -> Option<String> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

/// `decorateServiceException` 的最终 message：`message || Message || "UnknownError"`。
///
/// “或”是 JS 的 truthiness：`null`、空串、`0`、`false` 都算缺失，继续回落到下一个
/// 候选；只有两个候选都不可用时才用 `"UnknownError"`。
fn response_error_message(object: Option<&Map<String, Value>>) -> String {
    let message = object.and_then(|object| object.get("message"));
    let big_message = object.and_then(|object| object.get("Message"));
    let chosen = message
        .filter(|value| !value.is_null())
        .or_else(|| big_message.filter(|value| !value.is_null()));
    if let Some(value) = chosen.filter(|value| crate::api::google_shared::js_truthy(value)) {
        return crate::api::google_shared::js_string_of_value(Some(value));
    }
    if let Some(value) = big_message.filter(|value| crate::api::google_shared::js_truthy(value)) {
        return crate::api::google_shared::js_string_of_value(Some(value));
    }
    "UnknownError".into()
}

/// `isPlainNonEmptyObject`。
fn is_plain_non_empty_object(value: &Value) -> bool {
    value.as_object().is_some_and(|object| !object.is_empty())
}
