//! Builds the local daemon's live v3 control adapter.

use std::sync::Arc;

#[path = "ide/checkpoints.rs"]
mod checkpoints;

#[path = "ide/model.rs"]
mod model;

#[path = "ide/planning.rs"]
mod planning;

use async_trait::async_trait;
use kiana_session::agent_session::{AgentSession, AgentSessionEvent, AgentSessionUnsubscribe};
use kiana_session_core::work_protocol::{
    commands::{
        ApprovalCas, ApprovalDecide, ApprovalDecision, ApprovalRevokeGrant, GrantRevoked,
        WorkCommandRequest,
    },
    envelope::Request,
    errors::ErrorCode,
    foreground::ForegroundSnapshot,
    hello::Limits,
    partitions::WorkHeader,
    sanitize::sanitize_text,
};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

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
pub(in crate::daemon) mod local_approvals;

pub(in crate::daemon) struct LocalControl {
    dispatcher: V3Dispatcher<LocalAdapter, ControlClock>,
    session: Arc<AgentSession>,
    clock: ControlClock,
    focus_writer: Mutex<()>,
    checkpoint_undo: Mutex<Option<checkpoints::Undo>>,
    ask_only: std::sync::Mutex<Option<&'static str>>,
    ide: Arc<crate::daemon::transport::Ide>,
    space_id: String,
    feed: EventFeed,
}

struct LocalAdapter {
    live: LiveAdapter,
    session: Arc<AgentSession>,
}

impl LocalControl {
    pub(in crate::daemon) fn active_turn_id(&self) -> Option<String> {
        self.dispatcher.domain().live.active_turn_id()
    }

    pub(super) async fn work_http(
        &self,
        action: Action,
        cancel: &CancellationToken,
    ) -> ProtocolResult<Value> {
        // Account history reads may involve another host. They never mutate
        // focus and must not stall local prompts, approvals or navigation.
        if matches!(action, Action::Timeline) {
            let engine = self.session.work_engine();
            return tokio::select! {
                biased;
                () = cancel.cancelled() => Err(wire_error(ErrorCode::Invalid)),
                history = action.execute(&engine) => history,
            };
        }
        let mutates = action.mutation();
        let _focus = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(wire_error(ErrorCode::Invalid)),
            writer = self.focus_writer.lock() => writer,
        };
        // The prompt is already reserved between run.accepted and AgentStart,
        // even while the session is still preparing its first request.
        if mutates && self.active_turn_id().is_some() {
            return Err(wire_error(ErrorCode::SessionBusy));
        }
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
                "pm_home": self.session.on_pm_home(),
            }),
        );
    }

    pub(super) fn new(
        session: AgentSession,
        clock: ControlClock,
        shutdown: &CancellationToken,
        space_id: &str,
        feed: &EventFeed,
        ide: Arc<crate::daemon::transport::Ide>,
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
            checkpoint_undo: Mutex::new(None),
            ask_only: std::sync::Mutex::new(None),
            ide,
            space_id: space_id.to_owned(),
            feed: feed.clone(),
        }
    }

    pub(super) fn subscribe(self: &Arc<Self>) -> AgentSessionUnsubscribe {
        let control = Arc::downgrade(self);
        let session_id = self.session.session_id();
        // Label every delta, including the first one observed after a client
        // reconnect. Do not scan branch history for each streamed token.
        let stream = std::sync::Mutex::new(None);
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
                if matches!(event, AgentSessionEvent::AgentStart) {
                    *crate::lock_unpoisoned(&stream) = control
                        .session
                        .marked_conversation()
                        .map(|scope| json!(scope));
                }
                let scope = crate::lock_unpoisoned(&stream).clone();
                crate::rpc_mode::publish_scoped_session_event(
                    control.dispatcher.fanout(),
                    &session_id,
                    event,
                    control.clock.now_ms(),
                    scope.as_ref(),
                );
                if matches!(event, AgentSessionEvent::AgentSettled { .. }) {
                    *crate::lock_unpoisoned(&stream) = None;
                }
                control.publish_approval(event, &session_id);
                if matches!(event, AgentSessionEvent::PermissionRequested { .. })
                    || matches!(event, AgentSessionEvent::MessageEnd { message }
                        if kiana_session_core::messages::CustomMessage::from_agent_message(message)
                            .is_some_and(|msg| msg.custom_type == "kiana.background-task"))
                {
                    control.publish_work_updated();
                }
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
        if matches!(
            frame["method"].as_str(),
            Some(planning::GET | planning::UPDATE)
        ) {
            return self.planning_rpc(client, &frame, cancel).await;
        }
        if matches!(
            frame["method"].as_str(),
            Some(model::GET_MODEL | model::SET_MODEL | model::PREVIEW_IMAGE)
        ) {
            return self.model_rpc(client, &frame, cancel).await;
        }
        if let Some(method) = checkpoints::method(&frame) {
            return self.checkpoint_rpc(client, method, &frame, cancel).await;
        }
        if !matches!(
            frame["method"].as_str(),
            Some(
                "session.prompt"
                    | "session.compact"
                    | "session.handoff"
                    | "session.recover"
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
        self.dispatcher.dispatch(client, frame, cancel).await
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
    fn allows_unfocused_prompt(&self) -> bool {
        true
    }

    fn record_inbox_action(&self, ids: &[String], read: bool) -> ProtocolResult<()> {
        self.live.record_inbox_action(ids, read)
    }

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
        self.live
            .session_command_with_events(request, context, fanout)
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
