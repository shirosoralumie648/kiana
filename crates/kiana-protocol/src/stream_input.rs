//! Single-line parsing and validation for stream-json input.

mod frame;

pub use frame::{
    StreamInputFrame, UserInputBlock, UserInputContent, UserInputFrame, parse_stream_input_frame,
};

use kiana_json::js_parse::parse;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};

use crate::control::{
    ControlCancelRequest, ControlRequest, ControlResponse, normalize_request_id_aliases,
};
use crate::control_schema::{StreamInputWire, UserContentWire};
use crate::jsonl::serialize_json_line;
use crate::{ProtocolError, string_at};

const MAX_PREVIEW_CHARS: usize = 160;

/// Supported stdin messages for a headless JSONL stream.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[schemars(with = "StreamInputWire")]
pub enum StreamInputMessage {
    /// 保活消息，读取方可以忽略。
    KeepAlive,
    /// 一条用户消息，`content` 为其内容。
    User {
        /// 这条用户消息的内容。
        content: UserContent,
    },
    /// 控制请求。
    ControlRequest(ControlRequest),
    /// 控制响应。
    ControlResponse(ControlResponse),
    /// 取消某个在途控制请求。
    ControlCancelRequest(ControlCancelRequest),
    /// 本版本不认识的 `type` 值；`type` 缺失或不是字符串也落入这里。
    Unknown {
        /// 未识别的消息类型原值；`type` 缺失时是 `"undefined"`，不是字符串时按 JS `String(...)` 转成文本。
        msg_type: String,
    },
}

/// Legacy input content represented as plain text or JSON blocks.
#[derive(Debug, Clone, PartialEq, Eq, JsonSchema)]
#[schemars(with = "UserContentWire")]
pub enum UserContent {
    /// 纯文本用户输入。
    Text(String),
    /// 由多个文本块组成的用户输入。
    TextBlocks(Vec<String>),
}

/// An input line could not be parsed or mapped to a supported stream message.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum StreamInputError {
    /// 这一行不是合法 JSON；诊断带行号、列号与脱敏预览。
    #[error(
        "Error parsing streaming input at line {line}, column {column}: {summary} Input preview (byte length {input_bytes}): {preview}"
    )]
    ParseError {
        /// 解析失败所在的行号（1 起算）。
        line: usize,
        /// 解析失败所在的列号（1 起算）。
        column: usize,
        /// 解析错误的简短类别描述。
        summary: &'static str,
        /// 这一行的字节长度。
        input_bytes: usize,
        /// 这一行的开头预览，最多 `MAX_PREVIEW_CHARS` 个字符。
        preview: String,
    },
    /// 内容块的 `type` 是字符串但不受支持（只接受 text）。
    #[error("Unsupported content block type at '{field}': expected \"text\"")]
    UnsupportedContent {
        /// 不支持的内容块字段路径（如 `message.content[0].type`）。
        field: String,
    },
    /// JSON 合法但不符合协议字段约定。
    #[error(transparent)]
    Control(#[from] ProtocolError),
}

/// Parses a JSONL input record, returning none for an empty line.
pub fn parse_stream_input_line(line: &str) -> Result<Option<StreamInputMessage>, StreamInputError> {
    parse_input_value(line)?
        .map(StreamInputMessage::from_json_value)
        .transpose()
}

fn parse_input_value(line: &str) -> Result<Option<Value>, StreamInputError> {
    if kiana_json::js_trim(line).is_empty() {
        return Ok(None);
    }
    parse(line).map(Some).map_err(|error| {
        let diagnostic = error.diagnostic(line);
        StreamInputError::ParseError {
            line: diagnostic.line,
            column: diagnostic.column,
            summary: diagnostic.kind.summary(),
            input_bytes: line.len(),
            preview: redacted_preview(line),
        }
    })
}

/// Keep JSON punctuation and replace every token, including keys and incomplete values.
/// A malformed line cannot reliably identify which fields contain credentials.
fn redacted_preview(line: &str) -> String {
    let mut preview = String::new();
    let mut truncated = line.chars().nth(MAX_PREVIEW_CHARS).is_some();
    let mut chars = line.chars().take(MAX_PREVIEW_CHARS).peekable();
    while let Some(character) = chars.next() {
        let fragment = match character {
            '\t' | '\r' | '\n' | ' ' => " ",
            '[' => "[",
            ']' => "]",
            '{' => "{",
            '}' => "}",
            ':' => ":",
            ',' => ",",
            '"' => {
                while let Some(character) = chars.next() {
                    match character {
                        '\\' => {
                            chars.next();
                        }
                        '"' => break,
                        _ => {}
                    }
                }
                "\"[redacted]\""
            }
            _ => {
                while chars
                    .next_if(|c| {
                        !matches!(
                            c,
                            '[' | ']' | '{' | '}' | ':' | ',' | '"' | ' ' | '\r' | '\n' | '\t'
                        )
                    })
                    .is_some()
                {}
                "[redacted]"
            }
        };
        if fragment.len() > MAX_PREVIEW_CHARS - preview.len() {
            truncated = true;
            break;
        }
        preview.push_str(fragment);
    }
    if truncated {
        preview.truncate(MAX_PREVIEW_CHARS - 3);
        preview.push_str("...");
    }
    preview
}

impl StreamInputMessage {
    /// Decodes and validates the legacy input message envelope.
    pub fn from_json_value(mut value: Value) -> Result<Self, StreamInputError> {
        let msg_type = value.get("type");
        let message = match msg_type.and_then(Value::as_str) {
            Some("keep_alive") => Self::KeepAlive,
            Some("user") => Self::User {
                content: parse_user_content(value.get("message"))?,
            },
            Some("control_request") => {
                normalize_request_id_aliases(&mut value);
                Self::ControlRequest(ControlRequest::from_json_value(&value)?)
            }
            Some("control_response") => {
                normalize_request_id_aliases(&mut value);
                Self::ControlResponse(ControlResponse::from_json_value(&value)?)
            }
            Some("control_cancel_request") => {
                normalize_request_id_aliases(&mut value);
                Self::ControlCancelRequest(ControlCancelRequest::from_json_value(&value)?)
            }
            // 驱动可静默跳过未知消息，解析层不跟踪待处理的请求。
            _ => Self::Unknown {
                msg_type: kiana_json::js_string(msg_type),
            },
        };
        Ok(message)
    }

    /// 生成当前消息的规范线格式。未知消息只包含保留的类型名。
    pub fn to_json_value(&self) -> Value {
        match self {
            Self::KeepAlive => json!({ "type": "keep_alive" }),
            Self::User { content } => json!({
                "type": "user",
                "message": { "role": "user", "content": content },
            }),
            Self::ControlRequest(request) => request.to_json_value(),
            Self::ControlResponse(response) => response.to_json_value(),
            Self::ControlCancelRequest(request) => request.to_json_value(),
            Self::Unknown { msg_type } => json!({ "type": msg_type }),
        }
    }

    /// Serializes the input message as a JSONL record.
    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }
}

impl Serialize for StreamInputMessage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for StreamInputMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

fn parse_user_content(message: Option<&Value>) -> Result<UserContent, StreamInputError> {
    let object = user_body(message)?;
    UserContent::from_value(object.get("content"), "message.content")
}

fn user_body(message: Option<&Value>) -> Result<&serde_json::Map<String, Value>, ProtocolError> {
    let object = message
        .and_then(Value::as_object)
        .ok_or_else(|| ProtocolError::invalid_type("message", "an object", message))?;
    if string_at(object.get("role"), "message.role")? != "user" {
        return Err(ProtocolError::UnexpectedFieldValue {
            field: "message.role".into(),
            expected: "\"user\"",
        });
    }
    Ok(object)
}

impl UserContent {
    fn from_value(value: Option<&Value>, field: &'static str) -> Result<Self, StreamInputError> {
        match value {
            Some(Value::String(text)) => Ok(Self::Text(text.clone())),
            Some(Value::Array(blocks)) => blocks
                .iter()
                .enumerate()
                .map(|(index, block)| {
                    let object = block.as_object().ok_or_else(|| {
                        ProtocolError::invalid_type(
                            format!("{field}[{index}]"),
                            "an object",
                            Some(block),
                        )
                    })?;
                    let kind = object.get("type");
                    if kind.and_then(Value::as_str) == Some("text") {
                        let text = object.get("text");
                        return text
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                            .ok_or_else(|| {
                                ProtocolError::invalid_type(
                                    format!("{field}[{index}].text"),
                                    "a string",
                                    text,
                                )
                                .into()
                            });
                    }
                    let field = format!("{field}[{index}].type");
                    if kind.is_some_and(Value::is_string) {
                        Err(StreamInputError::UnsupportedContent { field })
                    } else {
                        Err(ProtocolError::invalid_type(field, "a string", kind).into())
                    }
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Self::TextBlocks),
            _ => Err(ProtocolError::invalid_type(
                field,
                "a string or an array of text blocks",
                value,
            )
            .into()),
        }
    }
}

impl Serialize for UserContent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct TextBlock<'a> {
            #[serde(rename = "type")]
            kind: &'static str,
            text: &'a str,
        }

        match self {
            Self::Text(text) => text.serialize(serializer),
            Self::TextBlocks(blocks) => {
                serializer.collect_seq(blocks.iter().map(|text| TextBlock { kind: "text", text }))
            }
        }
    }
}

impl<'de> Deserialize<'de> for UserContent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_value(Some(&Value::deserialize(deserializer)?), "content")
            .map_err(serde::de::Error::custom)
    }
}
