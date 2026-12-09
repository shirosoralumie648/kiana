//! Wire result envelopes that correlate replies with their control requests.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::ControlResponse;
use crate::control_schema::ControlResponseWire;
use crate::jsonl::serialize_json_line;
use crate::{ErrorInfo, ProtocolError};

/// A control response with optional structured error details on the wire.
/// Plain responses remain readable by clients that only consume the legacy envelope.
#[derive(Debug, Clone, PartialEq, JsonSchema)]
#[schemars(with = "ControlResponseWire")]
pub struct ControlResponseFrame {
    response: ControlResponse,
    error_info: Option<ErrorInfo>,
}

impl ControlResponseFrame {
    /// Build a failure with both a human-readable message and structured diagnostics.
    pub fn error(request_id: String, error_info: ErrorInfo) -> Self {
        Self {
            response: ControlResponse::Error {
                request_id,
                error: error_info.message.clone(),
            },
            error_info: Some(error_info),
        }
    }

    /// Borrows the legacy-compatible response envelope.
    pub fn response(&self) -> &ControlResponse {
        &self.response
    }

    /// Borrows structured diagnostic details attached to a failed response, if present.
    pub fn error_info(&self) -> Option<&ErrorInfo> {
        self.error_info.as_ref()
    }

    /// Decodes the response envelope and validates structured details on a failure.
    pub fn from_json_value(value: &Value) -> Result<Self, ProtocolError> {
        let response = ControlResponse::from_json_value(value)?;
        let mut frame = Self::from(response);
        if matches!(frame.response, ControlResponse::Error { .. }) {
            let details = &value["response"]["error_info"];
            frame.error_info = Option::<ErrorInfo>::deserialize(details).map_err(|_| {
                ProtocolError::UnexpectedFieldValue {
                    field: "response.error_info".into(),
                    expected: "a structured error with code, message, and retryable fields, or null",
                }
            })?;
        }
        Ok(frame)
    }

    /// Builds the legacy response with optional structured error details.
    pub fn to_json_value(&self) -> Value {
        let mut value = self.response.to_json_value();
        if let Some(error) = &self.error_info {
            value["response"]["error_info"] = kiana_json::normalize_numbers(
                serde_json::to_value(error).expect("serializable error information"),
            );
        }
        value
    }

    /// Serializes the response frame as a JSONL record.
    pub fn to_json_line(&self) -> String {
        serialize_json_line(&self.to_json_value())
    }
}

impl From<ControlResponse> for ControlResponseFrame {
    fn from(response: ControlResponse) -> Self {
        Self {
            response,
            error_info: None,
        }
    }
}

impl Serialize for ControlResponseFrame {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ControlResponseFrame {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_json_value(&Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}
