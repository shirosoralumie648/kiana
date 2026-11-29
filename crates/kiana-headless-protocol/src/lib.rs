//! Kiana headless CLI 与 SDK 共享的轻量协议层。
//!
//! 本 crate 严格保持叶子定位：只依赖 `kiana-json`/`serde`/`tokio`/`thiserror`/`indexmap`，
//! 不依赖 `kiana-ai`、`kiana-session`、`kiana-tools` 或 `kiana-coding-agent`。

pub mod control;
pub mod jsonl;
pub mod permission;
pub mod result;
pub mod stream_input;

use serde_json::{Map, Value};

/// JSON 语法解析成功后，协议字段的校验错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error("Expected a JSON object for {0}")]
    ExpectedObject(&'static str),
    #[error("Invalid or missing protocol field '{0}'")]
    InvalidField(&'static str),
    #[error("Missing request on control_request")]
    MissingRequest,
}

fn required_string<'a>(
    object: &'a Map<String, Value>,
    key: &'static str,
) -> Result<&'a str, ProtocolError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or(ProtocolError::InvalidField(key))
}
