//! Negotiates v3 client capabilities, credentials, and initial event replay.

use super::*;
use kiana_session_core::work_protocol::hello::{
    HelloRequest, HelloResponse, NegotiatedHello, ServerIdentity,
};

impl<D, C> V3Dispatcher<D, C>
where
    D: ForegroundSource + WorkCommandSink + ApprovalSink + AcceptanceSink,
    C: Clock,
{
    pub(super) async fn hello(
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
            crate::lock_unpoisoned(&connection.state).close = true;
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
        let mut state = crate::lock_unpoisoned(&connection.state);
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
                    .into_iter()
                    .chain(self.domain.session_features().iter().copied())
                    .map(str::to_owned)
                    .collect(),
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
                workspace_trusted: None,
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
                drop(state);
                self.register_connection(connection)?;
                value(response)
            }
            Ok(NegotiatedHello::Legacy(response)) => {
                state.schema = 1;
                state.read_only = read_only;
                state.limits = self.limits.negotiate(hello.limits.unwrap_or_default());
                drop(state);
                self.register_connection(connection)?;
                value(response)
            }
            Err(error) => {
                state.close = error.code == ErrorCode::ProtocolVersion;
                Err(error)
            }
        }
    }
}
