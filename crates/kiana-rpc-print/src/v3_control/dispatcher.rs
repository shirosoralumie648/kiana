use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use kiana_session::work_d0::canonical_json_digest;
use kiana_session_core::work_protocol::{
    MAX_SAFE_SEQ, SCHEMA_VERSION, TRANSPORT_VERSION,
    commands::{
        AcceptanceKey, ApprovalBatchOutcome, ApprovalDecide, ApprovalDecideBatch, ApprovalDecision,
        AttentionClaim, AttentionLease, AttentionOutcome, AttentionResponse, AttentionTimeout,
        FocusLease, FocusRelease, FocusRenew, FocusUse, IDEMPOTENCY_RETENTION_MS, InboxAck,
        InboxRead, NotifyAck, SessionInterrupt, SessionPrompt, WorkCommand, WorkCommandRequest,
        check_acceptance_key,
    },
    envelope::{EventEnvelope, Frame, Request},
    errors::{ErrorCode, ProtocolError},
    foreground::{FocusResolution, FocusSlot, ForegroundSnapshot, InboxCounts},
    framing::FramingParser,
    hello::{
        AuthRevoke, Capability, ClientIdentity, ClientPurpose, ConnectorState, Handshake,
        HelloRequest, HelloResponse, Limits, MethodAccess, NegotiatedHello, ServerIdentity,
        SessionAck, SubscribeParams, VersionRange,
    },
    manifest,
    partitions::{DetailReadParams, ReadParams},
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

pub struct Connection {
    identity: ClientIdentity,
    capabilities: Vec<Capability>,
    legacy_write: bool,
    legacy_control_only: bool,
    cancellation: CancellationToken,
    state: Mutex<ConnectionState>,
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
            state: Mutex::new(ConnectionState {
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
            }),
            hello: AsyncMutex::new(()),
        }
    }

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

    pub fn limits(&self) -> Limits {
        self.state.lock().unwrap().limits
    }

    pub fn schema(&self) -> u32 {
        self.state.lock().unwrap().schema
    }

    pub fn should_close(&self) -> bool {
        self.state.lock().unwrap().close
    }

    pub fn take_initial_snapshot(&self) -> Option<EventEnvelope> {
        self.state.lock().unwrap().initial_snapshot.take()
    }

    pub fn subscription(&self) -> Option<Subscription> {
        self.state.lock().unwrap().subscription.clone()
    }

    pub fn take_subscription(&self) -> Option<Subscription> {
        self.state.lock().unwrap().subscription.take()
    }

    pub fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    pub fn expires_at_ms(&self) -> Option<u64> {
        self.state.lock().unwrap().expires_at_ms
    }

    pub fn client_id(&self) -> &str {
        &self.identity.client_id
    }

    fn reserve(&self, ceiling: usize) -> ProtocolResult<InFlight<'_>> {
        let mut state = self.state.lock().unwrap();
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
        self.0.state.lock().unwrap().in_flight -= 1;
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
    acceptance_keys: HashMap<String, AcceptanceKey>,
    revoked: HashSet<String>,
    incompatible_work: HashSet<(String, String)>,
}

pub struct V3Dispatcher<D, C = SystemClock> {
    domain: D,
    clock: C,
    limits: Limits,
    state: Mutex<State>,
    writer: AsyncMutex<()>,
    fanout: Fanout,
    stdio_token: Option<String>,
}

impl<D> V3Dispatcher<D> {
    pub fn new(domain: D) -> Self {
        Self::with_clock(domain, SystemClock, Limits::default())
    }
}

impl<D, C> V3Dispatcher<D, C> {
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
            fanout: Fanout::new(limits.event_retention),
            stdio_token: None,
        }
    }

    pub fn with_stdio_token(mut self, token: Option<String>) -> Self {
        self.stdio_token = token;
        self
    }

    pub fn fanout(&self) -> &Fanout {
        &self.fanout
    }

    pub fn register_attention(
        &self,
        id: String,
        deadline_at_ms: u64,
        on_silence: Option<AttentionOutcome>,
        irreversible: bool,
    ) {
        self.state
            .lock()
            .unwrap()
            .attention
            .entry(id.clone())
            .or_insert_with(|| AttentionSlot {
                lease: AttentionLease::new(id),
                deadline_at_ms,
                on_silence,
                irreversible,
            });
    }

    pub fn is_revoked(&self, client_id: &str) -> bool {
        self.state.lock().unwrap().revoked.contains(client_id)
    }
}

impl<D, C> V3Dispatcher<D, C>
where
    D: ForegroundSource + WorkCommandSink + ApprovalSink + AcceptanceSink,
    C: Clock,
{
    pub fn heartbeat(&self) -> EventEnvelope {
        self.fanout.heartbeat(self.clock.now_ms())
    }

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
            connection.state.lock().unwrap().close = true;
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
        let (schema, read_only) = {
            let state = connection.state.lock().unwrap();
            state.handshake.require_initialized().map_err(wire_error)?;
            (state.schema, state.read_only)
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
        let mut work = None;
        if access == "control" && request.method == "work.command" {
            let command: WorkCommandRequest = params(&request)?;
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
            let mut state = self.state.lock().unwrap();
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
            work = Some(header);
        } else {
            self.authorize(
                connection,
                &request.method,
                schema,
                read_only,
                ledger_schema,
                true,
            )?;
        }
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
                let mut state = connection.state.lock().unwrap();
                let Some(expires) = &mut state.expires_at_ms else {
                    return Err(wire_error(ErrorCode::InvalidParams));
                };
                *expires = now.saturating_add(900_000);
                Ok(json!({"expires_at_ms": expires}))
            }
            "foreground.snapshot" => value(self.snapshot(connection, token).await?),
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
                connection.state.lock().unwrap().subscription = Some(subscription);
                Ok(json!({"accepted": true}))
            }
            "session.ack" => {
                let request: SessionAck = params(&request)?;
                if request.seq > self.fanout.watermark() {
                    return Err(wire_error(ErrorCode::InvalidParams));
                }
                let mut state = connection.state.lock().unwrap();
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

    async fn hello(
        &self,
        connection: &Connection,
        request: &Request,
        client_schema: u64,
        token: &CancellationToken,
    ) -> ProtocolResult<Value> {
        if connection.schema() != 0 {
            return Err(wire_error(ErrorCode::AlreadyInitialized));
        }
        let mut request = request.clone();
        if let Some(schema) = request.params.get_mut("protocol_schema")
            && let Some(number) = schema.as_u64()
        {
            let version =
                u32::try_from(number).map_err(|_| wire_error(ErrorCode::InvalidParams))?;
            *schema = json!(VersionRange {
                min: version,
                max: version
            });
        }
        let hello: HelloRequest = params(&request)?;
        if let Some(expected) = self.stdio_token.as_deref()
            && !hello
                .token
                .as_deref()
                .is_some_and(|token| crate::daemon::constant_time_eq(token, expected))
        {
            connection.state.lock().unwrap().close = true;
            return Err(wire_error(ErrorCode::TokenInvalid));
        }
        let actual_schema = self.domain.ledger_schema().await?;
        let read_only = client_schema > u64::from(SCHEMA_VERSION);
        let ledger_schema = if read_only {
            actual_schema.max(SCHEMA_VERSION + 1)
        } else {
            actual_schema
        };
        let current = hello.protocol_schema.is_some_and(|range| {
            range.min <= SCHEMA_VERSION
                && range.max >= SCHEMA_VERSION
                && hello.protocol.min <= TRANSPORT_VERSION
                && hello.protocol.max >= TRANSPORT_VERSION
        });
        let snapshot = if current {
            Some(self.snapshot(connection, token).await?)
        } else {
            None
        };
        let seq = snapshot
            .as_ref()
            .map_or_else(|| self.fanout.watermark(), |view| view.watermark_seq);
        let mut identity = connection.identity.clone();
        if identity.purpose == ClientPurpose::Headless && connection.expires_at_ms().is_none() {
            identity.purpose = hello.client.purpose;
        }
        let mut state = connection.state.lock().unwrap();
        let ack_watermark = state.ack_watermark;
        let response = state.handshake.negotiate(
            &hello,
            HelloResponse {
                protocol: TRANSPORT_VERSION,
                protocol_schema: SCHEMA_VERSION,
                schema_version: SCHEMA_VERSION,
                work_ledger_schema: ledger_schema,
                server: ServerIdentity {
                    name: "kiana".into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                    build: option_env!("KIANA_BUILD_SHA").unwrap_or_default().into(),
                },
                identity,
                features: ["foreground.v3", "detail.read", "approval.cas"]
                    .map(str::to_owned)
                    .to_vec(),
                capabilities: connection.capabilities(SCHEMA_VERSION).to_vec(),
                locale: String::new(),
                limits: self.limits,
                effective_limits: self.limits,
                server_time_ms: self.clock.now_ms(),
                last_seq: seq,
                ack_watermark,
                session_id: self.domain.session_id(),
                watermark_seq: seq,
                legacy_projection: false,
                storage_epoch: None,
            },
        );
        match response {
            Ok(NegotiatedHello::Current(response)) => {
                state.schema = SCHEMA_VERSION;
                state.read_only = read_only;
                state.limits = response.effective_limits;
                state.initial_snapshot = snapshot.as_ref().map(snapshot_event);
                state.subscription = Some(self.fanout.subscribe(
                    connection.client_id(),
                    self.limits.delta_max_events,
                    seq,
                    self.clock.now_ms(),
                )?);
                value(response)
            }
            Ok(NegotiatedHello::Legacy(response)) => {
                state.schema = 1;
                state.read_only = read_only;
                state.limits = self.limits.negotiate(hello.limits.unwrap_or_default());
                value(response)
            }
            Err(error) => {
                state.close = error.code == ErrorCode::ProtocolVersion;
                Err(error)
            }
        }
    }

    fn focus(&self, now: u64) -> (FocusResolution, bool) {
        let mut state = self.state.lock().unwrap();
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
            let state = self.state.lock().unwrap();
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
        self.fanout.resnapshot(connection.client_id(), seq);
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
        let state = self.state.lock().unwrap();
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
            && let Some(entry) = self.state.lock().unwrap().idempotency.get(key)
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
            self.state.lock().unwrap().idempotency.insert(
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
                if let Some(expected) = &command.acceptance_key
                    && let Some(current) = self
                        .state
                        .lock()
                        .unwrap()
                        .acceptance_keys
                        .get(&command.work_uid)
                {
                    check_acceptance_key(expected, current)?;
                }
                let result = if command.command.as_str().starts_with("acceptance.") {
                    self.domain.acceptance_command(&command, context).await?
                } else {
                    self.domain.work_command(&command, context).await?
                };
                if let Ok(key) =
                    serde_json::from_value::<AcceptanceKey>(result.result["acceptance_key"].clone())
                {
                    self.state
                        .lock()
                        .unwrap()
                        .acceptance_keys
                        .insert(key.work_uid.clone(), key);
                }
                Ok(result)
            }
            "approval.decide" => {
                let mutation = self.domain.decide(&params(request)?, context).await?;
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
                let mut state = self.state.lock().unwrap();
                let slot = state.focus.apply(client, &request, true, now)?;
                state.focus_slot = Some(slot.clone());
                Ok(Mutation {
                    result: value(&slot)?,
                    fact: Some(focus_fact(FocusResolution::Applied(slot))),
                })
            }
            "focus.renew" => {
                let mut state = self.state.lock().unwrap();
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
                let mut state = self.state.lock().unwrap();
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
                let mut state = self.state.lock().unwrap();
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
                let mut state = self.state.lock().unwrap();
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
                let mut state = self.state.lock().unwrap();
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
                self.state
                    .lock()
                    .unwrap()
                    .notification_ack
                    .insert((request.id, request.fact.as_str().into()));
                Ok(Mutation::unchanged(json!({"accepted": true})))
            }
            "auth.revoke" => {
                let request: AuthRevoke = params(request)?;
                let first = self
                    .state
                    .lock()
                    .unwrap()
                    .revoked
                    .insert(request.client_id.clone());
                Ok(Mutation {
                    result: json!({"accepted": true}),
                    fact: first.then(|| Fact {
                        event_type: "client.revoked",
                        work: None,
                        payload: json!({"client_id": request.client_id}),
                    }),
                })
            }
            "session.prompt" => {
                let prompt: SessionPrompt = params(request)?;
                if prompt
                    .session_id
                    .as_ref()
                    .is_some_and(|session| session != &self.domain.session_id())
                {
                    return Err(wire_error(ErrorCode::NotFound));
                }
                self.check_focus(client, prompt.expected_focus_epoch, None, now)?;
                self.domain.session_command(request, context).await
            }
            "session.interrupt" => {
                let interrupt: SessionInterrupt = params(request)?;
                if interrupt.session_id != self.domain.session_id() {
                    return Err(wire_error(ErrorCode::NotFound));
                }
                self.domain.session_command(request, context).await
            }
            _ => self.domain.session_command(request, context).await,
        }
    }

    fn check_focus(
        &self,
        client: &str,
        epoch: u64,
        work_uid: Option<&str>,
        now: u64,
    ) -> ProtocolResult<()> {
        let mut state = self.state.lock().unwrap();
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
        let changed = {
            let mut state = self.state.lock().unwrap();
            let set = if request.method == "inbox.read" {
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
    sanitize_display(&mut value, &[]);
    value
}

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
