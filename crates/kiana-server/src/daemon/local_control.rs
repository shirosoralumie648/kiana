//! Builds the local daemon's live v3 control adapter.

use std::sync::Arc;

use async_trait::async_trait;
use kiana_session::agent_session::{AgentSession, AgentSessionEvent, AgentSessionUnsubscribe};
use kiana_session_core::work_protocol::{
    commands::{
        ApprovalCas, ApprovalDecide, ApprovalDecision, ApprovalRevokeGrant, GrantRevoked,
        SessionPrompt, WorkCommandRequest,
    },
    envelope::{Frame, Request},
    errors::ErrorCode,
    foreground::ForegroundSnapshot,
    hello::Limits,
    partitions::WorkHeader,
    sanitize::sanitize_text,
};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::event_feed::{EventChannel, EventFeed};
use crate::v3_control::fanout::Fanout;
use crate::v3_control::traits::{
    AcceptanceSink, ApprovalSink, Fact, ForegroundSource, Mutation, ProtocolResult, ReadData,
    RequestContext, WorkCommandSink, wire_error,
};
use crate::v3_control::{Connection, LiveAdapter, V3Dispatcher};

use super::ControlClock;
use crate::daemon::work_http::{Action, WORK_UPDATED};

#[path = "local_approvals.rs"]
mod local_approvals;

pub(in crate::daemon) struct LocalControl {
    dispatcher: V3Dispatcher<LocalAdapter, ControlClock>,
    session: Arc<AgentSession>,
    clock: ControlClock,
    focus_writer: Mutex<()>,
    space_id: String,
    feed: EventFeed,
}

struct LocalAdapter {
    live: LiveAdapter,
    session: Arc<AgentSession>,
}

tokio::task_local! {
    static DIRECT_PROMPT: Arc<Request>;
}

impl LocalControl {
    pub(super) async fn work_http(
        &self,
        action: Action,
        cancel: &CancellationToken,
    ) -> ProtocolResult<Value> {
        let mutates = action.mutation();
        let _focus = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(wire_error(ErrorCode::Invalid)),
            writer = self.focus_writer.lock() => writer,
        };
        let result = action.execute(&self.session.work_engine()).await?;
        if mutates {
            self.publish_work_updated();
        }
        Ok(result)
    }

    pub(super) fn publish_work_updated(&self) {
        let _ = self.feed.publish(
            EventChannel::Durable,
            WORK_UPDATED,
            &json!({
                "space_id": self.space_id,
                "session_id": self.session.session_id(),
                "active_work_id": self.session.active_work().map(|id| id.0),
            }),
        );
    }

    pub(super) fn new(
        session: AgentSession,
        clock: ControlClock,
        shutdown: &CancellationToken,
        space_id: &str,
        feed: &EventFeed,
    ) -> Self {
        let live = LiveAdapter::new(session.clone())
            .with_clock(Arc::clone(&clock))
            .with_shutdown(shutdown.clone());
        let session = Arc::new(session);
        local_approvals::bind(&session, shutdown.clone());
        let adapter = LocalAdapter {
            live,
            session: Arc::clone(&session),
        };
        let dispatcher = V3Dispatcher::with_clock(adapter, Arc::clone(&clock), Limits::default());
        Self {
            dispatcher,
            session,
            clock,
            focus_writer: Mutex::new(()),
            space_id: space_id.to_owned(),
            feed: feed.clone(),
        }
    }

    pub(super) fn subscribe(self: &Arc<Self>) -> AgentSessionUnsubscribe {
        let control = Arc::downgrade(self);
        let session_id = self.session.session_id();
        self.session.subscribe(Arc::new(move |event| {
            if matches!(
                event,
                AgentSessionEvent::PermissionRequested {
                    approval_id: None,
                    ..
                }
            ) {
                return;
            }
            if let Some(control) = control.upgrade() {
                crate::rpc_mode::publish_session_event(
                    control.dispatcher.fanout(),
                    &session_id,
                    event,
                    control.clock.now_ms(),
                );
                control.publish_approval(event, &session_id);
            }
        }))
    }

    fn publish_approval(&self, event: &AgentSessionEvent, session_id: &str) {
        let (id, decision, reason) = match event {
            AgentSessionEvent::PermissionRequested {
                approval_id: Some(id),
                ..
            } => (id, None, None),
            AgentSessionEvent::PermissionDecided {
                approval_id: Some(id),
                decision,
                reason,
                ..
            } => (id, Some(decision), reason.as_deref()),
            _ => return,
        };
        let Some(record) = local_approvals::record(&self.session, id) else {
            return;
        };
        let pending = decision.is_none();
        let kind = if pending {
            "approval.requested"
        } else {
            "approval.decided"
        };
        let actions: &[&str] = if !pending {
            &[]
        } else if record.resource_scope["safe_review"] == true {
            &["allow_once", "deny"]
        } else {
            &["deny"]
        };
        let _ = self.feed.publish(
            EventChannel::Durable,
            kind,
            &json!({
                "space_id": self.space_id,
                "session_id": session_id,
                "approval_id": id,
                "tool_name": record.tool,
                "decision_seq": u64::from(!pending),
                "deadline_at_ms": record.expires_at_ms,
                "command_preview": record.resource_scope["command_preview"],
                "risk": record.resource_scope["risk"],
                "decision": decision,
                "reason": reason.map(|reason| sanitize_text(reason, &[])),
                "actions": actions,
            }),
        );
    }

    pub(super) async fn tick(&self, cancel: &CancellationToken) -> ProtocolResult<()> {
        self.dispatcher.tick(cancel).await
    }

    pub(in crate::daemon) async fn dispatch(
        &self,
        client: &Connection,
        frame: Value,
        cancel: &CancellationToken,
    ) -> Value {
        if !matches!(
            frame["method"].as_str(),
            Some(
                "session.prompt"
                    | "session.compact"
                    | "session.handoff"
                    | "session.interrupt"
                    | "focus.use"
                    | "focus.release"
                    | "focus.renew"
            )
        ) {
            return self.dispatcher.dispatch(client, frame, cancel).await;
        }
        let _focus = tokio::select! {
            biased;
            () = cancel.cancelled() => return self.dispatcher.dispatch(client, frame, cancel).await,
            writer = self.focus_writer.lock() => writer,
        };
        if frame["method"] == "session.prompt" && frame["params"]["expected_focus_epoch"] == 0 {
            return self.prompt_without_work(client, frame, cancel).await;
        }
        self.dispatcher.dispatch(client, frame, cancel).await
    }

    async fn prompt_without_work(
        &self,
        client: &Connection,
        frame: Value,
        cancel: &CancellationToken,
    ) -> Value {
        let Ok(Frame::Request(request)) = Frame::decode(frame.clone()) else {
            return self.dispatcher.dispatch(client, frame, cancel).await;
        };
        let Ok(prompt) = request.decode_params::<SessionPrompt>() else {
            return self.dispatcher.dispatch(client, frame, cancel).await;
        };
        if prompt.idempotency_key.is_empty() || prompt.idempotency_key.len() > 512 {
            return self.dispatcher.dispatch(client, frame, cancel).await;
        }

        // Epoch zero can never own a Work lease. Use the dispatcher's rejection to
        // validate the connection, schema, session and actual focus under the same lock.
        let mut probe = frame.clone();
        probe["params"]["idempotency_key"] = json!(Uuid::new_v4().to_string());
        let reply = self.dispatcher.dispatch(client, probe, cancel).await;
        if reply["error"]["code"] != "E_CONFLICT"
            || reply["error"]["data"]["reason"] != "focus_epoch_mismatch"
            || !reply
                .pointer("/error/data/current/work_uid")
                .is_some_and(Value::is_null)
        {
            return reply;
        }

        let mut direct = frame;
        // This control slot has the same access and mutation gates as a prompt.
        // The original prompt is supplied in task-local context, outside the wire params.
        direct["method"] = json!("session.interrupt");
        let params = direct["params"].take();
        direct["params"] = json!({
            "session_id": self.session.session_id(),
            "idempotency_key": prompt.idempotency_key,
            "prompt": params,
        });
        DIRECT_PROMPT
            .scope(
                Arc::new(request),
                self.dispatcher.dispatch(client, direct, cancel),
            )
            .await
    }
}

#[async_trait(?Send)]
impl ForegroundSource for LocalAdapter {
    fn session_id(&self) -> String {
        self.live.session_id()
    }

    async fn ledger_schema(&self) -> ProtocolResult<u32> {
        self.live.ledger_schema().await
    }

    async fn extend_snapshot(
        &self,
        snapshot: &mut Value,
        token: &CancellationToken,
    ) -> ProtocolResult<()> {
        self.live.extend_snapshot(snapshot, token).await
    }

    async fn snapshot(&self, token: &CancellationToken) -> ProtocolResult<ForegroundSnapshot> {
        self.live.snapshot(token).await
    }

    async fn work_header(
        &self,
        uid: &str,
        token: &CancellationToken,
    ) -> ProtocolResult<WorkHeader> {
        self.live.work_header(uid, token).await
    }

    async fn read(
        &self,
        request: &Request,
        as_of_seq: u64,
        token: &CancellationToken,
    ) -> ProtocolResult<ReadData> {
        let mut data = self.live.read(request, as_of_seq, token).await?;
        if let ReadData::Detail(view, _) = &mut data
            && view["kind"] == "approval"
            && let Some(id) = view["data"]["approval_id"].as_str()
            && let Some(record) = local_approvals::record(&self.session, id)
        {
            local_approvals::extend_details(&mut view["data"], &record);
        }
        Ok(data)
    }

    fn earliest_seq(&self, watermark: u64) -> u64 {
        self.live.earliest_seq(watermark)
    }
}

#[async_trait(?Send)]
impl WorkCommandSink for LocalAdapter {
    fn session_features(&self) -> &[&'static str] {
        self.live.session_features()
    }

    async fn work_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        self.live.work_command(command, context).await
    }

    async fn session_command_with_events(
        &self,
        request: &Request,
        context: &RequestContext<'_>,
        fanout: &Arc<Fanout>,
    ) -> ProtocolResult<Mutation<Value>> {
        let direct = if request.method == "session.interrupt" {
            DIRECT_PROMPT.try_with(Arc::clone).ok()
        } else {
            None
        };
        self.live
            .session_command_with_events(direct.as_deref().unwrap_or(request), context, fanout)
            .await
    }
}

#[async_trait(?Send)]
impl ApprovalSink for LocalAdapter {
    async fn revoke_grant(
        &self,
        request: &ApprovalRevokeGrant,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<GrantRevoked>> {
        self.live.revoke_grant(request, context).await
    }

    async fn decide(
        &self,
        request: &ApprovalDecide,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<ApprovalCas>> {
        if request.decision == ApprovalDecision::AllowOnce
            && let Some(record) = local_approvals::record(&self.session, &request.approval_id)
            && record.resource_scope["safe_review"] != true
        {
            return Err(wire_error(ErrorCode::Conflict));
        }
        self.live.decide(request, context).await
    }

    async fn expire(&self, context: &RequestContext<'_>) -> ProtocolResult<Vec<Fact>> {
        self.live.expire(context).await
    }
}

#[async_trait(?Send)]
impl AcceptanceSink for LocalAdapter {
    async fn acceptance_command(
        &self,
        command: &WorkCommandRequest,
        context: &RequestContext<'_>,
    ) -> ProtocolResult<Mutation<Value>> {
        self.live.acceptance_command(command, context).await
    }
}
