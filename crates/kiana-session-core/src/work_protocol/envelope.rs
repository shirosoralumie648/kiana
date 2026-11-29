use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::errors::{ErrorCode, ProtocolError};
use super::{SCHEMA_VERSION, TRANSPORT_VERSION, safe_seq, serialize_seq};

pub const EVENT_FIELDS: [&str; 15] = [
    "schema_version",
    "kind",
    "type",
    "work_uid",
    "contract_hash",
    "revision",
    "owner_epoch",
    "seq",
    "watermark",
    "origin",
    "ids",
    "invalidates",
    "evidence_refs",
    "payload",
    "trace_id",
];
pub const ENVELOPE_EVENT_FIELDS: usize = EVENT_FIELDS.len();

wire_enum!(EventKind { Event => "event" });

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub v: u32,
    pub id: String,
    pub method: String,
    pub params: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResultResponse {
    pub v: u32,
    pub id: String,
    pub result: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub v: u32,
    pub id: String,
    pub error: ProtocolError,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Response {
    Result(ResultResponse),
    Error(ErrorResponse),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub v: u32,
    pub schema_version: u32,
    pub kind: EventKind,
    #[serde(rename = "type")]
    pub event_type: String,
    pub work_uid: String,
    pub contract_hash: String,
    pub revision: u64,
    pub owner_epoch: u64,
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub seq: u64,
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub watermark: u64,
    pub origin: String,
    pub ids: Vec<String>,
    pub invalidates: Vec<String>,
    pub evidence_refs: Vec<String>,
    pub payload: Value,
    pub trace_id: String,
}

impl EventEnvelope {
    pub fn decode_payload<T: serde::de::DeserializeOwned>(&self) -> Result<T, ErrorCode> {
        decode(self.payload.clone())
    }

    pub fn validate(&self) -> Result<(), ErrorCode> {
        if self.v != TRANSPORT_VERSION || self.schema_version < SCHEMA_VERSION {
            return Err(ErrorCode::UnsupportedSchema);
        }
        if self.seq > super::MAX_SAFE_SEQ || self.watermark > super::MAX_SAFE_SEQ {
            return Err(ErrorCode::UnsupportedSchema);
        }
        if !matches!(self.origin.as_str(), "srv")
            && !self
                .origin
                .strip_prefix("client:")
                .is_some_and(|id| !id.is_empty())
        {
            return Err(ErrorCode::InvalidParams);
        }
        if self.work_uid.is_empty() {
            if !self.contract_hash.is_empty()
                || self.revision != 0
                || self.owner_epoch != 0
                || !self.ids.is_empty()
                || !self.invalidates.is_empty()
                || !self.evidence_refs.is_empty()
            {
                return Err(ErrorCode::InvalidParams);
            }
        } else if self.contract_hash.is_empty() {
            return Err(ErrorCode::InvalidParams);
        }
        if let Some(event) = super::manifest()["events"].get(&self.event_type) {
            let scope = if self.work_uid.is_empty() {
                "session"
            } else {
                "work"
            };
            if event["scope"] != scope && event["scope"] != "both" {
                return Err(ErrorCode::InvalidParams);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    Request(Request),
    Response(Response),
    Event(EventEnvelope),
}

impl Frame {
    pub fn encode(&self) -> Result<String, ErrorCode> {
        use super::framing::encode_frame;

        match self {
            Self::Request(request) => encode_frame(request),
            Self::Response(response) => encode_frame(response),
            Self::Event(event) => {
                event.validate()?;
                encode_frame(event)
            }
        }
    }

    pub fn decode(value: Value) -> Result<Self, ErrorCode> {
        if value["v"].as_u64() != Some(u64::from(TRANSPORT_VERSION)) {
            return Err(if value.get("v").is_none() {
                ErrorCode::InvalidParams
            } else {
                ErrorCode::UnsupportedSchema
            });
        }
        let kind = match value.get("kind") {
            None => None,
            Some(Value::String(kind)) => Some(kind.as_str()),
            Some(_) => return Err(ErrorCode::InvalidParams),
        };
        if kind == Some("event") {
            if ["seq", "watermark"].iter().any(|field| {
                value[field]
                    .as_u64()
                    .is_some_and(|seq| seq > super::MAX_SAFE_SEQ)
            }) {
                return Err(ErrorCode::UnsupportedSchema);
            }
            let event: EventEnvelope = decode(value)?;
            event.validate()?;
            return Ok(Self::Event(event));
        }

        let inferred = match (
            value.get("method").is_some(),
            value.get("result").is_some(),
            value.get("error").is_some(),
        ) {
            (true, false, false) => "command",
            (false, true, false) => "result",
            (false, false, true) => "error",
            _ => "",
        };
        match kind {
            None => {}
            Some("command" | "result" | "error") if kind == Some(inferred) => {}
            Some("command" | "result" | "error") => return Err(ErrorCode::InvalidParams),
            _ => return Err(ErrorCode::UnsupportedSchema),
        }
        match inferred {
            "command" => decode(value).map(Self::Request),
            "result" => decode(value).map(|result| Self::Response(Response::Result(result))),
            "error" => decode(value).map(|error| Self::Response(Response::Error(error))),
            _ => Err(ErrorCode::InvalidParams),
        }
    }
}

pub(crate) fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, ErrorCode> {
    serde_json::from_value(value).map_err(|_| ErrorCode::InvalidParams)
}

impl Request {
    pub fn decode_params<T: serde::de::DeserializeOwned>(&self) -> Result<T, ErrorCode> {
        if self.params.keys().any(|key| {
            matches!(
                key.as_str(),
                "origin" | "client_id" | "principal_id" | "tenant_id" | "offset"
            ) && !(key == "client_id" && self.method == "auth.revoke")
                && !(key == "principal_id" && self.method == "portfolio.list")
        }) {
            return Err(ErrorCode::InvalidParams);
        }
        if self.method == "hello"
            && self
                .params
                .get("client")
                .and_then(Value::as_object)
                .is_some_and(|client| {
                    ["client_id", "principal_id", "tenant_id"]
                        .iter()
                        .any(|key| client.contains_key(*key))
                })
        {
            return Err(ErrorCode::InvalidParams);
        }
        decode(Value::Object(self.params.clone()))
    }
}
