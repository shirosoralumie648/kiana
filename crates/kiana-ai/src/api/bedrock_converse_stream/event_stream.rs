//! 增量解码 AWS EventStream 帧。网络分块不一定对齐消息边界，长度与校验和通过后才交付完整消息。

use super::failure::{BedrockErrorMetadata, BedrockFailure};
use base64::Engine as _;
use indexmap::IndexMap;
use serde_json::{Map, Value};

// ---------------------------------------------------------------------------
// AWS event-stream 解码
// ---------------------------------------------------------------------------

/// 一条解码后的 event-stream 消息。
///
/// `headers` 保存协议头（名字如 `:message-type`、`:event-type`，值一律转成字符串）；
/// `payload` 是未解析的原始字节，正常事件里通常是 JSON 文本。
#[derive(Debug, Clone, PartialEq)]
pub struct EventStreamMessage {
    /// 协议头；同名头后出现者覆盖先出现者（`IndexMap::insert` 语义）。
    pub headers: IndexMap<String, String>,
    /// 原始 payload 字节。
    pub payload: Vec<u8>,
}

impl EventStreamMessage {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// `application/vnd.amazon.eventstream` 增量解码器。
///
/// 调用方可以按任意边界切分字节块反复 [`EventStreamDecoder::push`]；不足一条消息的
/// 尾部字节留在 `buffer` 里等下一次输入。任何协议错误（长度越界、CRC 不匹配、头类型
/// 未知）都会返回 `Err`，调用方应终止整个流——解码器没有重新同步机制。
#[derive(Default)]
pub struct EventStreamDecoder {
    buffer: Vec<u8>,
}

/// prelude 长度：total_length(4) + headers_length(4) + prelude_crc(4)。
const PRELUDE_LEN: usize = 12;
/// 尾部 CRC 长度。
const MESSAGE_CRC_LEN: usize = 4;
/// `MAX_BEDROCK_EVENTSTREAM_MESSAGE_LEN`：单条消息上限（16 MiB）。
const MAX_MESSAGE_LEN: usize = 16 * 1024 * 1024;

impl EventStreamDecoder {
    /// 新建空解码器（缓冲区为空）。
    pub fn new() -> Self {
        EventStreamDecoder::default()
    }

    /// 追加字节并返回所有完整消息；协议错误返回 `Err`。
    ///
    /// 线格式（所有整数为大端）：
    ///
    /// ```text
    /// [total_length u32][headers_length u32][prelude_crc u32]
    /// [headers ...][payload ...][message_crc u32]
    /// ```
    ///
    /// `total_length` 包含 12 字节 prelude 与尾部 4 字节 CRC。`prelude_crc` 覆盖前 8
    /// 字节；`message_crc` 覆盖除最后 4 字节外的整条消息。长度检查先于取字节，确保
    /// 下面的切片不会越界。
    ///
    /// 返回的消息按到达顺序排列；一次 `push` 可能产出 0 条或多条。错误只表示协议
    /// 损坏，不表示服务端业务错误。
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<EventStreamMessage>, String> {
        self.buffer.extend_from_slice(bytes);
        let mut messages = Vec::new();
        loop {
            if self.buffer.len() < PRELUDE_LEN {
                break;
            }
            let total_length =
                u32::from_be_bytes(self.buffer[0..4].try_into().expect("4 bytes")) as usize;
            let headers_length =
                u32::from_be_bytes(self.buffer[4..8].try_into().expect("4 bytes")) as usize;
            // 先校验长度再取整帧：total 至少是 prelude+CRC，headers 不能越过 payload 起点。
            if !(PRELUDE_LEN + MESSAGE_CRC_LEN..=MAX_MESSAGE_LEN).contains(&total_length)
                || headers_length > total_length - PRELUDE_LEN - MESSAGE_CRC_LEN
            {
                return Err("Invalid event stream message length".into());
            }
            if self.buffer.len() < total_length {
                break;
            }
            let message: Vec<u8> = self.buffer.drain(..total_length).collect();
            // prelude CRC 覆盖 total_length/headers_length 这 8 字节。
            let prelude_crc = u32::from_be_bytes(message[8..12].try_into().expect("4 bytes"));
            if crc32(&message[..8]) != prelude_crc {
                return Err("Invalid event stream prelude checksum".into());
            }
            // 消息 CRC 覆盖除末尾 4 字节外的全部内容（含 prelude 与 payload）。
            let message_crc = u32::from_be_bytes(
                message[total_length - MESSAGE_CRC_LEN..]
                    .try_into()
                    .expect("4 bytes"),
            );
            if crc32(&message[..total_length - MESSAGE_CRC_LEN]) != message_crc {
                return Err("Invalid event stream message checksum".into());
            }
            let headers_bytes = &message[PRELUDE_LEN..PRELUDE_LEN + headers_length];
            let headers = decode_eventstream_headers(headers_bytes)?;
            let payload =
                message[PRELUDE_LEN + headers_length..total_length - MESSAGE_CRC_LEN].to_vec();
            messages.push(EventStreamMessage { headers, payload });
        }
        Ok(messages)
    }
}

/// CRC32（IEEE，与 `crc32fast` 相同）。
fn crc32(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}

/// 解析 event-stream 的头部区。
///
/// 每个头是 `[name_len u8][name][value_type u8][value]`。值类型按 Smithy 规范：
///
/// ```text
/// 0/1  bool true/false   2  byte      3  i16      4  i32
/// 5    i64               6  byte[]    7  string   8  timestamp(i64)
/// 9    uuid(16 字节)
/// ```
///
/// 本模块把所有值统一成字符串（`headers` 只用于读 `:message-type` 等文本头）：
/// byte[] 转 base64，uuid 转 32 个十六进制字符，数值按各分支的 `to_string()` 输出。
/// Bedrock 的协议头实际只用到 string 类型。名字与 string 用 `from_utf8_lossy`，
/// 损坏的 UTF-8 不会让整个解码失败；但任何长度截断都会返回 `Err`。
fn decode_eventstream_headers(bytes: &[u8]) -> Result<IndexMap<String, String>, String> {
    let mut headers = IndexMap::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        let name_len = bytes[offset] as usize;
        offset += 1;
        if offset + name_len > bytes.len() {
            return Err("Invalid event stream header name".into());
        }
        let name = String::from_utf8_lossy(&bytes[offset..offset + name_len]).into_owned();
        offset += name_len;
        if offset >= bytes.len() {
            return Err("Invalid event stream header type".into());
        }
        // 逐类型检查剩余长度后再读，避免越界；类型编号见上方说明。
        let value_type = bytes[offset];
        offset += 1;
        let value = match value_type {
            0 => {
                // bool true
                "true".to_string()
            }
            1 => {
                // bool false
                "false".to_string()
            }
            2 => {
                if offset >= bytes.len() {
                    return Err("Invalid event stream header".into());
                }
                let byte = bytes[offset];
                offset += 1;
                byte.to_string()
            }
            3 => {
                if offset + 2 > bytes.len() {
                    return Err("Invalid event stream header".into());
                }
                let value = i16::from_be_bytes([bytes[offset], bytes[offset + 1]]);
                offset += 2;
                value.to_string()
            }
            4 => {
                if offset + 4 > bytes.len() {
                    return Err("Invalid event stream header".into());
                }
                let value =
                    i32::from_be_bytes(bytes[offset..offset + 4].try_into().expect("4 bytes"));
                offset += 4;
                value.to_string()
            }
            5 | 8 => {
                if offset + 8 > bytes.len() {
                    return Err("Invalid event stream header".into());
                }
                let raw =
                    u64::from_be_bytes(bytes[offset..offset + 8].try_into().expect("8 bytes"));
                offset += 8;
                if value_type == 5 {
                    raw.to_string()
                } else {
                    f64::from_bits(raw).to_string()
                }
            }
            6 | 7 => {
                if offset + 2 > bytes.len() {
                    return Err("Invalid event stream header".into());
                }
                let len = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]) as usize;
                offset += 2;
                if offset + len > bytes.len() {
                    return Err("Invalid event stream header".into());
                }
                let raw = &bytes[offset..offset + len];
                offset += len;
                if value_type == 7 {
                    String::from_utf8_lossy(raw).into_owned()
                } else {
                    base64::engine::general_purpose::STANDARD.encode(raw)
                }
            }
            9 => {
                if offset + 16 > bytes.len() {
                    return Err("Invalid event stream header".into());
                }
                let raw = &bytes[offset..offset + 16];
                offset += 16;
                let high = u64::from_be_bytes(raw[0..8].try_into().expect("8 bytes"));
                let low = u64::from_be_bytes(raw[8..16].try_into().expect("8 bytes"));
                format!("{high:016x}{low:016x}")
            }
            _ => return Err("Unsupported event stream header type".into()),
        };
        headers.insert(name, value);
    }
    Ok(headers)
}

/// 一条 event-stream 消息的解码结果。
///
/// 解码只做“协议 → 可匹配值”的翻译，不改状态；四种结果分别对应 SDK 反序列化后的
/// 正常 yield、`$unknown` 跳过、抛服务异常、抛普通 Error。
pub enum DecodedEventStreamItem {
    /// 正常事件（会先交给 `onProviderStreamEvent`，再进入状态机）。
    Item(Value),
    /// 未知事件类型：SDK 的 `$unknown` → `continue`（既不回调也不进入状态机）。
    Skip,
    /// modeled exception：SDK 抛出 `BedrockRuntimeServiceException` 实例
    /// （`.name` 是 schema 名，`message` 取 payload 的 `message`/`Message`）。
    Exception(BedrockFailure),
    /// unmodeled error：SDK 抛出普通 `Error`（`:error-code` 作为 `.name`）。
    Error(BedrockFailure),
}

/// `schemaDeserializationMiddleware` 追加到普通 `Error` 的提示。
///
/// 文本逐字保留（含前导换行、双空格缩进与 `{error}` 字面量），因为它会出现在
/// `error_message` 里，下游可能按文本匹配。
pub const DESERIALIZATION_ERROR_HINT: &str = "\n  Deserialization error: to see the raw response, inspect the hidden field {error}.$response on this object.";

/// ConverseStreamOutput union 里的 6 个普通事件。
fn is_known_event_type(event_type: &str) -> bool {
    matches!(
        event_type,
        "messageStart"
            | "contentBlockStart"
            | "contentBlockDelta"
            | "contentBlockStop"
            | "messageStop"
            | "metadata"
    )
}

/// `:message-type=exception` 的 modeled 异常（union 里只有这五个 exception member）。
fn modeled_exception_name(exception_type: &str) -> Option<&'static str> {
    match exception_type {
        "internalServerException" => Some("InternalServerException"),
        "modelStreamErrorException" => Some("ModelStreamErrorException"),
        "validationException" => Some("ValidationException"),
        "throttlingException" => Some("ThrottlingException"),
        "serviceUnavailableException" => Some("ServiceUnavailableException"),
        _ => None,
    }
}

/// `readEventMember` 的 modeled 异常消息。
///
/// `Object.assign(new ErrCtor({}), metadata, { message }, dataObject)`：
/// `message` 先取 `dataObject.message ?? dataObject.Message ?? "Unknown"`，
/// 然后 `dataObject` 里的同名键（含显式 `null`）会覆盖它。
fn modeled_exception_message(payload: &Value) -> String {
    let Some(object) = payload.as_object() else {
        return "Unknown".into();
    };
    if let Some(value) = object.get("message") {
        return crate::api::google_shared::js_string_of_value(Some(value));
    }
    match object.get("Message") {
        Some(Value::Null) | None => "Unknown".into(),
        Some(value) => crate::api::google_shared::js_string_of_value(Some(value)),
    }
}

/// JSON.parse 失败：SDK 抛 V8 的 `SyntaxError`（`name` 是 `SyntaxError`，不是服务异常）。
fn js_syntax_error_failure(message: String) -> BedrockFailure {
    BedrockFailure::Named {
        name: "SyntaxError".into(),
        message,
        metadata: None,
        body: None,
    }
}

/// 把一条 event-stream 消息转成 TS 的 `ConverseStreamOutput` 项或失败。
///
/// 与 TS 运行时（`@smithy/core` 的 `getMessageUnmarshaller`）一致：
///
/// - `event`：已知事件类型 yield 一项；未知类型是 `$unknown` → 跳过；
/// - `exception`：modeled 类型抛服务异常实例；未知类型抛 `Error`（message 是原始正文）；
/// - `error`：抛普通 `Error`（name = `:error-code`，message = `:error-message`）；
/// - 任何 JSON.parse 失败 → `SyntaxError`（`js_parse` 给出与 V8 逐字一致的文案）。
///
/// `:message-type` 缺失时按 `"event"` 处理。`event` 缺 `:event-type` 返回
/// `Err(String)`（协议级失败）；`:message-type` 不是三种已知值时返回
/// `Error(BedrockFailure::named("Error", "Unrecognizable event type: ..."))`。
pub fn eventstream_message_to_item(
    message: &EventStreamMessage,
) -> Result<DecodedEventStreamItem, String> {
    let message_type = message.header(":message-type").unwrap_or("event");
    let payload_text = String::from_utf8_lossy(&message.payload).into_owned();
    let parse_payload = || -> Result<Value, BedrockFailure> {
        if message.payload.is_empty() {
            return Ok(Value::Object(Map::new()));
        }
        kiana_json::js_parse::parse(&payload_text)
            .map_err(|error| js_syntax_error_failure(error.message))
    };
    match message_type {
        "event" => {
            let event_type = message
                .header(":event-type")
                .ok_or_else(|| "Missing event type".to_string())?;
            if !is_known_event_type(event_type) {
                return Ok(DecodedEventStreamItem::Skip);
            }
            match parse_payload() {
                Ok(payload) => Ok(DecodedEventStreamItem::Item(
                    crate::api::google_shared::object([(event_type, payload)]),
                )),
                Err(failure) => Ok(DecodedEventStreamItem::Error(failure)),
            }
        }
        "exception" => {
            let exception_type = message.header(":exception-type").unwrap_or("Unknown");
            match modeled_exception_name(exception_type) {
                Some(name) => match parse_payload() {
                    Ok(payload) => Ok(DecodedEventStreamItem::Exception(BedrockFailure::Service {
                        name: name.to_string(),
                        message: modeled_exception_message(&payload),
                        metadata: BedrockErrorMetadata::default(),
                        body: None,
                    })),
                    Err(failure) => Ok(DecodedEventStreamItem::Error(failure)),
                },
                // 未知异常类型：`new Error(toUtf8(message.body))` + `error.name = code`。
                None => Ok(DecodedEventStreamItem::Error(BedrockFailure::Named {
                    name: exception_type.to_string(),
                    message: payload_text,
                    metadata: None,
                    body: None,
                })),
            }
        }
        "error" => {
            // `message.headers[":error-message"].value || "UnknownError"`；payload 不参与。
            let error_code = message.header(":error-code").unwrap_or("Unknown");
            let message_text = message
                .header(":error-message")
                .filter(|text| !text.is_empty())
                .unwrap_or("UnknownError")
                .to_string();
            Ok(DecodedEventStreamItem::Error(BedrockFailure::Named {
                name: error_code.to_string(),
                message: message_text,
                metadata: None,
                body: None,
            }))
        }
        _ => Ok(DecodedEventStreamItem::Error(BedrockFailure::named(
            "Error",
            format!(
                "Unrecognizable event type: {}",
                message.header(":event-type").unwrap_or("undefined")
            ),
        ))),
    }
}
