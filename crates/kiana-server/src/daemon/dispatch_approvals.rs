//! Approval-only mode for a reviewed project child. It uses the daemon's
//! loopback admission, bearer validation, bounded HTTP reader and WP21
//! approval.decide. It never exposes pairing, other RPCs or project output.
use super::*;
use kiana_protocol::mesh_sync::relay::work::{WorkApproval, WorkDecision, valid_deny_reason};
use kiana_session::personal_home::portfolio::approvals::EditorOwner;
use kiana_session::{
    agent_session::{AgentSession, AgentSessionEvent, AgentSessionUnsubscribe},
    approval_broker::{ApprovalDecisionKind, ApprovalView, now_ms},
    personal_home::portfolio::approvals::{ApprovalInbox, Registration, TicketOwner},
};
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION, TRANSPORT_VERSION,
    commands::{ApprovalDecide, ApprovalDecision, GrantPreview},
    envelope::Request as RpcRequest,
    sanitize::sanitize_text,
};
use tokio::sync::{Notify, mpsc, oneshot};
use uuid::Uuid;

mod client;
use super::gateway::local_control::local_approvals::worker_preview;
pub use client::{ApprovalPresence, decide, pending, verify_pending};

const STALE: &str = "审批已处理、过期或工单已改变，请刷新。";
const UNAVAILABLE: &str = "暂时无法连接项目审批服务，请确认执行者仍在运行。";
const TTL: u64 = 30 * 60 * 1000;

type Reply = oneshot::Sender<bool>;
#[derive(Clone)]
pub(super) struct Gateway {
    cards: Arc<std::sync::Mutex<Vec<WorkApproval>>>,
    queue: mpsc::Sender<(ApprovalDecide, Option<WorkApproval>, Reply)>,
    verify: mpsc::Sender<(WorkApproval, oneshot::Sender<ApprovalPresence>)>,
}

impl Gateway {
    pub(super) async fn route(
        &self,
        server: &DaemonServer,
        request: Request<Incoming>,
        cancel: CancellationToken,
    ) -> Response<ServerBody> {
        if !server.authorized_bearer(&request)
            || request.headers().contains_key("origin")
            || request.uri().query().is_some()
        {
            return control::token_invalid();
        }
        let path = request.uri().path();
        if request.method() == Method::GET && path == "/events/latest" {
            let cards = crate::lock_unpoisoned(&self.cards);
            let events: Vec<_> = cards
                .iter()
                .filter(|card| card.expires_at > now_ms())
                .map(|card| json!({"type":"approval.requested","data":card}))
                .collect();
            return json_response(&json!({"events":events,"has_more":false}));
        }
        if request.method() == Method::POST && path == "/verify" {
            if !control::json_content_type(&request) {
                return text_response(StatusCode::BAD_REQUEST, "expected JSON");
            }
            let bytes =
                match body::read_rpc_body(request.into_body(), &cancel, server.config.body_timeout)
                    .await
                {
                    Ok(bytes) => bytes,
                    Err(reply) => return *reply,
                };
            let Ok(card) = serde_json::from_slice::<WorkApproval>(&bytes) else {
                return text_response(StatusCode::BAD_REQUEST, "invalid approval");
            };
            let (reply, done) = oneshot::channel();
            if self.verify.try_send((card, reply)).is_err() {
                return text_response(StatusCode::SERVICE_UNAVAILABLE, "busy");
            }
            return tokio::select! {
                _ = cancel.cancelled() => text_response(StatusCode::REQUEST_TIMEOUT, "closed"),
                result = done => match result {
                    Ok(state) => json_response(&json!({"state":state})),
                    Err(_) => text_response(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
                },
            };
        }
        if request.method() != Method::POST || path != "/rpc" {
            return text_response(StatusCode::NOT_FOUND, "not found");
        }
        if !control::json_content_type(&request) {
            return text_response(StatusCode::BAD_REQUEST, "expected JSON");
        }
        let bytes =
            match body::read_rpc_body(request.into_body(), &cancel, server.config.body_timeout)
                .await
            {
                Ok(bytes) => bytes,
                Err(reply) => return *reply,
            };
        let Some((id, decision, card)) = parse_decision(&bytes) else {
            return text_response(StatusCode::BAD_REQUEST, "invalid decision");
        };
        let (reply, done) = oneshot::channel();
        if self.queue.try_send((decision, card, reply)).is_err() {
            return text_response(StatusCode::SERVICE_UNAVAILABLE, "busy");
        }
        tokio::select! {
            _ = cancel.cancelled() => text_response(StatusCode::REQUEST_TIMEOUT, "closed"),
            result = done => if matches!(result, Ok(true)) {
                json_response(&json!({"v":TRANSPORT_VERSION,"id":id,"result":{"decision_seq":1}}))
            } else {
                text_response(StatusCode::CONFLICT, STALE)
            },
        }
    }
}

fn parse_decision(bytes: &[u8]) -> Option<(String, ApprovalDecide, Option<WorkApproval>)> {
    if bytes.len() > 4096 {
        return None;
    }
    let mut value: Value = serde_json::from_slice(bytes).ok()?;
    let card = value
        .as_object_mut()?
        .remove("displayed_card")
        .map(serde_json::from_value)
        .transpose()
        .ok()?;
    if value["schema_version"] != SCHEMA_VERSION {
        return None;
    }
    let request: RpcRequest = serde_json::from_value(value).ok()?;
    if !matches!(
        request.method.as_str(),
        "approval.decide" | "approval.decide.bound"
    ) || (card.is_some() && request.method != "approval.decide.bound")
        || request.v != TRANSPORT_VERSION
    {
        return None;
    }
    let decision: ApprovalDecide = serde_json::from_value(Value::Object(request.params)).ok()?;
    if decision.decision_seq != 0
        || request.id != decision.approval_id
        || decision
            .reason
            .as_deref()
            .is_some_and(|reason| reason.len() > 512 || sanitize_text(reason, &[]) != reason)
        || (decision.decision != ApprovalDecision::Deny && decision.reason.is_some())
        || (decision.decision == ApprovalDecision::Deny
            && decision
                .reason
                .as_deref()
                .is_none_or(|reason| !valid_deny_reason(reason)))
    {
        return None;
    }
    Some((request.id, decision, card))
}

fn ticket_scope(card: &WorkApproval) -> GrantPreview {
    GrantPreview {
        resource_scope: vec![
            format!("ticket:{}", card.ticket_id),
            format!("run:{}", card.run_id),
        ],
        expires_at_ms: card.expires_at,
    }
}

fn choice(card: &WorkApproval, request: &ApprovalDecide) -> Option<WorkDecision> {
    if request.decision_seq != 0
        || request.approval_id != card.request_id
        || card.expires_at <= now_ms()
    {
        return None;
    }
    match request.decision {
        ApprovalDecision::Deny if request.scope.is_none() => Some(WorkDecision::Deny),
        ApprovalDecision::AllowOnce if card.allow_once && request.scope.is_none() => {
            Some(WorkDecision::Once)
        }
        // Convert this scoped option to a per-call decision. It must never
        // enter the persistent ApprovedAlways/standing-grant path.
        ApprovalDecision::AllowAlways
            if card.allow_ticket && request.scope == Some(ticket_scope(card)) =>
        {
            Some(WorkDecision::Ticket)
        }
        _ => None,
    }
}

enum Channel {
    Dispatch(TicketOwner),
    Editor(EditorOwner),
}

impl Channel {
    fn publish(&self, view: &ApprovalView, port: u16, token: &str) -> Result<Registration, String> {
        match self {
            Self::Dispatch(owner) => owner.publish(&view.record, port, token),
            Self::Editor(owner) => owner.publish(&view.record, port, token),
        }
    }

    fn card(&self, session: &AgentSession, view: &ApprovalView) -> Option<WorkApproval> {
        let record = &view.record;
        let (ticket_id, project, run_id, summary, allow_once, allow_ticket) = match self {
            Self::Dispatch(owner) => {
                let project = owner.check(record).ok()?;
                let (summary, once, ticket) = worker_preview(session, view)?;
                (
                    owner.ticket(),
                    project,
                    record.run_id.clone(),
                    summary,
                    once,
                    ticket,
                )
            }
            Self::Editor(owner) => {
                let project = owner.check(record)?;
                let args = session
                    .approval_broker()
                    .review_arguments(&record.approval_id)?;
                if kiana_session::approval_broker::args_digest(&args) != record.args_digest {
                    return None;
                }
                let text = kiana_json::stringify_native(&args);
                let safe = record.resource_scope["safe_review"] == true
                    && text.len() <= 4096
                    && sanitize_text(&text, &[]) == text;
                let summary = if safe {
                    text
                } else {
                    "参数已隐藏或过长，请在 Kiana IDE 中核对。".into()
                };
                (
                    owner.id(),
                    project,
                    owner.session().to_owned(),
                    summary,
                    safe,
                    false,
                )
            }
        };
        Some(WorkApproval {
            request_id: record.approval_id.clone(),
            instance_id: Some(session.approval_instance_id(view)?),
            ticket_id: ticket_id.to_owned(),
            project,
            work_id: record.work_id,
            run_id,
            tool: sanitize_text(&record.tool, &[]),
            summary,
            reason: sanitize_text(&record.reason, &[])
                .chars()
                .take(256)
                .collect(),
            expires_at: record.expires_at_ms,
            allow_once,
            allow_ticket,
        })
    }
}

fn classify_presence(
    card: &WorkApproval,
    current: Option<Option<WorkApproval>>,
    now: u64,
) -> ApprovalPresence {
    match current {
        None => ApprovalPresence::NotPending,
        Some(None) => ApprovalPresence::Unknown,
        Some(Some(current)) if current == *card && current.expires_at > now => {
            ApprovalPresence::Pending
        }
        Some(Some(_)) => ApprovalPresence::NotPending,
    }
}

/// The owner receives commands on the same LocalSet that owns the journal.
struct Owner {
    session: AgentSession,
    owner: Channel,
    token: String,
    port: u16,
    registration: Option<Registration>,
    grant: Option<(String, String)>,
    gateway: Gateway,
}

impl Owner {
    async fn refresh(&mut self) {
        let mut cards = vec![];
        for view in self.session.pending_approvals(false).await {
            let Some(card) = self.owner.card(&self.session, &view) else {
                continue;
            };
            if card.allow_ticket
                && let Some((run, source)) = &self.grant
                && run == &card.run_id
                && self
                    .session
                    .decide_work_bound(
                        &view,
                        card.instance_id.as_deref().unwrap_or_default(),
                        ApprovalDecisionKind::Approved,
                        &format!("ticket:{}:{source}", card.ticket_id),
                        None,
                    )
                    .await
                    .is_ok()
            {
                continue;
            }
            if self.registration.is_none() {
                self.registration = self.owner.publish(&view, self.port, &self.token).ok();
                if self.registration.is_none() {
                    // A trusted IDE still has the main approval client if its
                    // optional sibling-terminal rendezvous is unavailable.
                    if matches!(&self.owner, Channel::Editor(_)) {
                        continue;
                    }
                    let _ = self
                        .session
                        .deny_work(&card.request_id, Some("无法安全发布本机审批。".into()))
                        .await;
                    continue;
                }
            }
            cards.push(card);
        }
        if cards.is_empty() {
            self.registration = None;
        }
        *crate::lock_unpoisoned(&self.gateway.cards) = cards;
    }

    async fn decide(&mut self, request: ApprovalDecide, displayed: Option<WorkApproval>) -> bool {
        let id = &request.approval_id;
        let Some(view) = self
            .session
            .pending_approvals(false)
            .await
            .into_iter()
            .find(|view| &view.record.approval_id == id)
        else {
            return false;
        };
        let Some(card) = self.owner.card(&self.session, &view) else {
            return false;
        };
        // Legacy clients cannot establish which card was displayed; fail closed.
        if displayed.as_ref() != Some(&card) {
            return false;
        }
        let Some(decision) = choice(&card, &request) else {
            return false;
        };
        let (kind, actor) = match decision {
            WorkDecision::Once => (ApprovalDecisionKind::Approved, "user".to_string()),
            WorkDecision::Ticket => (
                ApprovalDecisionKind::Approved,
                format!("ticket:{}:{id}", card.ticket_id),
            ),
            WorkDecision::Deny => (ApprovalDecisionKind::Denied, "user".to_string()),
        };
        let result = self
            .session
            .decide_work_bound(
                &view,
                card.instance_id.as_deref().unwrap_or_default(),
                kind,
                &actor,
                request.reason,
            )
            .await;
        let Some(applied) = result.ok().and_then(|view| view.decision) else {
            return false;
        };
        match decision {
            WorkDecision::Once => applied.decision == ApprovalDecisionKind::Approved,
            WorkDecision::Deny => applied.decision == ApprovalDecisionKind::Denied,
            WorkDecision::Ticket => {
                if applied.decision != ApprovalDecisionKind::Approved
                    || applied.decided_by != format!("ticket:{}:{id}", card.ticket_id)
                {
                    return false;
                }
                self.grant = Some((card.run_id, card.request_id));
                true
            }
        }
    }

    async fn drive(
        mut self,
        mut queue: mpsc::Receiver<(ApprovalDecide, Option<WorkApproval>, Reply)>,
        mut verify: mpsc::Receiver<(WorkApproval, oneshot::Sender<ApprovalPresence>)>,
        changed: Arc<Notify>,
        stop: CancellationToken,
    ) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => break,
                Some((decision, card, reply)) = queue.recv() => {
                    if !reply.is_closed() {
                        let applied = self.decide(decision, card).await;
                        self.refresh().await;
                        let _ = reply.send(applied);
                    }
                }
                Some((card, reply)) = verify.recv() => {
                    if !reply.is_closed() {
                        let views = self.session.pending_approvals(false).await;
                        let current = views.iter().find(|view| view.record.approval_id == card.request_id)
                            .map(|view| self.owner.card(&self.session, view));
                        let state = classify_presence(&card, current, now_ms());
                        if reply.send(state).is_err() {
                            continue;
                        }
                    }
                }
                _ = changed.notified() => self.refresh().await,
                _ = tick.tick(), if self.registration.is_some() => self.refresh().await,
            }
        }
    }
}

/// Dropping this handle is scoped to the child, not to any rendering desk.
pub struct TicketApprovals {
    stop: CancellationToken,
    unsubscribe: AgentSessionUnsubscribe,
    network: DaemonTask,
    owner: JoinHandle<()>,
}

impl Drop for TicketApprovals {
    fn drop(&mut self) {
        (self.unsubscribe)();
        self.stop.cancel();
        self.network.abort();
        self.owner.abort();
    }
}

/// Start a narrow private listener before the ordinary reviewed take claims
/// its Run. It publishes nothing until the journal proves a live binding.
pub async fn bind(
    session: &AgentSession,
    ticket: &str,
    ttl_ms: Option<u64>,
) -> Result<TicketApprovals, String> {
    let owner = TicketOwner::open(session, ticket)?;
    bind_channel(session, Channel::Dispatch(owner), ttl_ms).await
}

/// Expose only local foreground decisions to this project's other terminals.
/// The main Host credential and the full control API never leave the IDE.
pub async fn bind_editor(session: &AgentSession) -> Result<TicketApprovals, String> {
    let root = kiana_session::workspace_home::root(&session.settings_manager().agent_dir(), None);
    let editor = EditorOwner::open(root, session.session_cwd().into(), session.session_id())?;
    bind_channel(session, Channel::Editor(editor), None).await
}

async fn bind_channel(
    session: &AgentSession,
    owner: Channel,
    ttl_ms: Option<u64>,
) -> Result<TicketApprovals, String> {
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let config = DaemonConfig {
        auth_token: Some(token.clone()),
        allowed_origins: vec![],
        header_timeout: Duration::from_secs(2),
        body_timeout: Duration::from_secs(2),
        max_connections: 16,
        ..Default::default()
    };
    let listener = bind_tcp(config.bind_addr).await.map_err(|_| UNAVAILABLE)?;
    let port = listener.local_addr().map_err(|_| UNAVAILABLE)?.port();
    let mut server = DaemonServer::new(EventFeed::new(), config);
    let (sender, queue) = mpsc::channel(16);
    let (verify_sender, verify_queue) = mpsc::channel(16);
    let gateway = Gateway {
        cards: Default::default(),
        queue: sender,
        verify: verify_sender,
    };
    server.dispatch = Some(gateway.clone());
    let stop = server.shutdown.clone();
    if matches!(&owner, Channel::Dispatch(_)) {
        session.set_approval_ttl_ms(ttl_ms.unwrap_or(TTL).clamp(100, 86_400_000));
        session.bind_worker_desktop(stop.clone());
    }
    let changed = Arc::new(Notify::new());
    let notify = changed.clone();
    let unsubscribe = session.subscribe(Arc::new(move |event| {
        if matches!(
            event,
            AgentSessionEvent::PermissionRequested {
                approval_id: Some(_),
                ..
            } | AgentSessionEvent::PermissionDecided {
                approval_id: Some(_),
                ..
            }
        ) {
            notify.notify_one();
        }
    }));
    let owner = Owner {
        session: session.clone(),
        owner,
        token,
        port,
        registration: None,
        grant: None,
        gateway,
    };
    Ok(TicketApprovals {
        network: tokio::spawn(server.serve(listener)),
        owner: tokio::task::spawn_local(owner.drive(queue, verify_queue, changed, stop.clone())),
        stop,
        unsubscribe,
    })
}

#[cfg(test)]
mod reason_tests {
    use super::*;

    #[test]
    fn bound_method_carries_the_displayed_card_and_legacy_cannot_smuggle_one() {
        let card = WorkApproval {
            request_id: "request".into(),
            instance_id: Some("instance".into()),
            ticket_id: "ticket".into(),
            project: "project".into(),
            work_id: 1,
            run_id: "run".into(),
            tool: "read".into(),
            summary: "A".into(),
            reason: "review".into(),
            expires_at: now_ms() + 60_000,
            allow_once: true,
            allow_ticket: false,
        };
        let params = ApprovalDecide {
            approval_id: "request".into(),
            decision_seq: 0,
            decision: ApprovalDecision::AllowOnce,
            scope: None,
            reason: None,
            idempotency_key: None,
        };
        let mut request = json!({"v":TRANSPORT_VERSION,"schema_version":SCHEMA_VERSION,
            "method":"approval.decide.bound","id":"request","params":params,"displayed_card":card});
        let bytes = kiana_json::stringify_native(&request).into_bytes();
        let (_, _, received) = parse_decision(&bytes).unwrap();
        assert_eq!(received.as_ref(), Some(&card));
        request["method"] = json!("approval.decide");
        assert!(parse_decision(kiana_json::stringify_native(&request).as_bytes()).is_none());
        request.as_object_mut().unwrap().remove("displayed_card");
        assert!(
            parse_decision(kiana_json::stringify_native(&request).as_bytes())
                .unwrap()
                .2
                .is_none()
        );
    }

    #[test]
    fn device_parser_and_relay_validator_accept_the_same_reason() {
        for (reason, expected) in [
            ("这次只留草稿", true),
            ("请检查 sk-test", true),
            ("sk-123456789012", false),
            ("sk-\u{feff}12345678901", false),
            ("token=secret", false),
            (" ", false),
            ("\u{feff}", false),
            ("带\u{202e}方向", false),
            ("两行\n文字", false),
        ] {
            let params = ApprovalDecide {
                approval_id: "request".into(),
                decision_seq: 0,
                decision: ApprovalDecision::Deny,
                scope: None,
                reason: Some(reason.into()),
                idempotency_key: None,
            };
            let request = json!({"v":TRANSPORT_VERSION,"schema_version":SCHEMA_VERSION,
                "method":"approval.decide","id":"request","params":params});
            let bytes = kiana_json::stringify_native(&request).into_bytes();
            assert_eq!(valid_deny_reason(reason), expected, "{reason:?}");
            assert_eq!(parse_decision(&bytes).is_some(), expected, "{reason:?}");
        }
    }
}

#[cfg(test)]
mod verify_tests;
