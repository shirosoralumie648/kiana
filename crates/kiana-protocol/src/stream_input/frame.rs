//! Decodes typed input frames for user turns and control messages on stdin.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};

use super::{StreamInputError, StreamInputMessage, parse_input_value, user_body};
use crate::control::ControlResponseFrame;
use crate::control_schema::{StreamInputFrameWire, UserInputFrameWire};
use crate::jsonl::serialize_json_line;
use crate::{ProtocolError, string_at};

/// Input decoder preserving query IDs, multimodal blocks, and structured control errors.
/// Hosts can keep using `StreamInputMessage` for the legacy text-only API.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[schemars(with = "StreamInputFrameWire")]
pub enum StreamInputFrame {
    /// 带 query_id 与多模态内容块的用户输入帧。
    User(UserInputFrame),
    /// 对控制请求的响应帧。
    ControlResponse(ControlResponseFrame),
    /// 其余按旧版 `StreamInputMessage` 解析的消息。
    Other(StreamInputMessage),
}

/// User input and its optional correlation ID.
#[derive(Debug, Clone, PartialEq, Eq, JsonSchema)]
#[schemars(with = "UserInputFrameWire")]
pub struct UserInputFrame {
    /// Client-defined ID to correlate this input with its events and result.
    pub query_id: Option<String>,
    /// JSON Schema requested for the response to this turn.
    pub json_schema: Option<Value>,
    /// Plain text or an ordered list of content blocks.
    pub content: UserInputContent,
}

/// User input as a string or a list of typed text and attachment blocks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum UserInputContent {
    /// 纯文本形式的用户输入。
    Text(String),
    /// 按顺序排列的文本与图片内容块。
    Blocks(Vec<UserInputBlock>),
}

/// A typed user input block carried by a headless stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UserInputBlock {
    /// 文本内容块。
    Text {
        /// Text carried by this block.
        text: String,
    },
    /// 图片内容块，携带媒体类型与 base64 数据。
    Image {
        /// Media type of the image.
        media_type: String,
        /// Base64 image data to decode in the host.
        data: String,
    },
}

/// Parses a typed stream input frame, returning none for an empty line.
pub fn parse_stream_input_frame(line: &str) -> Result<Option<StreamInputFrame>, StreamInputError> {
    parse_input_value(line)?
        .map(StreamInputFrame::from_json_value)
        .transpose()
}

impl StreamInputFrame {
    /// Validates and decodes a JSON value as a typed stream input frame.
    pub fn from_json_value(value: Value) -> Result<Self, StreamInputError> {
        match value.get("type").and_then(Value::as_str) {
            Some("user") => UserInputFrame::from_json_value(&value).map(Self::User),
            Some("control_response") => Ok(Self::ControlResponse(
                ControlResponseFrame::from_json_value(&value)?,
            )),
            _ => StreamInputMessage::from_json_value(value).map(Self::Other),
        }
    }

    /// Builds the wire JSON object for this typed input frame.
    pub fn to_json_value(&self) -> Value {
        match self {
            Self::User(user) => user.to_json_value(),
            Self::ControlResponse(response) => response.to_json_value(),
            Self::Other(message) => message.to_json_value(),
        }
    }

    /// Serializes the typed input frame as a JSONL record.
    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }
}

impl Serialize for StreamInputFrame {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for StreamInputFrame {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl UserInputFrame {
    fn from_json_value(value: &Value) -> Result<Self, StreamInputError> {
        let query_id = value.get("query_id").or_else(|| value.get("queryId"));
        let query_id = match query_id {
            None | Some(Value::Null) => None,
            value => Some(string_at(value, "query_id")?.to_owned()),
        };
        let body = user_body(value.get("message"))?;
        let content = body.get("content");
        let content = match content {
            Some(Value::String(text)) => UserInputContent::Text(text.clone()),
            Some(Value::Array(blocks)) => UserInputContent::Blocks(
                blocks
                    .iter()
                    .enumerate()
                    .map(|(index, block)| UserInputBlock::from_value(index, block))
                    .collect::<Result<_, _>>()?,
            ),
            value => {
                return Err(ProtocolError::invalid_type(
                    "message.content",
                    "a string or an array of content blocks",
                    value,
                )
                .into());
            }
        };
        let json_schema = value
            .get("json_schema")
            .filter(|schema| !schema.is_null())
            .cloned();
        Ok(Self {
            query_id,
            json_schema,
            content,
        })
    }

    fn to_json_value(&self) -> Value {
        let mut value = json!({ "type": "user" });
        if let Some(query_id) = &self.query_id {
            value["query_id"] = query_id.as_str().into();
        }
        if let Some(schema) = &self.json_schema {
            value["json_schema"] = schema.clone();
        }
        value["message"] = json!({ "role": "user", "content": self.content });
        value
    }
}

impl UserInputBlock {
    fn from_value(index: usize, block: &Value) -> Result<Self, ProtocolError> {
        let field = format!("message.content[{index}]");
        let object = block
            .as_object()
            .ok_or_else(|| ProtocolError::invalid_type(field.clone(), "an object", Some(block)))?;
        let kind = string_at(object.get("type"), format!("{field}.type"))?;
        let read = |name| string_at(object.get(name), format!("{field}.{name}")).map(str::to_owned);
        match kind {
            "text" => Ok(Self::Text {
                text: read("text")?,
            }),
            "image" => Ok(Self::Image {
                media_type: read("media_type")?,
                data: read("data")?,
            }),
            _ => Err(ProtocolError::UnexpectedFieldValue {
                field: format!("{field}.type").into(),
                expected: "\"text\" or \"image\"",
            }),
        }
    }
}
