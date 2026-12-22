//! Authenticates connections and dispatches v3 reads, commands, and mutations.

mod hello;
mod session_actions;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use kiana_session::work_d0::canonical_json_digest;
use kiana_session_core::work_protocol::{
    MAX_SAFE_SEQ, SCHEMA_VERSION, TRANSPORT_VERSION,
    commands::{
        ApprovalBatchOutcome, ApprovalDecide, ApprovalDecideBatch, ApprovalDecision,
        AttentionClaim, AttentionLease, AttentionOutcome, AttentionResponse, AttentionTimeout,
        FocusLease, FocusRelease, FocusRenew, FocusUse, IDEMPOTENCY_RETENTION_MS, InboxAck,
        InboxRead, NotifyAck, WorkCommand, WorkCommandRequest,
    },
    envelope::{EventEnvelope, Frame, Request},
    errors::{ErrorCode, ProtocolError},
    foreground::{FocusResolution, FocusSlot, ForegroundSnapshot, InboxCounts},
    framing::FramingParser,
    hello::{
        AuthRevoke, Capability, ClientIdentity, ClientPurpose, ConnectorState, Handshake, Limits,
        MethodAccess, SessionAck, SubscribeParams, VersionRange,
    },
    manifest,
    partitions::{DetailReadParams, ReadParams, WorkHeader},
    sanitize::sanitize_display,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use super::fanout::{Fanout, Subscription, snapshot_event};
use super::legacy_projection::deprecated_method;
use super::traits::{
    AcceptanceSink, ApprovalSink, Clock, DispatchStage, Fact, ForegroundSource, Mutation,
    ProtocolResult, ReadData, RequestContext, SystemClock, WorkCommandSink, check_cancelled,
    wire_error,
};

/// Client identity and negotiated state for one v3 transport connection.
pub struct Connection {
    identity: ClientIdentity,
    capabilities: Vec<Capability>,
    legacy_write: bool,
    legacy_control_only: bool,
    cancellation: CancellationToken,
    state: Arc<Mutex<ConnectionState>>,
    hello: AsyncMutex<()>,
}

struct ConnectionState {
    handshake: Handshake,
    schema: u32,
    read_only: bool,
    limits: Limits,
    in_flight: usize,
    ack_watermark: u64,
    initial_snapshot: Option<EventEnvelope>,
    subscription: Option<Subscription>,
    expires_at_ms: Option<u64>,
    close: bool,
}

impl Connection {
    /// Creates an unnegotiated connection with the given identity, capabilities, and cancellation token.
    pub fn new(
        identity: ClientIdentity,
        capabilities: Vec<Capability>,
        legacy_write: bool,
        cancellation: CancellationToken,
    ) -> Self {
        let expires_at_ms = identity.expires_at_ms;
        Self {
            identity,
            capabilities,
            legacy_write,
            legacy_control_only: false,
            cancellation,
            state: Arc::new(Mutex::new(ConnectionState {
                handshake: Handshake::default(),
                schema: 0,
                read_only: false,
                limits: Limits::default(),
                in_flight: 0,
                ack_watermark: 0,
                initial_snapshot: None,
                subscription: None,
                expires_at_ms,
                close: false,
            })),
            hello: AsyncMutex::new(()),
        }
    }

    /// Issue a distinct client ID for a second local window, retaining the
    /// parent's principal and restrictions. A window nonce is not an identity.
    pub(crate) fn local_window(&self) -> Self {
        let mut identity = self.identity.clone();
        identity.client_id = uuid::Uuid::new_v4().simple().to_string();
        Self::new(
            identity,
            self.capabilities.clone(),
            self.legacy_write,
            self.cancellation.child_token(),
        )
        .restrict_control_to_legacy(self.legacy_control_only)
    }

    /// Creates the local stdio identity and its default capabilities.
    pub fn stdio(cancellation: CancellationToken) -> Self {
        Self::new(
            ClientIdentity {
                client_id: uuid::Uuid::new_v4().to_string(),
                principal_id: "local".into(),
                tenant_id: None,
                purpose: ClientPurpose::Headless,
                expires_at_ms: None,
            },
            vec![
                Capability::Read,
                Capability::Control,
                Capability::Administer,
            ],
            false,
            cancellation,
        )
    }

    /// Limits v3 clients to reads while preserving the configured legacy capabilities.
    pub fn restrict_control_to_legacy(mut self, restricted: bool) -> Self {
        self.legacy_control_only = restricted;
        self
    }

    fn capabilities(&self, schema: u32) -> &[Capability] {
        if self.legacy_control_only && schema >= SCHEMA_VERSION {
            &[Capability::Read]
        } else {
            &self.capabilities
        }
    }

    pub(crate) fn allows_local_checkpoint(&self) -> bool {
        let state = crate::lock_unpoisoned(&self.state);
        state.schema >= SCHEMA_VERSION
            && state.handshake.require_initialized().is_ok()
            && !state.read_only
            && state.expires_at_ms.is_none()
            && self
                .capabilities(state.schema)
                .contains(&Capability::Control)
    }

    /// Returns the current per-connection protocol limits.
    pub fn limits(&self) -> Limits {
        crate::lock_unpoisoned(&self.state).limits
    }

    /// Returns the negotiated schema version, or zero before a handshake.
    pub fn schema(&self) -> u32 {
        crate::lock_unpoisoned(&self.state).schema
    }

    /// Reports whether the transport should close this connection.
    pub fn should_close(&self) -> bool {
        crate::lock_unpoisoned(&self.state).close
    }

    /// Takes the pending initial snapshot for delivery to the client.
    pub fn take_initial_snapshot(&self) -> Option<EventEnvelope> {
        crate::lock_unpoisoned(&self.state).initial_snapshot.take()
    }

    /// Returns a handle to the current event subscription without taking it from the connection.
    pub fn subscription(&self) -> Option<Subscription> {
        crate::lock_unpoisoned(&self.state).subscription.clone()
    }

    /// Borrows the cancellation token tied to this connection.
    pub fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    /// Returns the credential expiry as Unix epoch milliseconds, if set.
    pub fn expires_at_ms(&self) -> Option<u64> {
        crate::lock_unpoisoned(&self.state).expires_at_ms
    }

    /// Returns the transport client's identifier.
    pub fn client_id(&self) -> &str {
        &self.identity.client_id
    }

    fn reserve(&self, ceiling: usize) -> ProtocolResult<InFlight<'_>> {
        let mut state = crate::lock_unpoisoned(&self.state);
        if state.in_flight >= state.limits.max_in_flight.min(ceiling) {
            return Err(wire_error(ErrorCode::Busy));
        }
        state.in_flight += 1;
        Ok(InFlight(self))
    }
}

struct InFlight<'a>(&'a Connection);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        crate::lock_unpoisoned(&self.0.state).in_flight -= 1;
    }
}

struct CachedMutation {
    digest: String,
    at_ms: u64,
    result: Value,
}

struct AttentionSlot {
    lease: AttentionLease,
    deadline_at_ms: u64,
    on_silence: Option<AttentionOutcome>,
    irreversible: bool,
}

#[derive(Default)]
struct State {
    focus: FocusLease,
    focus_slot: Option<FocusSlot>,
    attention: HashMap<String, AttentionSlot>,
    inbox_read: HashSet<String>,
    inbox_ack: HashSet<String>,
    notification_ack: HashSet<(String, String)>,
    idempotency: HashMap<(String, String), CachedMutation>,
    revoked: HashSet<String>,
    connections: HashMap<String, (std::sync::Weak<Mutex<ConnectionState>>, CancellationToken)>,
    incompatible_work: HashSet<(String, String)>,
}

/// Negotiates control connections, dispatches typed requests, and publishes their facts to subscribers.
pub struct V3Dispatcher<D, C = SystemClock> {
    domain: D,
    clock: C,
    limits: Limits,
    state: Mutex<State>,
    writer: AsyncMutex<()>,
    fanout: Arc<Fanout>,
    stdio_token: Option<String>,
}

impl<D> V3Dispatcher<D> {
    /// Creates a dispatcher with the system clock and default protocol limits.
    pub fn new(domain: D) -> Self {
        Self::with_clock(domain, SystemClock, Limits::default())
    }
}

impl<D, C> V3Dispatcher<D, C> {
    pub(crate) fn domain(&self) -> &D {
        &self.domain
    }

    /// Creates a dispatcher using the supplied clock and limit configuration.
    pub fn with_clock(domain: D, clock: C, limits: Limits) -> Self {
        let limits = Limits::default().negotiate(Default::default()).negotiate(
            kiana_session_core::work_protocol::hello::RequestedLimits {
                max_line_bytes: Some(limits.max_line_bytes),
                max_in_flight: Some(limits.max_in_flight),
                heartbeat_ms: Some(limits.heartbeat_ms),
                approval_ttl_ms: Some(limits.approval_ttl_ms),
            },
        );
        Self {
            domain,
            clock,
            limits,
            state: Mutex::new(State::default()),
            writer: AsyncMutex::new(()),
            fanout: Arc::new(Fanout::new(limits.event_retention)),
            stdio_token: None,
        }
    }

    /// Configures the token required during stdio negotiation, if any.
    pub fn with_stdio_token(mut self, token: Option<String>) -> Self {
        self.stdio_token = token;
        self
    }

    /// Returns the dispatcher event feed and its subscription manager.
    pub fn fanout(&self) -> &Fanout {
        &self.fanout
    }

    /// Registers a prompt attention request with its decision and timing information.
    pub fn register_attention(
        &self,
        id: String,
        deadline_at_ms: u64,
        on_silence: Option<AttentionOutcome>,
        irreversible: bool,
    ) {
        crate::lock_unpoisoned(&self.state)
            .attention
            .entry(id.clone())
            .or_insert_with(|| AttentionSlot {
                lease: AttentionLease::new(id),
                deadline_at_ms,
                on_silence,
                irreversible,
            });
    }

    /// Reports whether the supplied client ID has been revoked.
    pub fn is_revoked(&self, client_id: &str) -> bool {
        crate::lock_unpoisoned(&self.state)
            .revoked
            .contains(client_id)
    }
}

impl<C> V3Dispatcher<super::LiveAdapter, C> {
    pub(crate) fn bind_live_events(
        &self,
    ) -> Option<kiana_session::agent_session::AgentSessionUnsubscribe> {
        self.domain.bind_events(Arc::clone(&self.fanout))
    }

    pub(crate) fn stop_live_turns(&self) {
        self.domain.stop_turns();
    }
}

impl<D, C> V3Dispatcher<D, C>
where
    D: ForegroundSource + WorkCommandSink + ApprovalSink + AcceptanceSink,
    C: Clock,
{
    /// Builds a heartbeat with the current event sequence and clock time.
    pub fn heartbeat(&self) -> EventEnvelope {
        self.fanout.heartbeat(self.clock.now_ms())
    }

    /// Processes expired attention and domain state and publishes resulting events.
    pub async fn tick(&self, token: &CancellationToken) -> ProtocolResult<()> {
        let _writer = tokio::select! {
            biased;
            () = token.cancelled() => return check_cancelled(token),
            writer = self.writer.lock() => writer,
        };
        let now = self.clock.now_ms();
        let context = RequestContext {
            client_id: "srv",
            now_ms: now,
            trace_id: &uuid::Uuid::new_v4().to_string(),
            cancellation: token,
        };
        let (focus, expired) = self.focus(now);
        if expired {
            self.fanout
                .publish(focus_fact(focus), "srv", context.trace_id, now)?;
        }
        for fact in self.domain.expire(&context).await? {
            self.fanout.publish(fact, "srv", context.trace_id, now)?;
        }
        Ok(())
    }

    /// Parses and dispatches one unframed input line, returning an error frame on invalid input.
    pub async fn dispatch_line(
        &self,
        connection: &Connection,
        line: &[u8],
        cancellation: &CancellationToken,
    ) -> Value {
        if let Err(error) = self.stage(DispatchStage::Parse, cancellation).await {
            return error_frame("", error);
        }
        if line.contains(&b'\n') {
            return error_frame("", wire_error(ErrorCode::InvalidParams));
        }
        let mut parser = FramingParser::default();
        let pending = parser.push(line);
        let frame = pending
            .into_iter()
            .next()
            .or_else(|| parser.push(b"\n").pop());
        match frame {
            Some(Ok(frame)) => self.dispatch_parsed(connection, frame, cancellation).await,
            Some(Err(code)) => error_frame("", wire_error(code)),
            None => error_frame("", wire_error(ErrorCode::InvalidParams)),
        }
    }

    /// Dispatches a decoded request frame and returns its result or error response.
    pub async fn dispatch(
        &self,
        connection: &Connection,
        frame: Value,
        cancellation: &CancellationToken,
    ) -> Value {
        if let Err(error) = self.stage(DispatchStage::Parse, cancellation).await {
            return error_frame(frame["id"].as_str().unwrap_or_default(), error);
        }
        self.dispatch_parsed(connection, frame, cancellation).await
    }

    async fn dispatch_parsed(
        &self,
        connection: &Connection,
        frame: Value,
        cancellation: &CancellationToken,
    ) -> Value {
        let id = frame["id"].as_str().unwrap_or_default().to_owned();
        if let Some(schema) = frame.get("schema_version")
            && schema
                .as_u64()
                .and_then(|value| u32::try_from(value).ok())
                .is_none()
        {
            return error_frame(&id, wire_error(ErrorCode::InvalidParams));
        }
        let client_schema = frame["schema_version"]
            .as_u64()
            .unwrap_or(SCHEMA_VERSION.into());
        let request = match Frame::decode(frame) {
            Ok(Frame::Request(request)) if !request.id.is_empty() => request,
            Ok(_) => return error_frame(&id, wire_error(ErrorCode::InvalidParams)),
            Err(code) => return error_frame(&id, wire_error(code)),
        };
        let result = self
            .handle(connection, request, client_schema, cancellation)
            .await;
        match result {
            Ok(result) => {
                display_frame(json!({"v": TRANSPORT_VERSION, "id": id, "result": result}))
            }
            Err(error) => error_frame(&id, error),
        }
    }

    async fn stage(&self, stage: DispatchStage, token: &CancellationToken) -> ProtocolResult<()> {
        check_cancelled(token)?;
        self.domain.checkpoint(stage, token).await?;
        check_cancelled(token)
    }

    async fn handle(
        &self,
        connection: &Connection,
        request: Request,
        client_schema: u64,
        token: &CancellationToken,
    ) -> ProtocolResult<Value> {
        let _in_flight = connection.reserve(self.limits.max_in_flight)?;
        let now = self.clock.now_ms();
        check_cancelled(connection.cancellation())?;
        if self.is_revoked(connection.client_id())
            || connection
                .expires_at_ms()
                .is_some_and(|expires| now >= expires)
        {
            crate::lock_unpoisoned(&connection.state).close = true;
            return Err(wire_error(ErrorCode::TokenInvalid));
        }
        self.stage(DispatchStage::Queue, token).await?;
        // The hello gate keeps commands received in the same input chunk behind negotiation.
        let hello_guard = tokio::select! {
            biased;
            () = token.cancelled() => { check_cancelled(token)?; unreachable!() },
            guard = connection.hello.lock() => guard,
        };
        self.stage(DispatchStage::Execute, token).await?;
        if request.method == "hello" {
            return self.hello(connection, &request, client_schema, token).await;
        }
        let read_only = {
            let state = crate::lock_unpoisoned(&connection.state);
            state.handshake.require_initialized().map_err(wire_error)?;
            state.read_only
        };
        drop(hello_guard);
        if let Some(error) = deprecated_method(&request.method) {
            return Err(error);
        }
        // Apply identity/offset restrictions to every method, including empty parameter types.
        request.decode_params::<Value>().map_err(wire_error)?;
        let ledger_schema = self.domain.ledger_schema().await?;
        let spec = &manifest()["methods"][&request.method];
        let access = spec["access"].as_str().unwrap_or_else(|| {
            if is_read_alias(&request.method) {
                "read"
            } else {
                ""
            }
        });
        let work = self
            .authorize_request(
                connection,
                &request,
                read_only,
                ledger_schema,
                access,
                token,
            )
            .await?;
        if client_schema > u64::from(SCHEMA_VERSION) && matches!(access, "control" | "administer") {
            return Err(wire_error(ErrorCode::UnsupportedSchema));
        }
        match request.method.as_str() {
            "auth.status" => {
                let mut identity = connection.identity.clone();
                identity.expires_at_ms = connection.expires_at_ms();
                value(kiana_session_core::work_protocol::hello::AuthStatus {
                    schema_version: SCHEMA_VERSION,
                    work_ledger_schema: ledger_schema,
                    identity,
                    external_oauth: Some(ConnectorState::Deferred),
                })
            }
            "auth.renew" => {
                let mut state = crate::lock_unpoisoned(&connection.state);
                let Some(expires) = &mut state.expires_at_ms else {
                    return Err(wire_error(ErrorCode::InvalidParams));
                };
                *expires = now.saturating_add(900_000);
                Ok(json!({"expires_at_ms": expires}))
            }
            "foreground.snapshot" => {
                let mut snapshot = value(self.snapshot(connection, token).await?)?;
                self.domain.extend_snapshot(&mut snapshot, token).await?;
                Ok(snapshot)
            }
            "sessions.subscribe" => {
                let request: SubscribeParams = params(&request)?;
                if request.session_id != self.domain.session_id() {
                    return Err(wire_error(ErrorCode::NotFound));
                }
                let since = request.since.unwrap_or_else(|| self.fanout.watermark());
                let subscription = self.fanout.subscribe(
                    connection.client_id(),
                    self.limits.delta_max_events,
                    since,
                    now,
                )?;
                crate::lock_unpoisoned(&connection.state).subscription = Some(subscription);
                Ok(json!({"accepted": true}))
            }
            "session.ack" => {
                let request: SessionAck = params(&request)?;
                if request.seq > self.fanout.watermark() {
                    return Err(wire_error(ErrorCode::InvalidParams));
                }
                let mut state = crate::lock_unpoisoned(&connection.state);
                state.ack_watermark = state.ack_watermark.max(request.seq);
                Ok(json!({"accepted": true}))
            }
            _ if access == "read" => self.read(&request, token).await,
            _ if matches!(access, "control" | "administer") || request.method == "shutdown" => {
                self.write(connection, &request, work, token).await
            }
            _ => Err(wire_error(ErrorCode::MethodNotFound)),
        }
    }

    async fn authorize_request(
        &self,
        connection: &Connection,
        request: &Request,
        read_only: bool,
        ledger_schema: u32,
        access: &str,
        token: &CancellationToken,
    ) -> ProtocolResult<Option<WorkHeader>> {
        let schema = connection.schema();
        if access == "control" && request.method == "work.command" {
            let command: WorkCommandRequest = params(request)?;
            command.validate().map_err(wire_error)?;
            // Check access before looking up a Work so capability failures reveal no existence.
            self.authorize(
                connection,
                &request.method,
                schema,
                read_only,
                ledger_schema,
                true,
            )?;
            let header = self.domain.work_header(&command.work_uid, token).await?;
            let mut state = crate::lock_unpoisoned(&self.state);
            let key = (connection.client_id().to_owned(), command.work_uid);
            if let Some(hash) = request.params.get("contract_hash") {
                let hash = hash
                    .as_str()
                    .ok_or_else(|| wire_error(ErrorCode::InvalidParams))?;
                if hash != header.contract_hash {
                    state.incompatible_work.insert(key.clone());
                }
            }
            let matches = !state.incompatible_work.contains(&key);
            self.authorize(
                connection,
                &request.method,
                schema,
                read_only,
                ledger_schema,
                matches,
            )?;
            Ok(Some(header))
        } else {
            self.authorize(
                connection,
                &request.method,
                schema,
                read_only,
                ledger_schema,
                true,
            )?;
            Ok(None)
        }
    }

    fn authorize(
        &self,
        connection: &Connection,
        method: &str,
        schema: u32,
        read_only: bool,
        ledger_schema: u32,
        contract_matches: bool,
    ) -> ProtocolResult<()> {
        if is_read_alias(method) {
            return if schema < SCHEMA_VERSION {
                Err(wire_error(ErrorCode::UnsupportedSchema))
            } else if connection.capabilities(schema).contains(&Capability::Read) {
                Ok(())
            } else {
                Err(wire_error(ErrorCode::CapabilityDenied))
            };
        }
        MethodAccess {
            ledger_schema: if read_only {
                ledger_schema.max(SCHEMA_VERSION + 1)
            } else {
                ledger_schema
            },
            negotiated_schema: schema,
            capabilities: connection.capabilities(schema),
            contract_matches,
            legacy_write: connection.legacy_write,
        }
        .authorize(method)
    }

    fn register_connection(&self, connection: &Connection) -> ProtocolResult<()> {
        let mut state = crate::lock_unpoisoned(&self.state);
        if state.revoked.contains(connection.client_id()) {
            connection.cancellation.cancel();
            return Err(wire_error(ErrorCode::TokenInvalid));
        }
        state
            .connections
            .retain(|_, (client, _)| client.strong_count() != 0);
        state.connections.insert(
            connection.client_id().into(),
            (
                Arc::downgrade(&connection.state),
                connection.cancellation.clone(),
            ),
        );
        Ok(())
    }

    fn focus(&self, now: u64) -> (FocusResolution, bool) {
        let mut state = crate::lock_unpoisoned(&self.state);
        let expired = state
            .focus_slot
            .as_ref()
            .is_some_and(|slot| now >= slot.lease_expires_at_ms);
        if expired {
            state.focus_slot = None;
        }
        let focus = state
            .focus_slot
            .clone()
            .map_or(FocusResolution::None, FocusResolution::Applied);
        (focus, expired)
    }

    async fn snapshot(
        &self,
        connection: &Connection,
        token: &CancellationToken,
    ) -> ProtocolResult<ForegroundSnapshot> {
        let seq = self.fanout.watermark();
        let mut snapshot = self.domain.snapshot(token).await?;
        check_cancelled(token)?;
        snapshot.watermark_seq = seq;
        if snapshot.focus == FocusResolution::None {
            let now = self.clock.now_ms();
            let state = crate::lock_unpoisoned(&self.state);
            if let Some(slot) = &state.focus_slot
                && now < slot.lease_expires_at_ms
            {
                snapshot.focus = FocusResolution::Applied(slot.clone());
            }
        }
        let cap = self.limits.snapshot_max_works;
        snapshot
            .work_views
            .sort_by_key(|work| std::cmp::Reverse(work.attention_summary.blocking));
        snapshot.incomplete |= snapshot.work_views.len() > cap;
        snapshot.work_views.truncate(cap);
        for work in &mut snapshot.work_views {
            work.as_of_seq = seq;
            work.incomplete |= work.is_unsupported();
        }
        let request = Request {
            v: TRANSPORT_VERSION,
            method: "inbox.list".into(),
            id: "snapshot".into(),
            params: Default::default(),
        };
        if let ReadData::Inbox(items) = self.domain.read(&request, seq, token).await? {
            snapshot.inbox_counts = self.inbox_items(items).1;
        }
        self.fanout
            .resnapshot(connection.client_id(), seq, self.clock.now_ms());
        Ok(snapshot)
    }

    async fn read(&self, request: &Request, token: &CancellationToken) -> ProtocolResult<Value> {
        let page: ReadParams = params(request)?;
        let watermark = self.fanout.watermark();
        page.check_retention(self.domain.earliest_seq(watermark))?;
        let seq = page.as_of_seq.unwrap_or(watermark);
        if seq > watermark || seq > MAX_SAFE_SEQ {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        let mut request = request.clone();
        if request.method == "detail.read" {
            let detail: DetailReadParams = params(&request)?;
            if let Some(view) = detail.view {
                view.validate(detail.page.cursor.is_some())
                    .map_err(wire_error)?;
            }
        }
        let counts_only = request.method == "inbox.list.counts";
        if counts_only {
            request.method = "inbox.list".into();
        }
        let data = self.domain.read(&request, seq, token).await?;
        check_cancelled(token)?;
        let mut reply = match data {
            ReadData::View(view) => json!({"view": view, "as_of_seq": seq}),
            ReadData::Page(items) => paginate(items, &request, &page, seq)?,
            ReadData::Inbox(items) => {
                let (mut items, counts) = self.inbox_items(items);
                if counts_only {
                    json!({"counts": counts, "as_of_seq": seq})
                } else {
                    for field in ["read", "kind"] {
                        if let Some(filter) =
                            request.params.get(field).filter(|value| !value.is_null())
                        {
                            items.retain(|(_, item)| item[field] == *filter);
                        }
                    }
                    let mut page = paginate(items, &request, &page, seq)?;
                    page["counts"] = json!(counts);
                    page
                }
            }
            ReadData::Counts(counts) => json!({"counts": counts, "as_of_seq": seq}),
            ReadData::Detail(view, source) => {
                json!({"view": view, "as_of_seq": seq, "source_version": source})
            }
        };
        if request.method == "config.get" {
            return Ok(reply["view"].take());
        }
        let mut etag_fields = reply.clone();
        if request.method == "return_view.get" {
            if let Some(view) = etag_fields["view"].as_object_mut() {
                view.remove("generated_at_ms");
            }
        } else if request.method == "detail.read"
            && request.params.get("kind").and_then(Value::as_str) == Some("return_view")
            && let Some(view) = etag_fields["view"]["data"].as_object_mut()
        {
            view.remove("generated_at_ms");
        }
        let etag = digest(&etag_fields);
        if page.etag.as_deref() == Some(&etag) {
            return Ok(json!({"not_modified": true, "as_of_seq": seq, "etag": etag}));
        }
        if request.method != "detail.read" {
            reply["etag"] = json!(etag);
        }
        Ok(reply)
    }

    fn inbox_items(&self, mut items: Vec<(String, Value)>) -> (Vec<(String, Value)>, InboxCounts) {
        let state = crate::lock_unpoisoned(&self.state);
        items.sort_by(|a, b| a.0.cmp(&b.0));
        let mut seen = HashSet::new();
        let mut counts = InboxCounts::default();
        items.retain_mut(|(id, item)| {
            let key = item["dedup_key"]
                .as_str()
                .filter(|key| !key.is_empty())
                .unwrap_or(id);
            if !seen.insert(key.to_owned()) {
                return false;
            }
            item["read"] = json!(item["read"] == true || state.inbox_read.contains(id));
            item["acknowledged"] =
                json!(item["acknowledged"] == true || state.inbox_ack.contains(id));
            if item["read"] != true {
                counts.unread += 1;
                match item["kind"].as_str() {
                    Some("notification") if id.starts_with("receipt:") => {
                        counts.receipt += 1;
                        if item["message_key"]
                            == kiana_session_core::work_protocol::sanitize::message_key(
                                "ReceiptStatus",
                                "Failed",
                            )
                        {
                            counts.failure += 1;
                        }
                    }
                    Some("receipt") => counts.receipt += 1,
                    Some("failure") => counts.failure += 1,
                    Some("approval") => counts.approval += 1,
                    Some("attention" | "acceptance" | "needs_user") => counts.needs_user += 1,
                    _ => {}
                }
            }
            true
        });
        (items, counts)
    }

    async fn write(
        &self,
        connection: &Connection,
        request: &Request,
        work: Option<kiana_session_core::work_protocol::partitions::WorkHeader>,
        token: &CancellationToken,
    ) -> ProtocolResult<Value> {
        let _writer = tokio::select! {
            biased;
            () = token.cancelled() => { check_cancelled(token)?; unreachable!() },
            writer = self.writer.lock() => writer,
        };
        if self.is_revoked(connection.client_id()) {
            return Err(wire_error(ErrorCode::TokenInvalid));
        }
        let now = self.clock.now_ms();
        let context = RequestContext {
            client_id: connection.client_id(),
            now_ms: now,
            trace_id: &uuid::Uuid::new_v4().to_string(),
            cancellation: token,
        };
        let idempotency_key = request
            .params
            .get("idempotency_key")
            .filter(|key| !key.is_null())
            .map(|key| {
                key.as_str()
                    .filter(|key| !key.is_empty() && key.len() <= 512)
                    .ok_or_else(|| wire_error(ErrorCode::InvalidParams))
            })
            .transpose()?
            .map(|key| (connection.identity.principal_id.clone(), key.to_owned()));
        let fingerprint = idempotency_key
            .as_ref()
            .map(|_| digest(&json!([request.method, request.params])));
        if let Some(key) = &idempotency_key
            && let Some(entry) = crate::lock_unpoisoned(&self.state).idempotency.get(key)
        {
            if now.saturating_sub(entry.at_ms) >= IDEMPOTENCY_RETENTION_MS {
                return Err(wire_error(ErrorCode::IdempotencyExpired));
            }
            if fingerprint.as_ref() != Some(&entry.digest) {
                return Err(wire_error(ErrorCode::IdempotencyMismatch));
            }
            return Ok(entry.result.clone());
        }
        self.stage(DispatchStage::Persist, token).await?;
        let mutation = self.mutate(request, work, &context).await?;
        if let Some(fact) = mutation.fact {
            self.publish(fact, &context)?;
        }
        if let Some(key) = idempotency_key {
            crate::lock_unpoisoned(&self.state).idempotency.insert(
                key,
                CachedMutation {
                    digest: fingerprint.expect("idempotency digest"),
                    at_ms: now,
                    result: mutation.result.clone(),
                },
            );
        }
        Ok(mutation.result)
    }

    fn publish(&self, fact: Fact, context: &RequestContext<'_>) -> ProtocolResult<u64> {
        self.fanout.publish(
            fact,
            &format!("client:{}", context.client_id),
            context.trace_id,
            context.now_ms,
        )
    }

    async fn mutate(
        &self,
        request: &Request,
        work: Option<kiana_session_core::work_protocol::partitions::WorkHeader>,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        let now = context.now_ms;
        let client = context.client_id;
        match request.method.as_str() {
            "work.command" => {
                let command: WorkCommandRequest = params(request)?;
                let header = self
                    .domain
                    .work_header(&command.work_uid, context.cancellation)
                    .await?;
                if let Some(previous) = work
                    && previous.contract_hash != header.contract_hash
                {
                    return Err(wire_error(ErrorCode::UnsupportedSchema));
                }
                if command
                    .expected_revision
                    .is_some_and(|rev| rev != header.revision)
                    || command
                        .expected_owner_epoch
                        .is_some_and(|epoch| epoch != header.owner_epoch)
                {
                    return Err(ProtocolError::with_data(
                        ErrorCode::Conflict,
                        json!({"current": header}),
                    ));
                }
                if let Some(epoch) = command.expected_focus_epoch
                    && matches!(
                        command.command,
                        WorkCommand::RunSteer | WorkCommand::ContextExpand
                    )
                {
                    self.check_focus(client, epoch, Some(&command.work_uid), now)?;
                }
                if command.command.is_live_acceptance() {
                    self.domain.acceptance_command(&command, context).await
                } else {
                    self.domain.work_command(&command, context).await
                }
            }
            "approval.decide" => {
                let mutation = self.domain.decide(&params(request)?, context).await?;
                Ok(Mutation {
                    result: value(mutation.result)?,
                    fact: mutation.fact,
                })
            }
            "approval.revoke_grant" => {
                let mutation = self.domain.revoke_grant(&params(request)?, context).await?;
                Ok(Mutation {
                    result: value(mutation.result)?,
                    fact: mutation.fact,
                })
            }
            "approval.decide_batch" => {
                let batch: ApprovalDecideBatch = params(request)?;
                if batch.items.is_empty() || batch.items.len() > 200 {
                    return Err(wire_error(ErrorCode::InvalidParams));
                }
                let mut results = Vec::with_capacity(batch.items.len());
                for item in batch.items {
                    check_cancelled(context.cancellation)?;
                    let approval_id = item.approval_id;
                    let result = self
                        .domain
                        .decide(
                            &ApprovalDecide {
                                approval_id: approval_id.clone(),
                                decision_seq: item.decision_seq,
                                decision: ApprovalDecision::Deny,
                                reason: Some(batch.reason.clone()),
                                scope: None,
                                idempotency_key: None,
                            },
                            context,
                        )
                        .await;
                    let (result, error) = match result {
                        Ok(mutation) => {
                            if let Some(fact) = mutation.fact {
                                self.publish(fact, context)?;
                            }
                            (Some(mutation.result), None)
                        }
                        Err(error) => (None, Some(error)),
                    };
                    results.push(ApprovalBatchOutcome {
                        approval_id,
                        result,
                        error,
                    });
                }
                Ok(Mutation::unchanged(json!({"results": results})))
            }
            "focus.use" => {
                let request: FocusUse = params(request)?;
                self.domain
                    .work_header(&request.work_uid, context.cancellation)
                    .await?;
                let snapshot = self.domain.snapshot(context.cancellation).await?;
                if let FocusResolution::RepairRequired { repair_reason } = snapshot.focus {
                    return Err(ProtocolError::with_data(
                        ErrorCode::FocusRepairRequired,
                        json!({"repair_reason": repair_reason}),
                    ));
                }
                check_cancelled(context.cancellation)?;
                let mut state = crate::lock_unpoisoned(&self.state);
                let slot = state.focus.apply(client, &request, true, now)?;
                state.focus_slot = Some(slot.clone());
                Ok(Mutation {
                    result: value(&slot)?,
                    fact: Some(focus_fact(FocusResolution::Applied(slot))),
                })
            }
            "focus.renew" => {
                let mut state = crate::lock_unpoisoned(&self.state);
                let slot = state
                    .focus
                    .renew(client, &params::<FocusRenew>(request)?, now)?;
                state.focus_slot = Some(slot.clone());
                Ok(Mutation {
                    result: value(&slot)?,
                    fact: Some(focus_fact(FocusResolution::Applied(slot))),
                })
            }
            "focus.release" => {
                let mut state = crate::lock_unpoisoned(&self.state);
                let released =
                    state
                        .focus
                        .release(client, &params::<FocusRelease>(request)?, now)?;
                state.focus_slot = None;
                Ok(Mutation {
                    result: value(released)?,
                    fact: Some(focus_fact(FocusResolution::None)),
                })
            }
            "attention.claim" => {
                let request: AttentionClaim = params(request)?;
                let mut state = crate::lock_unpoisoned(&self.state);
                let slot = state
                    .attention
                    .get_mut(&request.request_id)
                    .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
                let result = slot
                    .lease
                    .claim(client, &request, now)
                    .map_err(wire_error)?;
                Ok(Mutation::unchanged(value(result)?))
            }
            "attention.response" => {
                let request: AttentionResponse = params(request)?;
                let mut state = crate::lock_unpoisoned(&self.state);
                let slot = state
                    .attention
                    .get_mut(&request.request_id)
                    .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
                slot.lease
                    .respond(client, &request, now)
                    .map_err(wire_error)?;
                Ok(Mutation::unchanged(json!({"outcome": request.outcome})))
            }
            "attention.timeout" => {
                let request: AttentionTimeout = params(request)?;
                let mut state = crate::lock_unpoisoned(&self.state);
                let slot = state
                    .attention
                    .get_mut(&request.request_id)
                    .ok_or_else(|| wire_error(ErrorCode::NotFound))?;
                let action = slot
                    .lease
                    .timeout(
                        &request,
                        now,
                        slot.deadline_at_ms,
                        slot.on_silence,
                        slot.irreversible,
                    )
                    .map_err(wire_error)?;
                Ok(Mutation::unchanged(json!({"default_action": action})))
            }
            "inbox.read" | "inbox.ack" => {
                let ids = if request.method == "inbox.read" {
                    params::<InboxRead>(request)?.ids
                } else {
                    params::<InboxAck>(request)?.ids
                };
                self.update_inbox(request, ids, context).await
            }
            "notify.ack" => {
                let request: NotifyAck = params(request)?;
                crate::lock_unpoisoned(&self.state)
                    .notification_ack
                    .insert((request.id, request.fact.as_str().into()));
                Ok(Mutation::unchanged(json!({"accepted": true})))
            }
            "auth.revoke" => {
                let request: AuthRevoke = params(request)?;
                let mut state = crate::lock_unpoisoned(&self.state);
                let first = state.revoked.insert(request.client_id.clone());
                let revoked = state.connections.remove(&request.client_id);
                drop(state);
                if let Some((client, cancel)) = revoked {
                    cancel.cancel();
                    if let Some(client) = client.upgrade() {
                        let mut client = crate::lock_unpoisoned(&client);
                        client.close = true;
                        client.subscription = None;
                        client.initial_snapshot = None;
                    }
                    self.fanout.unsubscribe(&request.client_id);
                }
                Ok(Mutation {
                    result: json!({"accepted": true}),
                    fact: first.then(|| Fact {
                        event_type: "client.revoked",
                        work: None,
                        payload: json!({"client_id": request.client_id}),
                    }),
                })
            }
            _ => self.session_command(request, context).await,
        }
    }

    fn check_focus(
        &self,
        client: &str,
        epoch: u64,
        work_uid: Option<&str>,
        now: u64,
    ) -> ProtocolResult<()> {
        let mut state = crate::lock_unpoisoned(&self.state);
        state.focus.check(client, epoch, now)?;
        if let Some(work_uid) = work_uid
            && let Some(slot) = &state.focus_slot
            && slot.work_uid != work_uid
        {
            return Err(ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({
                    "reason": "focus_epoch_mismatch", "current": slot,
                }),
            ));
        }
        Ok(())
    }

    async fn update_inbox(
        &self,
        request: &Request,
        ids: Vec<String>,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        let lookup = Request {
            v: TRANSPORT_VERSION,
            method: "inbox.list".into(),
            id: request.id.clone(),
            params: Default::default(),
        };
        let ReadData::Inbox(items) = self
            .domain
            .read(&lookup, self.fanout.watermark(), context.cancellation)
            .await?
        else {
            return Err(wire_error(ErrorCode::NotFound));
        };
        let (items, _) = self.inbox_items(items);
        if ids
            .iter()
            .any(|id| !items.iter().any(|(known, _)| id == known))
        {
            return Err(wire_error(ErrorCode::NotFound));
        }
        check_cancelled(context.cancellation)?;
        let read = request.method == "inbox.read";
        let field = if read { "read" } else { "acknowledged" };
        let ids = ids
            .into_iter()
            .filter(|id| {
                items
                    .iter()
                    .any(|(known, item)| known == id && item[field] != true)
            })
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            self.domain.record_inbox_action(&ids, read)?;
        }
        let changed = {
            let mut state = crate::lock_unpoisoned(&self.state);
            let set = if read {
                &mut state.inbox_read
            } else {
                &mut state.inbox_ack
            };
            ids.into_iter()
                .filter(|id| set.insert(id.clone()))
                .collect::<Vec<_>>()
        };
        let (_, counts) = self.inbox_items(items);
        if request.method == "inbox.read" {
            for id in changed {
                self.publish(
                    Fact {
                        event_type: "inbox_read",
                        work: None,
                        payload: json!({"id": id, "counts": counts}),
                    },
                    context,
                )?;
            }
        }
        Ok(Mutation::unchanged(json!({"unread_count": counts.unread})))
    }
}

fn is_read_alias(method: &str) -> bool {
    matches!(
        method,
        "evidence.get" | "evidence.list" | "notifications.list"
    )
}

fn focus_fact(focus: FocusResolution) -> Fact {
    Fact {
        event_type: "focus_changed",
        work: None,
        payload: json!({"focus": focus, "candidates": []}),
    }
}

pub(crate) fn params<T: DeserializeOwned>(request: &Request) -> ProtocolResult<T> {
    request.decode_params().map_err(wire_error)
}

pub(crate) fn value(value: impl Serialize) -> ProtocolResult<Value> {
    serde_json::to_value(value).map_err(|_| wire_error(ErrorCode::InvalidParams))
}

pub(crate) fn digest(value: &Value) -> String {
    canonical_json_digest(value).as_str().to_owned()
}

pub(crate) fn display_frame(mut value: Value) -> Value {
    let text_field = if value["kind"] == "event" {
        match value["type"].as_str() {
            Some("message.delta" | "shell.delta") => Some("delta"),
            Some("tool.updated" | "tool.finished") => Some("output"),
            _ => None,
        }
    } else {
        None
    };
    let text = text_field.and_then(|field| {
        value
            .get_mut("payload")?
            .as_object_mut()?
            .shift_remove(field)
    });
    sanitize_display(&mut value, &[]);
    if let (Some(field), Some(Value::String(text))) = (text_field, text) {
        value["payload"][field] = Value::String(crate::rpc_mode::sanitize_session_text(&text));
    }
    value
}

/// Projects a protocol error into a response correlated with the request ID.
pub fn error_frame(id: &str, error: ProtocolError) -> Value {
    display_frame(json!({"v": TRANSPORT_VERSION, "id": id, "error": error}))
}

fn paginate(
    mut items: Vec<(String, Value)>,
    request: &Request,
    page: &ReadParams,
    seq: u64,
) -> ProtocolResult<Value> {
    let mut filters = request.params.clone();
    for key in ["cursor", "etag", "limit", "as_of_seq"] {
        filters.remove(key);
    }
    let scope = digest(&json!([request.method, filters, seq]));
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items.dedup_by(|a, b| a.0 == b.0);
    let start = if let Some(cursor) = &page.cursor {
        let (scope_key, key) = cursor
            .split_once(':')
            .ok_or_else(|| wire_error(ErrorCode::InvalidParams))?;
        if scope_key != scope {
            return Err(wire_error(ErrorCode::InvalidParams));
        }
        // A cursor names the last visible row in this projection.
        items
            .binary_search_by(|(row, _)| row.as_str().cmp(key))
            .map_err(|_| wire_error(ErrorCode::InvalidParams))?
            + 1
    } else {
        0
    };
    let end = (start + page.effective_limit(20) as usize).min(items.len());
    let next_cursor = (end < items.len()).then(|| format!("{scope}:{}", items[end - 1].0));
    let items: Vec<_> = items.drain(start..end).map(|(_, value)| value).collect();
    Ok(json!({"items": items, "next_cursor": next_cursor, "as_of_seq": seq}))
}
