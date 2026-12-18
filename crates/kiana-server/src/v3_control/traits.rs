//! Domain and clock interfaces consumed by the v3 control dispatcher.

use async_trait::async_trait;
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION,
    commands::{
        ApprovalCas, ApprovalDecide, ApprovalRevokeGrant, GrantRevoked, WorkCommandRequest,
    },
    envelope::Request,
    errors::{ErrorCode, ProtocolError},
    foreground::ForegroundSnapshot,
    partitions::WorkHeader,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// Result returned by a control-plane domain or dispatcher operation.
pub type ProtocolResult<T> = Result<T, ProtocolError>;

/// Time source for protocol expiry, sequenced events, and deterministic tests.
pub trait Clock {
    /// Returns the current Unix epoch time in milliseconds.
    fn now_ms(&self) -> u64;
}

impl<T: Clock + ?Sized> Clock for std::sync::Arc<T> {
    fn now_ms(&self) -> u64 {
        (**self).now_ms()
    }
}

/// Production clock backed by the system's wall time.
#[derive(Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        kiana_session::approval_broker::now_ms()
    }
}

/// Observable checkpoints of request handling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchStage {
    Parse,
    Queue,
    Execute,
    Persist,
}

/// Returns a protocol cancellation error if the request token has been cancelled.
pub fn check_cancelled(token: &CancellationToken) -> ProtocolResult<()> {
    if token.is_cancelled() {
        // The frozen error enum has no cancellation code.
        Err(ProtocolError::with_data(
            ErrorCode::Invalid,
            json!({"state": "Cancelled"}),
        ))
    } else {
        Ok(())
    }
}

/// Builds a protocol error using the default message for its stable code.
pub fn wire_error(code: ErrorCode) -> ProtocolError {
    ProtocolError::new(code)
}

/// Domain read response before the dispatcher wraps it for the wire.
#[derive(Debug)]
pub enum ReadData {
    View(Value),
    Page(Vec<(String, Value)>),
    Inbox(Vec<(String, Value)>),
    Counts(Value),
    Detail(Value, String),
}

/// Domain mutation result and any facts that should be published after it commits.
#[derive(Debug)]
pub struct Mutation<T> {
    pub result: T,
    pub fact: Option<Fact>,
}

impl<T> Mutation<T> {
    /// Wraps a result that produces no new domain facts.
    pub fn unchanged(result: T) -> Self {
        Self { result, fact: None }
    }
}

/// Domain event payload before the dispatcher assigns its wire sequence.
#[derive(Debug)]
pub struct Fact {
    pub event_type: &'static str,
    pub work: Option<WorkHeader>,
    pub payload: Value,
}

/// Identity, time, and cancellation state supplied to a domain operation.
pub struct RequestContext<'a> {
    pub client_id: &'a str,
    pub now_ms: u64,
    pub trace_id: &'a str,
    pub cancellation: &'a CancellationToken,
}

/// Read-side interface for session, Work, and foreground snapshot data.
#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait ForegroundSource {
    async fn extend_snapshot(
        &self,
        _snapshot: &mut Value,
        _token: &CancellationToken,
    ) -> ProtocolResult<()> {
        Ok(())
    }

    /// Returns the ID of the session behind the control plane.
    fn session_id(&self) -> String;

    async fn ledger_schema(&self) -> ProtocolResult<u32> {
        Ok(SCHEMA_VERSION)
    }

    async fn checkpoint(
        &self,
        _stage: DispatchStage,
        token: &CancellationToken,
    ) -> ProtocolResult<()> {
        check_cancelled(token)
    }

    /// Reads the current foreground snapshot with cancellation support.
    async fn snapshot(&self, token: &CancellationToken) -> ProtocolResult<ForegroundSnapshot>;

    /// Reads the projected header for the requested Work.
    async fn work_header(
        &self,
        work_uid: &str,
        token: &CancellationToken,
    ) -> ProtocolResult<WorkHeader>;

    /// Reads a typed partition for the current request.
    async fn read(
        &self,
        request: &Request,
        as_of_seq: u64,
        token: &CancellationToken,
    ) -> ProtocolResult<ReadData>;

    /// Returns the minimum sequence available for replay at the current watermark.
    fn earliest_seq(&self, watermark: u64) -> u64 {
        watermark
    }
}

/// Domain interface for applying Work and session mutation commands.
#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait WorkCommandSink {
    /// Local desktop sessions can address Agent or PM Home with no Work lease.
    /// Remote execution domains continue to require an owned lease.
    fn allows_unfocused_prompt(&self) -> bool {
        false
    }

    /// Persist validated inbox facts before publishing their in-memory projection.
    /// Test or transient sources may keep only the dispatcher's session-local state.
    fn record_inbox_action(&self, _ids: &[String], _read: bool) -> ProtocolResult<()> {
        Ok(())
    }

    /// Reports advertised session command features supported by this domain.
    fn session_features(&self) -> &[&'static str] {
        &[]
    }

    /// Validates and executes a Work mutation using its request context.
    async fn work_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>>;

    async fn session_command(
        &self,
        _request: &Request,
        _context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        Err(wire_error(ErrorCode::NotImplemented))
    }

    async fn session_command_with_events(
        &self,
        request: &Request,
        context: &RequestContext<'_>,
        _fanout: &std::sync::Arc<super::fanout::Fanout>,
    ) -> ProtocolResult<Mutation<Value>> {
        self.session_command(request, context).await
    }
}

/// Domain interface for applying a decision to a pending approval.
#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait ApprovalSink {
    /// Validates and records an approval decision for the supplied request.
    async fn decide(
        &self,
        request: &ApprovalDecide,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<ApprovalCas>>;

    async fn revoke_grant(
        &self,
        _request: &ApprovalRevokeGrant,
        _context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<GrantRevoked>> {
        Err(wire_error(ErrorCode::NotImplemented))
    }

    async fn expire(&self, _context: &RequestContext<'_>) -> ProtocolResult<Vec<Fact>> {
        Ok(Vec::new())
    }
}

/// Domain interface for mutating Work acceptance state.
#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait AcceptanceSink {
    /// Applies a command against the bound Work acceptance record.
    async fn acceptance_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>>;
}
