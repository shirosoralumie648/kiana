//! stream-json 的单行解析与输入校验。

use kiana_json::js_parse::{ParseError, parse};
use serde_json::Value;

use crate::ProtocolError;
use crate::control::{ControlRequest, ControlResponse, normalize_request_id_aliases};

#[derive(Debug, Clone, PartialEq)]
pub enum StreamInputMessage {
    KeepAlive,
    User { content: UserContent },
    ControlRequest(ControlRequest),
    ControlResponse(ControlResponse),
    Unknown { msg_type: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserContent {
    Text(String),
    TextBlocks(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum StreamInputError {
    #[error("Error parsing streaming input line: {line}: {error}")]
    ParseError {
        line: String,
        #[source]
        error: ParseError,
    },
    #[error("Expected message role 'user', got '{role}'")]
    InvalidRole { role: String },
    #[error("stream-json input only supports text content.")]
    UnsupportedContent,
    #[error(transparent)]
    Control(#[from] ProtocolError),
}

pub fn parse_stream_input_line(line: &str) -> Result<Option<StreamInputMessage>, StreamInputError> {
    if kiana_json::js_trim(line).is_empty() {
        return Ok(None);
    }
    let mut value = parse(line).map_err(|error| StreamInputError::ParseError {
        line: line.into(),
        error,
    })?;
    normalize_request_id_aliases(&mut value);
    let msg_type = value.get("type");
    let message = match msg_type.and_then(Value::as_str) {
        Some("keep_alive") => StreamInputMessage::KeepAlive,
        Some("user") => StreamInputMessage::User {
            content: parse_user_content(&value["message"])?,
        },
        Some("control_request") => {
            StreamInputMessage::ControlRequest(ControlRequest::from_json_value(&value)?)
        }
        Some("control_response") => {
            StreamInputMessage::ControlResponse(ControlResponse::from_json_value(&value)?)
        }
        // 驱动可静默跳过未知消息，解析层不跟踪待处理的请求。
        _ => StreamInputMessage::Unknown {
            msg_type: kiana_json::js_string(msg_type),
        },
    };
    Ok(Some(message))
}

fn parse_user_content(message: &Value) -> Result<UserContent, StreamInputError> {
    let role = message.get("role");
    if role.and_then(Value::as_str) != Some("user") {
        return Err(StreamInputError::InvalidRole {
            role: kiana_json::js_string(role),
        });
    }
    match message.get("content") {
        Some(Value::String(text)) => Ok(UserContent::Text(text.clone())),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .map(|block| {
                if block.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(text) = block.get("text").and_then(Value::as_str)
                {
                    return Ok(text.to_owned());
                }
                Err(StreamInputError::UnsupportedContent)
            })
            .collect::<Result<Vec<_>, _>>()
            .map(UserContent::TextBlocks),
        _ => Err(StreamInputError::UnsupportedContent),
    }
}
