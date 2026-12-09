//! Kiana headless CLI 与 SDK 共享的轻量协议层。
//!
//! CLI 和 SDK 共享 stdin 请求、stdout 事件与终止结果的字段定义。输入先按 JSONL
//! 分帧，再解码为带类型的消息；输出通过统一的 JSON 写出规则保留线上字段表示。
//! 协议字段不合法时返回 `ProtocolError`，供调用方区分语法和字段校验失败。
//!
//! 从 `stream_input`、`control` 和 `event` 查看消息方向与载荷，再从 `result`
//! 查看终止结果。版本化 Schema 和 TypeScript 声明可由 `schema` 导出。
//!
//! 本 crate 的内部依赖仅有 `kiana-json`。

pub mod control;
mod control_schema;
pub mod error;
pub mod event;
pub mod jsonl;
pub mod mesh_sync;
pub mod permission;
pub mod result;
pub mod schema;
pub mod stream_input;

pub use error::{ErrorInfo, ProtocolErrorCode};
pub use event::StreamEvent;
pub use result::{CiExitCode, ResultErrorCategory};
pub use schema::{
    SCHEMA_VERSION, export_protocol_schema, export_typescript_types, export_versioned_schema,
};

use std::borrow::Cow;

use serde_json::{Map, Value};

/// 当前 headless 线协议版本。
pub const PROTOCOL_VERSION: &str = "1.0";

/// JSON 语法解析成功后，协议字段的校验错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error("Expected a JSON object for {0}")]
    ExpectedObject(&'static str),
    #[error("Invalid or missing protocol field '{0}'")]
    InvalidField(&'static str),
    #[error("Invalid field '{field}': expected {expected}, got {actual}")]
    InvalidFieldType {
        field: Cow<'static, str>,
        expected: &'static str,
        actual: &'static str,
    },
    #[error("Invalid field '{field}': expected {expected}")]
    UnexpectedFieldValue {
        field: Cow<'static, str>,
        expected: &'static str,
    },
    #[error("Missing request on control_request (expected an object)")]
    MissingRequest,
}

impl ProtocolError {
    pub(crate) fn invalid_type(
        field: impl Into<Cow<'static, str>>,
        expected: &'static str,
        value: Option<&Value>,
    ) -> Self {
        Self::InvalidFieldType {
            field: field.into(),
            expected,
            actual: match value {
                None => "missing field",
                Some(Value::Null) => "null",
                Some(Value::Bool(_)) => "boolean",
                Some(Value::Number(_)) => "number",
                Some(Value::String(_)) => "string",
                Some(Value::Array(_)) => "array",
                Some(Value::Object(_)) => "object",
            },
        }
    }

    pub(crate) fn at(self, parent: &str) -> Self {
        match self {
            Self::InvalidFieldType {
                field,
                expected,
                actual,
            } => Self::InvalidFieldType {
                field: format!("{parent}.{field}").into(),
                expected,
                actual,
            },
            Self::UnexpectedFieldValue { field, expected } => Self::UnexpectedFieldValue {
                field: format!("{parent}.{field}").into(),
                expected,
            },
            error => error,
        }
    }
}

fn required_string<'a>(
    object: &'a Map<String, Value>,
    key: &'static str,
) -> Result<&'a str, ProtocolError> {
    string_at(object.get(key), key)
}

fn string_at(
    value: Option<&Value>,
    field: impl Into<Cow<'static, str>>,
) -> Result<&str, ProtocolError> {
    value
        .and_then(Value::as_str)
        .ok_or_else(|| ProtocolError::invalid_type(field, "a string", value))
}
