//! Versions and capabilities for the headless initialization handshake.

mod event_profile;

pub use event_profile::EventProfile;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::HostToolDefinition;
use crate::jsonl::DEFAULT_MAX_LINE_BYTES;
use crate::{ErrorInfo, PROTOCOL_VERSION, ProtocolError, ProtocolErrorCode, string_at};

const VERSION_PATTERN: &str = r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$";

/// Inclusive protocol version range. Each `major.minor` component is a decimal u32.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VersionRange {
    /// Lowest accepted protocol version.
    #[schemars(regex(pattern = VERSION_PATTERN))]
    pub min: String,
    /// Highest accepted protocol version.
    #[schemars(regex(pattern = VERSION_PATTERN))]
    pub max: String,
}

impl Default for VersionRange {
    fn default() -> Self {
        Self {
            min: PROTOCOL_VERSION.into(),
            max: PROTOCOL_VERSION.into(),
        }
    }
}

/// Identifies the client initiating the handshake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClientInfo {
    /// Name of the client application.
    pub name: String,
    /// Version of the client application.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Features declared by the server. Omitted capabilities are disabled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ProtocolCapabilities {
    /// Whether the server accepts multimodal input.
    pub multimodal_input: bool,
    /// Whether the server can emit Work events.
    pub work_events: bool,
    /// Whether the server can emit subagent events.
    pub subagent_events: bool,
    /// Whether the server supports structured output.
    pub structured_output: bool,
    /// Whether experimental protocol features are enabled.
    pub experimental: bool,
}

/// Client offer for the protocol version, event filtering, and frame size.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InitializeRequest {
    /// Inclusive range of protocol versions the client supports.
    pub protocol_version: VersionRange,
    /// Optional identification of the client application.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_info: Option<ClientInfo>,
    /// Wire event types the client asks the server to omit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opt_out_events: Vec<String>,
    /// Maximum JSONL frame size in bytes requested by the client.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub max_line_bytes: Option<usize>,
    /// Optional preset for reducing event volume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_profile: Option<EventProfile>,
    /// Tool definitions implemented by the initializing SDK client.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub host_tools: Vec<HostToolDefinition>,
}

/// Handshake response with the selected protocol settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InitializeResponse {
    /// Protocol version selected for this connection.
    #[schemars(regex(pattern = VERSION_PATTERN))]
    pub protocol_version: String,
    /// Inclusive range of protocol versions the server supports.
    pub supported_versions: VersionRange,
    /// Features the server can provide.
    pub capabilities: ProtocolCapabilities,
    /// Wire event types omitted for this connection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opt_out_events: Vec<String>,
    /// Negotiated maximum JSONL frame size in bytes.
    #[schemars(range(min = 1))]
    pub max_line_bytes: usize,
    /// Selected event preset; omission means the full stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_profile: Option<EventProfile>,
}

impl InitializeRequest {
    pub(super) fn from_request_body(body: &Map<String, Value>) -> Result<Self, ProtocolError> {
        let protocol_version = body.get("protocol_version");
        let protocol_version = VersionRange::deserialize(protocol_version.unwrap_or(&Value::Null))
            .map_err(|_| diagnose_version_range(protocol_version))?;
        let client_info = body.get("client_info");
        let client_info = Option::<ClientInfo>::deserialize(client_info.unwrap_or(&Value::Null))
            .map_err(|_| diagnose_client_info(client_info))?;
        let opt_out_events = match body.get("opt_out_events") {
            None => Vec::new(),
            Some(Value::Array(events)) => events
                .iter()
                .enumerate()
                .map(|(index, event)| {
                    event.as_str().map(str::to_owned).ok_or_else(|| {
                        ProtocolError::invalid_type(
                            format!("request.opt_out_events[{index}]"),
                            "a string",
                            Some(event),
                        )
                    })
                })
                .collect::<Result<_, _>>()?,
            value => {
                return Err(ProtocolError::invalid_type(
                    "request.opt_out_events",
                    "an array of strings",
                    value,
                ));
            }
        };
        let max_line_bytes = body.get("max_line_bytes");
        let max_line_bytes = Option::<usize>::deserialize(max_line_bytes.unwrap_or(&Value::Null))
            .map_err(|_| {
            ProtocolError::invalid_type(
                "request.max_line_bytes",
                "an unsigned integer in range or null",
                max_line_bytes,
            )
        })?;
        let host_tools = body.get("host_tools");
        let host_tools = host_tools
            .map(Vec::<HostToolDefinition>::deserialize)
            .transpose()
            .map_err(|_| {
                ProtocolError::invalid_type(
                    "request.host_tools",
                    "an array of host tool definitions",
                    host_tools,
                )
            })?
            .unwrap_or_default();
        Ok(Self {
            protocol_version,
            client_info,
            opt_out_events,
            max_line_bytes,
            event_profile: EventProfile::from_request_body(body)?,
            host_tools,
        })
    }

    /// Select a supported version and negotiate the frame size.
    /// The transport applies the returned capabilities, event filters, and size limit.
    pub fn negotiate(
        &self,
        capabilities: ProtocolCapabilities,
    ) -> Result<InitializeResponse, ErrorInfo> {
        let range = &self.protocol_version;
        let min = parse_version(&range.min).ok_or_else(|| invalid_version("min"))?;
        let max = parse_version(&range.max).ok_or_else(|| invalid_version("max"))?;
        if min > max {
            return Err(ErrorInfo::new(
                ProtocolErrorCode::InvalidRequest,
                format!(
                    "Invalid 'request.protocol_version' range: min=\"{}\", max=\"{}\". Expected min <= max.",
                    range.min, range.max
                ),
                false,
            ));
        }
        let selected = parse_version(PROTOCOL_VERSION).expect("the server version is valid");
        let supported_versions = VersionRange::default();
        if selected < min || selected > max {
            let mut error = ErrorInfo::new(
                ProtocolErrorCode::UnsupportedVersion,
                format!(
                    "Unsupported 'request.protocol_version' range [{}, {}]. Server supports [{}, {}].",
                    range.min, range.max, supported_versions.min, supported_versions.max
                ),
                false,
            );
            error.details = Some(json!({
                "requested_versions": range,
                "supported_versions": supported_versions
            }));
            return Err(error);
        }
        let max_line_bytes = self.max_line_bytes.unwrap_or(DEFAULT_MAX_LINE_BYTES);
        if max_line_bytes == 0 {
            return Err(ErrorInfo::new(
                ProtocolErrorCode::InvalidRequest,
                "Invalid 'request.max_line_bytes': expected a positive byte count, got 0.",
                false,
            ));
        }
        Ok(InitializeResponse {
            protocol_version: PROTOCOL_VERSION.into(),
            supported_versions,
            capabilities,
            opt_out_events: self.opt_out_events.clone(),
            max_line_bytes: max_line_bytes.min(DEFAULT_MAX_LINE_BYTES),
            event_profile: self.event_profile,
        })
    }
}

fn diagnose_version_range(value: Option<&Value>) -> ProtocolError {
    let Some(object) = value.and_then(Value::as_object) else {
        return ProtocolError::invalid_type("request.protocol_version", "an object", value);
    };
    let result = string_at(object.get("min"), "request.protocol_version.min")
        .and_then(|_| string_at(object.get("max"), "request.protocol_version.max"));
    result.err().unwrap_or(ProtocolError::UnexpectedFieldValue {
        field: "request.protocol_version".into(),
        expected: "an object with string fields \"min\" and \"max\"",
    })
}

fn diagnose_client_info(value: Option<&Value>) -> ProtocolError {
    let Some(object) = value.and_then(Value::as_object) else {
        return ProtocolError::invalid_type("request.client_info", "an object or null", value);
    };
    if let Err(error) = string_at(object.get("name"), "request.client_info.name") {
        return error;
    }
    ProtocolError::invalid_type(
        "request.client_info.version",
        "a string or null",
        object.get("version"),
    )
}

fn invalid_version(bound: &str) -> ErrorInfo {
    ErrorInfo::new(
        ProtocolErrorCode::InvalidRequest,
        format!(
            "Invalid 'request.protocol_version.{bound}': expected \"major.minor\" with decimal u32 components and no leading zeros."
        ),
        false,
    )
}

fn parse_version(version: &str) -> Option<(u32, u32)> {
    fn component(text: &str) -> Option<u32> {
        if (text.len() > 1 && text.starts_with('0')) || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    }

    let (major, minor) = version.split_once('.')?;
    Some((component(major)?, component(minor)?))
}
