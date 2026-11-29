use async_trait::async_trait;
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION,
    commands::{ApprovalCas, ApprovalDecide, WorkCommandRequest},
    envelope::Request,
    errors::{ErrorCode, ProtocolError},
    foreground::ForegroundSnapshot,
    partitions::WorkHeader,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub type ProtocolResult<T> = Result<T, ProtocolError>;

pub trait Clock {
    fn now_ms(&self) -> u64;
}

impl<T: Clock + ?Sized> Clock for std::sync::Arc<T> {
    fn now_ms(&self) -> u64 {
        (**self).now_ms()
    }
}

#[derive(Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        kiana_session::approval_broker::now_ms()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchStage {
    Parse,
    Queue,
    Execute,
    Persist,
}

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

pub fn wire_error(code: ErrorCode) -> ProtocolError {
    ProtocolError::new(code)
}

#[derive(Debug)]
pub enum ReadData {
    View(Value),
    Page(Vec<(String, Value)>),
    Inbox(Vec<(String, Value)>),
    Counts(Value),
    Detail(Value, String),
}

#[derive(Debug)]
pub struct Mutation<T> {
    pub result: T,
    pub fact: Option<Fact>,
}

impl<T> Mutation<T> {
    pub fn unchanged(result: T) -> Self {
        Self { result, fact: None }
    }
}

#[derive(Debug)]
pub struct Fact {
    pub event_type: &'static str,
    pub work: Option<WorkHeader>,
    pub payload: Value,
}

pub struct RequestContext<'a> {
    pub client_id: &'a str,
    pub now_ms: u64,
    pub trace_id: &'a str,
    pub cancellation: &'a CancellationToken,
}

#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait ForegroundSource {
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

    async fn snapshot(&self, token: &CancellationToken) -> ProtocolResult<ForegroundSnapshot>;

    async fn work_header(
        &self,
        work_uid: &str,
        token: &CancellationToken,
    ) -> ProtocolResult<WorkHeader>;

    async fn read(
        &self,
        request: &Request,
        as_of_seq: u64,
        token: &CancellationToken,
    ) -> ProtocolResult<ReadData>;

    fn earliest_seq(&self, watermark: u64) -> u64 {
        watermark
    }
}

#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait WorkCommandSink {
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
}

#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait ApprovalSink {
    async fn decide(
        &self,
        request: &ApprovalDecide,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<ApprovalCas>>;

    async fn expire(&self, _context: &RequestContext<'_>) -> ProtocolResult<Vec<Fact>> {
        Ok(Vec::new())
    }
}

#[allow(clippy::double_must_use)]
#[async_trait(?Send)]
pub trait AcceptanceSink {
    async fn acceptance_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>>;
}
