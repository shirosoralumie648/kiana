//! Negotiates v3 schema, client capabilities, and per-connection limits.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::errors::{ErrorCode, ProtocolError};
use super::framing::MAX_LINE_BYTES;
use super::{SCHEMA_VERSION, TRANSPORT_VERSION, manifest, safe_seq, serialize_seq};

/// Default cap on requests in flight for a negotiated connection.
pub const MAX_IN_FLIGHT: usize = 64;
/// Default server heartbeat interval in milliseconds.
pub const HEARTBEAT_MS: u64 = 15_000;
/// Heartbeat silence after which clients consider the server offline, in milliseconds.
pub const OFFLINE_AFTER_MS: u64 = 3 * HEARTBEAT_MS;
/// Default maximum number of events in a foreground delta.
pub const MAX_DELTA_EVENTS: usize = 500;
/// Default maximum encoded foreground delta size in bytes.
pub const MAX_DELTA_BYTES: usize = 1024 * 1024;
/// Default maximum number of Works in a foreground snapshot.
pub const SNAPSHOT_MAX_WORKS: usize = 200;
/// Default maximum attachment size in bytes.
pub const ATTACHMENT_BYTES: usize = MAX_LINE_BYTES;
/// Default maximum encoded diff size in bytes.
pub const DIFF_BYTES: usize = MAX_DELTA_BYTES;
/// Default reconnect delay schedule in milliseconds.
pub const RECONNECT_BACKOFF_MS: [u64; 3] = [250, 500, 1000];

wire_enum!("Permissions negotiated for a control client.", Capability {
    Read => "read",
    Control => "control",
    Administer => "administer",
});

wire_enum!("Intended use of a control-plane connection.", ClientPurpose {
    Tui => "tui",
    Desktop => "desktop",
    Headless => "headless",
    DaemonRpc => "daemon-rpc",
    Extension => "extension",
    Test => "test",
});

/// Minimum and maximum schema versions accepted by a protocol peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionRange {
    pub min: u32,
    pub max: u32,
}

/// Client identity and capabilities supplied at initial negotiation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientHello {
    pub purpose: ClientPurpose,
    pub locale: Option<String>,
}

/// Negotiation request carrying schema choices, authentication, and client limits.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloRequest {
    pub protocol: VersionRange,
    pub protocol_schema: Option<VersionRange>,
    pub client: ClientHello,
    #[serde(default)]
    pub features: Vec<String>,
    pub token: Option<String>,
    pub limits: Option<RequestedLimits>,
}

/// Minimum, default, and maximum approval lifetime in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TtlBounds {
    pub min: u64,
    pub default: u64,
    pub max: u64,
}

/// Allowed and default approval lifetimes in milliseconds.
pub const APPROVAL_TTL_MS: TtlBounds = TtlBounds {
    min: 60_000,
    default: 600_000,
    max: 3_600_000,
};

/// Bounds on the event history available for subscription replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventRetention {
    pub max_events: usize,
    pub max_age_ms: u64,
}

/// Maximum preview sizes advertised to clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewLimits {
    pub text: usize,
    pub page: usize,
    pub diff: usize,
}

/// Negotiated per-connection request, replay, preview, and payload bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub max_line_bytes: usize,
    pub max_in_flight: usize,
    pub heartbeat_ms: u64,
    pub approval_ttl_ms: TtlBounds,
    pub event_retention: EventRetention,
    pub attachment_bytes: usize,
    pub diff_bytes: usize,
    pub snapshot_max_works: usize,
    pub delta_max_events: usize,
    pub delta_max_bytes: usize,
    pub preview: PreviewLimits,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_line_bytes: MAX_LINE_BYTES,
            max_in_flight: MAX_IN_FLIGHT,
            heartbeat_ms: HEARTBEAT_MS,
            approval_ttl_ms: APPROVAL_TTL_MS,
            event_retention: EventRetention {
                max_events: 100_000,
                max_age_ms: 604_800_000,
            },
            attachment_bytes: ATTACHMENT_BYTES,
            diff_bytes: DIFF_BYTES,
            snapshot_max_works: SNAPSHOT_MAX_WORKS,
            delta_max_events: MAX_DELTA_EVENTS,
            delta_max_bytes: MAX_DELTA_BYTES,
            preview: PreviewLimits {
                text: 4096,
                page: 65_536,
                diff: 32_768,
            },
        }
    }
}

/// Client preferences for lower per-connection limits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestedLimits {
    pub max_line_bytes: Option<usize>,
    pub max_in_flight: Option<usize>,
    pub heartbeat_ms: Option<u64>,
    pub approval_ttl_ms: Option<TtlBounds>,
}

impl Limits {
    /// Applies client limit preferences within the server's allowed bounds.
    pub fn negotiate(self, request: RequestedLimits) -> Self {
        let ttl = request.approval_ttl_ms.unwrap_or(self.approval_ttl_ms);
        let min = self
            .approval_ttl_ms
            .min
            .clamp(APPROVAL_TTL_MS.min, APPROVAL_TTL_MS.max);
        let max = ttl.max.clamp(
            min,
            self.approval_ttl_ms.max.clamp(min, APPROVAL_TTL_MS.max),
        );
        let max_line_bytes = self.max_line_bytes.clamp(1, MAX_LINE_BYTES);
        Self {
            max_line_bytes: request
                .max_line_bytes
                .unwrap_or(max_line_bytes)
                .clamp(1, max_line_bytes),
            max_in_flight: request
                .max_in_flight
                .unwrap_or(self.max_in_flight)
                .clamp(1, self.max_in_flight.max(1)),
            heartbeat_ms: request
                .heartbeat_ms
                .unwrap_or(self.heartbeat_ms)
                .clamp(1, self.heartbeat_ms.max(1)),
            approval_ttl_ms: TtlBounds {
                min,
                max,
                default: ttl
                    .default
                    .min(self.approval_ttl_ms.default)
                    .clamp(min, max),
            },
            ..self
        }
    }
}

/// Identity of the server presented during negotiation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerIdentity {
    pub name: String,
    pub version: String,
    pub build: String,
}

/// Authenticated client identity and expiry associated with a connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientIdentity {
    pub client_id: String,
    pub principal_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
    pub purpose: ClientPurpose,
    pub expires_at_ms: Option<u64>,
}

/// Agreed schema, feature, identity, and limit values returned to the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloResponse {
    pub protocol: u32,
    pub protocol_schema: u32,
    pub schema_version: u32,
    pub work_ledger_schema: u32,
    pub server: ServerIdentity,
    pub identity: ClientIdentity,
    pub features: Vec<String>,
    pub capabilities: Vec<Capability>,
    pub locale: String,
    pub limits: Limits,
    pub effective_limits: Limits,
    pub server_time_ms: u64,
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub last_seq: u64,
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub ack_watermark: u64,
    pub session_id: String,
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub watermark_seq: u64,
    pub legacy_projection: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub storage_epoch: Option<StorageEpoch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_trusted: Option<bool>,
}

/// Epoch of a server storage component advertised during negotiation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageEpoch {
    pub epoch: u64,
}

/// Connection limits returned to clients using the earlier schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyLimits {
    pub max_line_bytes: usize,
    pub max_in_flight: usize,
    pub heartbeat_ms: u64,
    pub approval_ttl_ms: u64,
}

/// Negotiation result encoded for an earlier protocol schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyHelloResponse {
    pub protocol: u32,
    pub server: ServerIdentity,
    pub limits: LegacyLimits,
    pub schema_version: u32,
    pub legacy_projection: bool,
}

/// Negotiation result in the response form appropriate for the agreed schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NegotiatedHello {
    Legacy(LegacyHelloResponse),
    Current(Box<HelloResponse>),
}

/// Tracks protocol negotiation and initialization for a connection.
#[derive(Debug, Default)]
pub struct Handshake {
    initialized: bool,
}

impl Handshake {
    /// The host authenticates the connection before supplying its identity and grants.
    pub fn negotiate(
        &mut self,
        request: &HelloRequest,
        mut server: HelloResponse,
    ) -> Result<NegotiatedHello, ProtocolError> {
        if self.initialized {
            return Err(ProtocolError::new(ErrorCode::AlreadyInitialized));
        }
        let protocol = request.protocol;
        if protocol.min > TRANSPORT_VERSION || protocol.max < TRANSPORT_VERSION {
            return Err(version_error(TRANSPORT_VERSION));
        }
        if request
            .protocol_schema
            .is_some_and(|range| range.min > range.max)
        {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        }
        if request
            .protocol_schema
            .is_some_and(|range| range.min > SCHEMA_VERSION)
        {
            return Err(version_error(SCHEMA_VERSION));
        }
        if [server.watermark_seq, server.last_seq, server.ack_watermark]
            .into_iter()
            .any(|seq| seq > super::MAX_SAFE_SEQ)
            || server.ack_watermark > server.watermark_seq
            || server.watermark_seq > server.last_seq
        {
            return Err(ProtocolError::new(ErrorCode::InvalidParams));
        }
        self.initialized = true;
        server.effective_limits = server.limits.negotiate(request.limits.unwrap_or_default());
        if request
            .protocol_schema
            .is_none_or(|range| range.max < SCHEMA_VERSION)
        {
            let limits = server.effective_limits;
            return Ok(NegotiatedHello::Legacy(LegacyHelloResponse {
                protocol: TRANSPORT_VERSION,
                server: server.server,
                limits: LegacyLimits {
                    max_line_bytes: limits.max_line_bytes,
                    max_in_flight: limits.max_in_flight,
                    heartbeat_ms: limits.heartbeat_ms,
                    approval_ttl_ms: limits.approval_ttl_ms.default,
                },
                schema_version: 1,
                legacy_projection: true,
            }));
        }
        server.protocol = TRANSPORT_VERSION;
        server.protocol_schema = SCHEMA_VERSION;
        server.schema_version = SCHEMA_VERSION;
        server.legacy_projection = false;
        server
            .features
            .retain(|feature| request.features.contains(feature));
        server.locale = match request.client.locale.as_deref() {
            None | Some("zh-CN") => "zh-CN",
            _ => "en",
        }
        .into();
        if server.work_ledger_schema > SCHEMA_VERSION {
            server
                .capabilities
                .retain(|capability| *capability == Capability::Read);
        }
        Ok(NegotiatedHello::Current(Box::new(server)))
    }

    /// Rejects requests before negotiation has completed.
    pub fn require_initialized(&self) -> Result<(), ErrorCode> {
        if self.initialized {
            Ok(())
        } else {
            Err(ErrorCode::NotInitialized)
        }
    }
}

fn version_error(supported: u32) -> ProtocolError {
    ProtocolError::with_data(
        ErrorCode::ProtocolVersion,
        json!({"supported": {"min": supported, "max": supported}}),
    )
}

/// Negotiated capabilities and connection state used to authorize a protocol method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MethodAccess<'a> {
    pub ledger_schema: u32,
    pub negotiated_schema: u32,
    pub capabilities: &'a [Capability],
    pub contract_matches: bool,
    pub legacy_write: bool,
}

impl MethodAccess<'_> {
    /// Checks whether this connection may call the given method.
    pub fn authorize(self, method: &str) -> Result<(), ProtocolError> {
        let spec = manifest()["methods"]
            .get(method)
            .ok_or_else(|| ProtocolError::new(ErrorCode::MethodNotFound))?;
        if spec["deprecated"] == true
            && (spec["disabled"] == true || self.negotiated_schema >= SCHEMA_VERSION)
        {
            return Err(ProtocolError::with_data(
                ErrorCode::DeprecatedMethod,
                json!({"replaced_by": spec["replaced_by"]}),
            ));
        }
        if self.negotiated_schema < SCHEMA_VERSION && spec["since"] == SCHEMA_VERSION {
            return Err(ProtocolError::new(ErrorCode::UnsupportedSchema));
        }
        if spec["deferred"] == true {
            return Err(ProtocolError::new(ErrorCode::FeatureDeferred));
        }
        let required = match spec["access"].as_str() {
            Some("read") => Capability::Read,
            Some("control") => Capability::Control,
            Some("administer") => Capability::Administer,
            _ => return Ok(()),
        };
        if required != Capability::Read
            && (self.ledger_schema > SCHEMA_VERSION
                || !self.contract_matches
                || (spec["legacy"] == true && !self.legacy_write))
        {
            return Err(ProtocolError::new(ErrorCode::UnsupportedSchema));
        }
        if !self.capabilities.contains(&required) {
            return Err(ProtocolError::new(ErrorCode::CapabilityDenied));
        }
        Ok(())
    }
}

wire_enum!("Availability state of a server connector.", ConnectorState { Deferred => "deferred", Disabled => "disabled" });

/// Authentication state and active connection capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthStatus {
    pub schema_version: u32,
    pub work_ledger_schema: u32,
    pub identity: ClientIdentity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_oauth: Option<ConnectorState>,
}

/// Request to revoke a previously authorized client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthRevoke {
    pub client_id: String,
}

/// Expiry information for a renewed client credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthRenewed {
    pub expires_at_ms: u64,
}

/// Request to set one or more configuration values with a version guard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigSet {
    pub scope: String,
    pub key: String,
    pub value: serde_json::Value,
    pub expected_version: Option<u64>,
}

/// Request to read the available configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigGet {
    pub scope: Option<String>,
    pub key: Option<String>,
}

/// Configuration projection returned to a client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigResponse {
    pub schema_version: u32,
    pub work_ledger_schema: u32,
    pub version: u64,
    pub values: serde_json::Map<String, serde_json::Value>,
}

/// Event describing a configuration update and its version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigChanged {
    pub scope: String,
    pub key: String,
    pub version: u64,
}

/// Acknowledgment of the version that was applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionApplied {
    pub version: u64,
}

/// Event notifying a client that access has been revoked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerRevoked {
    pub client_id: String,
}

/// Request to shut down the serving control connection or host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shutdown {
    pub reason: String,
}

/// Resume cursor and options for an event subscription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeParams {
    pub session_id: String,
    pub since: Option<u64>,
}

/// Client acknowledgment of an observed sequence watermark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionAck {
    #[serde(deserialize_with = "safe_seq", serialize_with = "serialize_seq")]
    pub seq: u64,
}
