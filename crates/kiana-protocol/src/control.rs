//! Headless control requests, responses, and cancellation messages.

mod host_tool;
mod initialize;
mod response_frame;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

pub use host_tool::{HostToolCall, HostToolDefinition};
pub use initialize::{
    ClientInfo, EventProfile, InitializeRequest, InitializeResponse, ProtocolCapabilities,
    VersionRange,
};
pub use response_frame::ControlResponseFrame;

use crate::control_schema::{
    ControlCancelRequestWire, ControlRequestPayloadWire, ControlRequestWire, ControlResponseWire,
};
use crate::jsonl::serialize_json_line;
use crate::permission::PermissionPromptRequest;
use crate::{ProtocolError, required_string, string_at};

/// 只归一化消息外层与响应信封的 ID，保留工具参数和响应数据中的同名字段。
pub fn normalize_request_id_aliases(value: &mut Value) {
    fn normalize(object: &mut Map<String, Value>) {
        if let Some(alias) = object.shift_remove("requestId") {
            object.entry("request_id").or_insert(alias);
        }
    }

    let Some(object) = value.as_object_mut() else {
        return;
    };
    match object.get("type").and_then(Value::as_str) {
        Some("control_response") => {
            normalize(object);
            if let Some(Value::Object(response)) = object.get_mut("response") {
                normalize(response);
            }
        }
        Some("control_request" | "control_cancel_request") => normalize(object),
        _ => {}
    }
}

/// A headless control request with an ID that correlates its reply or cancellation.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[schemars(with = "ControlRequestWire")]
pub struct ControlRequest {
    /// 客户端为这次控制请求选的关联 ID；响应和取消消息必须原样回显它，才能对上在途请求。
    pub request_id: String,
    /// 控制请求的具体操作与参数；按 `subtype` 判别，未知操作也会保留下来供上层忽略。
    pub request: ControlRequestPayload,
}

/// Supported control operations and their operation-specific inputs.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[schemars(with = "ControlRequestPayloadWire")]
pub enum ControlRequestPayload {
    /// 请求宿主就一次工具调用做权限确认；在拿到回答前该工具调用会阻塞。
    CanUseTool(PermissionPromptRequest),
    /// 要求宿主代为执行一个宿主侧工具；参数由宿主工具自己的协议定义。
    CallHostTool(HostToolCall),
    /// 会话开始时的能力协商请求，决定协议版本与可用特性。
    Initialize(InitializeRequest),
    /// 打断当前正在进行的回合，不终止会话。
    Interrupt,
    /// 要求结束当前会话，之后不再接收新的用户输入。
    EndSession,
    /// 客户端发来但本版本不认识的 `subtype`；保留原文以便透传或诊断。
    Unknown {
        /// 未识别到的控制请求 subtype 原值。
        subtype: String,
        /// 这条未知请求的原始 JSON，留作透传或诊断。
        raw: Value,
    },
}

impl ControlRequest {
    /// Negotiate an initialize request and return a response with the same request ID.
    /// Returns `None` for operations other than initialize.
    pub fn initialize_response(
        &self,
        capabilities: ProtocolCapabilities,
    ) -> Option<ControlResponseFrame> {
        let ControlRequestPayload::Initialize(request) = &self.request else {
            return None;
        };
        let frame = match request.negotiate(capabilities) {
            Ok(settings) => ControlResponse::Success {
                request_id: self.request_id.clone(),
                response: Some(serde_json::to_value(settings).expect("serializable settings")),
            }
            .into(),
            Err(error) => ControlResponseFrame::error(self.request_id.clone(), error),
        };
        Some(frame)
    }

    /// Decodes a control request and validates the envelope and operation payload.
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = envelope(value, "control_request")?;
        let request = object.get("request").ok_or(ProtocolError::MissingRequest)?;
        let body = request
            .as_object()
            .ok_or_else(|| ProtocolError::invalid_type("request", "an object", Some(request)))?;
        let request = match string_at(body.get("subtype"), "request.subtype")? {
            "can_use_tool" => ControlRequestPayload::CanUseTool(
                PermissionPromptRequest::from_json_value(request)
                    .map_err(|error| error.at("request"))?,
            ),
            "call_host_tool" => {
                ControlRequestPayload::CallHostTool(HostToolCall::from_request_body(body)?)
            }
            "initialize" => {
                ControlRequestPayload::Initialize(InitializeRequest::from_request_body(body)?)
            }
            "interrupt" => ControlRequestPayload::Interrupt,
            "end_session" => ControlRequestPayload::EndSession,
            subtype => ControlRequestPayload::Unknown {
                subtype: subtype.into(),
                raw: request.clone(),
            },
        };
        Ok(Self {
            request_id: request_id(object, "request_id")?.into(),
            request,
        })
    }

    /// Builds the wire JSON object for a control request.
    pub fn to_json_value(&self) -> Value {
        let mut request = Map::new();
        match &self.request {
            ControlRequestPayload::CanUseTool(prompt) => {
                request.insert("subtype".into(), "can_use_tool".into());
                prompt.write_fields(&mut request);
            }
            ControlRequestPayload::CallHostTool(call) => {
                request.insert("subtype".into(), "call_host_tool".into());
                request.insert("name".into(), call.name.as_str().into());
                request.insert("input".into(), call.input.clone());
                if let Some(id) = &call.tool_use_id {
                    request.insert("tool_use_id".into(), id.as_str().into());
                }
            }
            ControlRequestPayload::Initialize(initialize) => {
                request.insert("subtype".into(), "initialize".into());
                let fields = serde_json::to_value(initialize)
                    .expect("initialize request always serializes as a JSON object");
                if let Value::Object(fields) = fields {
                    request.extend(fields);
                }
            }
            ControlRequestPayload::Interrupt => {
                request.insert("subtype".into(), "interrupt".into());
            }
            ControlRequestPayload::EndSession => {
                request.insert("subtype".into(), "end_session".into());
            }
            ControlRequestPayload::Unknown { subtype, raw } => {
                request.insert("subtype".into(), subtype.as_str().into());
                if let Some(fields) = raw.as_object() {
                    request.extend(
                        fields
                            .iter()
                            .filter(|(key, _)| key.as_str() != "subtype")
                            .map(|(key, value)| (key.clone(), value.clone())),
                    );
                }
            }
        }
        let mut object = Map::new();
        object.insert("type".into(), "control_request".into());
        object.insert("request_id".into(), self.request_id.as_str().into());
        object.insert("request".into(), Value::Object(request));
        kiana_json::normalize_numbers(Value::Object(object))
    }

    /// Serializes the control request as a JSONL record.
    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }
}

/// A success or failure correlated with the original control request ID.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[schemars(with = "ControlResponseWire")]
pub enum ControlResponse {
    /// 请求已成功处理；`response` 可以带操作特定的结果载荷。
    Success {
        /// 这条响应所对应的控制请求 ID。
        request_id: String,
        /// 成功时的响应载荷；没有附加数据时为 `None`。
        response: Option<Value>,
    },
    /// 请求被拒绝或处理失败；`error` 是给调用方看的文字说明。
    Error {
        /// 这条错误所对应的控制请求 ID。
        request_id: String,
        /// 错误文字说明。
        error: String,
    },
}

impl ControlResponse {
    /// Validates and decodes the legacy control response envelope.
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = envelope(value, "control_response")?;
        let response = object.get("response");
        let response = response
            .and_then(Value::as_object)
            .ok_or_else(|| ProtocolError::invalid_type("response", "an object", response))?;
        let request_id = request_id(response, "response.request_id")?.into();
        match string_at(response.get("subtype"), "response.subtype")? {
            "success" => Ok(Self::Success {
                request_id,
                response: response.get("response").cloned(),
            }),
            "error" => Ok(Self::Error {
                request_id,
                error: string_at(response.get("error"), "response.error")?.into(),
            }),
            _ => Err(ProtocolError::UnexpectedFieldValue {
                field: "response.subtype".into(),
                expected: "\"success\" or \"error\"",
            }),
        }
    }

    /// Builds the legacy wire JSON object for this response.
    pub fn to_json_value(&self) -> Value {
        let mut response = Map::new();
        match self {
            Self::Success {
                request_id,
                response: payload,
            } => {
                response.insert("subtype".into(), "success".into());
                response.insert("request_id".into(), request_id.as_str().into());
                if let Some(payload) = payload {
                    response.insert("response".into(), payload.clone());
                }
            }
            Self::Error { request_id, error } => {
                response.insert("subtype".into(), "error".into());
                response.insert("request_id".into(), request_id.as_str().into());
                response.insert("error".into(), error.as_str().into());
            }
        }
        let mut object = Map::new();
        object.insert("type".into(), "control_response".into());
        object.insert("response".into(), Value::Object(response));
        kiana_json::normalize_numbers(Value::Object(object))
    }

    /// Serializes the control response as a JSONL record.
    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }
}

/// A client request to cancel a pending control operation by request ID.
#[derive(Debug, Clone, PartialEq, Eq, JsonSchema)]
#[schemars(with = "ControlCancelRequestWire")]
pub struct ControlCancelRequest {
    /// 要取消的那条控制请求的 ID；没有匹配的在途请求时接收方应忽略。
    pub request_id: String,
}

impl Serialize for ControlRequest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ControlRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(&Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl Serialize for ControlResponse {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ControlResponse {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(&Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl Serialize for ControlCancelRequest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ControlCancelRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(&Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl ControlCancelRequest {
    /// Acknowledge a cancellation after the host has handled the request.
    pub fn acknowledge(&self) -> ControlResponse {
        ControlResponse::Success {
            request_id: self.request_id.clone(),
            response: None,
        }
    }

    /// Decodes and validates a control cancellation envelope.
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = envelope(value, "control_cancel_request")?;
        Ok(Self {
            request_id: request_id(object, "request_id")?.into(),
        })
    }

    /// Builds the wire JSON object for this cancellation.
    pub fn to_json_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("type".into(), "control_cancel_request".into());
        object.insert("request_id".into(), self.request_id.as_str().into());
        Value::Object(object)
    }

    /// Serializes the cancellation as a JSONL record.
    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }
}

fn envelope<'a>(
    value: &'a Value,
    message_type: &'static str,
) -> Result<&'a Map<String, Value>, ProtocolError> {
    let object = value
        .as_object()
        .ok_or_else(|| ProtocolError::invalid_type(message_type, "an object", Some(value)))?;
    if required_string(object, "type")? != message_type {
        return Err(ProtocolError::UnexpectedFieldValue {
            field: "type".into(),
            expected: message_type,
        });
    }
    Ok(object)
}

pub(crate) fn request_id<'a>(
    object: &'a Map<String, Value>,
    field: &'static str,
) -> Result<&'a str, ProtocolError> {
    string_at(
        object.get("request_id").or_else(|| object.get("requestId")),
        field,
    )
}
