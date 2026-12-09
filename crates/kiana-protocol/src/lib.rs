//! Wire types and framing shared by the Kiana headless CLI and SDK.
//!
//! [`jsonl`] frames stdin and stdout records. [`stream_input`] and [`control`]
//! define input messages and control exchanges. [`event`] and [`result`] define
//! streamed events and terminal outcomes. [`permission`] and [`mesh_sync`]
//! provide payload types shared with permission and synchronization clients.
//!
//! [`schema`] exports versioned JSON Schema and TypeScript declarations.
//! [`ProtocolError`] reports invalid protocol fields after JSON decoding.
//!
//! This crate defines data and encoding only. The CLI and SDK own transport
//! lifecycles, session execution, and permission decisions.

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
