#![deny(missing_docs)]

//! 定义无界面 CLI 与 SDK 共用的线协议数据和编解码。
//!
//! # 这个 crate 解决什么问题
//! JSON Lines（JSONL）让客户端按行收发请求和事件。共享消息类型与协议描述可使程序两端
//! 对事件标签、字段形状和终局结果使用同一套约定。
//!
//! # 在系统中的位置
//! headless CLI 和 SDK 使用这里的类型接入 stdin/stdout。传输生命周期、会话执行及
//! 权限决策由调用方负责。[`schema`] 可导出带版本的 JSON Schema 与 TypeScript 类型。
//!
//! # 核心概念与类型
//! [`jsonl`] 切分字节流。[`stream_input`] 与 [`control`] 定义用户输入和控制交互。
//! [`event`] 与 [`result`] 定义流事件和终局。[`permission`] 与 [`mesh_sync`] 提供
//! 权限交互及同步客户端所需的载荷。
//!
//! # 一次典型调用
//! 使用 `jsonl::JsonlLineReader` 将 stdin 字节切成行，交给
//! `stream_input::parse_stream_input_line` 得到用户输入或控制消息。会话事件经调用方
//! 投影成 [`StreamEvent`]，再编码为 stdout 上的独立 JSON 记录。
//!
//! # 边界与失败模式
//! 行超出字节上限时，读取器会丢弃该行并可返回行错误。JSON 语法和协议字段分别校验，
//! [`ProtocolError`] 表示解析后的协议对象或字段不符合约定。改动形状需同时考虑现有
//! 客户端与 [`SCHEMA_VERSION`] 对应的导出描述。
//!
//! # 阅读顺序
//! 从 [`jsonl`] 看行边界，沿 [`stream_input`] 和 [`control`] 看输入，再读 [`event`]、
//! [`result`] 和 [`schema`]。

pub mod control;
mod control_schema;
pub mod error;
pub mod event;
pub mod hosted;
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
    /// 需要 JSON 对象的地方拿到了别的类型；参数是出现问题的字段名。
    #[error("Expected a JSON object for {0}")]
    ExpectedObject(&'static str),
    /// 协议字段缺失或取值非法；参数是字段名。
    #[error("Invalid or missing protocol field '{0}'")]
    InvalidField(&'static str),
    /// 字段类型与协议要求不符；记录字段名、期望类型与实际看到的类型。
    #[error("Invalid field '{field}': expected {expected}, got {actual}")]
    InvalidFieldType {
        /// 类型不对的字段名。
        field: Cow<'static, str>,
        /// 协议要求的类型描述。
        expected: &'static str,
        /// 实际看到的类型描述。
        actual: &'static str,
    },
    /// 字段类型正确但取值不在协议允许范围内。
    #[error("Invalid field '{field}': expected {expected}")]
    UnexpectedFieldValue {
        /// 取值不合法的字段名。
        field: Cow<'static, str>,
        /// 协议允许的取值描述。
        expected: &'static str,
    },
    /// `control_request` 缺少 `request` 对象；无法判断要执行哪种控制操作。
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
