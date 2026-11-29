//! Headless 控制请求、响应与取消消息。

use serde_json::{Map, Value};

use crate::jsonl::serialize_json_line;
use crate::permission::PermissionPromptRequest;
use crate::{ProtocolError, required_string};

/// 只归一化消息外层与响应信封的 ID，保留工具参数和响应数据中的同名字段。
pub fn normalize_request_id_aliases(value: &mut Value) {
    fn normalize(object: &mut Map<String, Value>) {
        if let Some(alias) = object.shift_remove("requestId") {
            object.entry("request_id").or_insert(alias);
        }
    }

    if let Some(object) = value.as_object_mut() {
        normalize(object);
        if let Some(Value::Object(response)) = object.get_mut("response") {
            normalize(response);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlRequest {
    pub request_id: String,
    pub request: ControlRequestPayload,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ControlRequestPayload {
    CanUseTool(PermissionPromptRequest),
    Interrupt,
    EndSession,
    Unknown { subtype: String, raw: Value },
}

impl ControlRequest {
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = envelope(value, "control_request")?;
        let request = object
            .get("request")
            .filter(|request| !request.is_null())
            .ok_or(ProtocolError::MissingRequest)?;
        let body = request
            .as_object()
            .ok_or(ProtocolError::ExpectedObject("request"))?;
        let request = match required_string(body, "subtype")? {
            "can_use_tool" => ControlRequestPayload::CanUseTool(
                PermissionPromptRequest::from_json_value(request)?,
            ),
            "interrupt" => ControlRequestPayload::Interrupt,
            "end_session" => ControlRequestPayload::EndSession,
            subtype => ControlRequestPayload::Unknown {
                subtype: subtype.into(),
                raw: request.clone(),
            },
        };
        Ok(Self {
            request_id: request_id(object)?.into(),
            request,
        })
    }

    pub fn to_json_value(&self) -> Value {
        let mut request = Map::new();
        match &self.request {
            ControlRequestPayload::CanUseTool(prompt) => {
                request.insert("subtype".into(), "can_use_tool".into());
                prompt.write_fields(&mut request);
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

    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ControlResponse {
    Success {
        request_id: String,
        response: Option<Value>,
    },
    Error {
        request_id: String,
        error: String,
    },
}

impl ControlResponse {
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = envelope(value, "control_response")?;
        let response = object
            .get("response")
            .and_then(Value::as_object)
            .ok_or(ProtocolError::ExpectedObject("response"))?;
        let request_id = request_id(response)?.into();
        match required_string(response, "subtype")? {
            "success" => Ok(Self::Success {
                request_id,
                response: response.get("response").cloned(),
            }),
            "error" => Ok(Self::Error {
                request_id,
                error: required_string(response, "error")?.into(),
            }),
            _ => Err(ProtocolError::InvalidField("subtype")),
        }
    }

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

    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlCancelRequest {
    pub request_id: String,
}

impl ControlCancelRequest {
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let object = envelope(value, "control_cancel_request")?;
        Ok(Self {
            request_id: request_id(object)?.into(),
        })
    }

    pub fn to_json_value(&self) -> Value {
        let mut object = Map::new();
        object.insert("type".into(), "control_cancel_request".into());
        object.insert("request_id".into(), self.request_id.as_str().into());
        Value::Object(object)
    }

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
        .ok_or(ProtocolError::ExpectedObject(message_type))?;
    if required_string(object, "type")? != message_type {
        return Err(ProtocolError::InvalidField("type"));
    }
    Ok(object)
}

fn request_id(object: &Map<String, Value>) -> Result<&str, ProtocolError> {
    object
        .get("request_id")
        .or_else(|| object.get("requestId"))
        .and_then(Value::as_str)
        .ok_or(ProtocolError::InvalidField("request_id"))
}
