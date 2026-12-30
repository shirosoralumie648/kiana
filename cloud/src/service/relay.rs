//! One Durable Object per account. The public Worker replaces all caller
//! headers with a verified principal before making this internal request.
pub(super) mod phone;
pub(super) mod pm;
mod pm_handoff;
mod pm_history;
mod presence;
mod proof;
mod reminders;
mod watch;
use crate::domain::{digest, valid_id};
use crate::route::{Route, task_id};
use kiana_protocol::mesh_sync::relay::{
    MeshWireFrame as Frame, decode_mesh_frame, encode_mesh_frame, work::WorkMessage,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use worker::{
    DurableObject, Env, Method, Request, RequestInit, Response, State, WebSocket,
    WebSocketIncomingMessage, WebSocketPair, durable_object,
};

use super::auth::Principal;
use super::http::*;

pub async fn internal(env: &Env, user: &Principal, path: &str, body: Option<String>) -> Api {
    let stub = env
        .durable_object("ACCOUNTS")?
        .get_by_name(&user.account_id)?;
    let mut init = RequestInit::new();
    let mut body = body;
    let watcher = if path == "/pm/watch" || path.starts_with("/phone/watch/") {
        body.take()
    } else {
        None
    };
    let json_body = body.is_some();
    if let Some(body) = body {
        init.with_method(Method::Post).with_body(Some(body.into()));
    }
    let mut req = Request::new_with_init(&format!("https://account.internal{path}"), &init)?;
    let headers = req.headers_mut()?;
    if json_body {
        headers.set("Content-Type", "application/json")?;
    }
    headers.set("X-Kiana-Account", &user.account_id)?;
    headers.set("X-Kiana-Expires", &user.expires_at.to_string())?;
    if let Some(id) = &user.device_id {
        headers.set("X-Kiana-Device", id)?;
    }
    if let Some(session) = watcher {
        headers.set("X-Kiana-Watch", &session)?;
    }
    if matches!(path, "/relay" | "/pm/watch")
        || path.starts_with("/phone/relay/")
        || path.starts_with("/phone/watch/")
    {
        headers.set("Upgrade", "websocket")?;
    }
    Ok(stub.fetch_with_request(req).await?)
}

/// Schedule pending push work from a trusted server-side account event.
/// The service identity is never exposed to clients and can only request the alarm.
pub(super) async fn schedule_push(env: &Env, account: &str) -> Api<()> {
    let service = Principal {
        account_id: account.into(),
        device_id: None,
        expires_at: now().saturating_add(60_000),
        persistent: 0,
    };
    let response = internal(env, &service, "/pm/push-alarm", Some("{}".into())).await?;
    if response.status_code() != 204 {
        return Err(Fault(503, "push_schedule_unavailable"));
    }
    Ok(())
}

#[derive(Serialize, Deserialize, Clone)]
struct Identity {
    device: String,
    expires: u64,
    #[serde(default)]
    last_seen_at: u64,
    /// Task capabilities belong to this socket, never to a later connection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    approval_v2: Vec<String>,
    /// Capability probes are one handshake per task on this socket.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    approval_probe_v2: Vec<String>,
    #[serde(default)]
    connection_id: String,
}

#[durable_object]
pub struct Account {
    pm_lock: futures::lock::Mutex<()>,
    presence: std::cell::RefCell<std::collections::BTreeMap<String, crate::presence::Probe>>,
    state: State,
    env: Env,
}

impl DurableObject for Account {
    fn new(state: State, env: Env) -> Self {
        Self {
            state,
            env,
            pm_lock: futures::lock::Mutex::new(()),
            presence: std::cell::RefCell::new(std::collections::BTreeMap::new()),
        }
    }

    async fn fetch(&self, req: Request) -> worker::Result<Response> {
        if req.method() == Method::Get && req.path() == super::ops::RELAY_PROBE {
            self.state.storage().get_alarm().await?;
            return Ok(Response::empty()?.with_status(204));
        }
        finish(self.route(req).await)
    }

    async fn websocket_message(
        &self,
        ws: WebSocket,
        incoming: WebSocketIncomingMessage,
    ) -> worker::Result<()> {
        if phone::socket(&ws).is_some() {
            if let WebSocketIncomingMessage::String(text) = incoming
                && let Err(Fault(_, code)) = self.phone_message(&ws, &text).await
            {
                worker::console_warn!("phone message rejected: {code}");
            }
            return Ok(());
        }
        let result = match incoming {
            WebSocketIncomingMessage::String(text) => self.receive(&ws, &text).await,
            _ => Err(INVALID),
        };
        if let Err(Fault(status, code)) = result {
            if matches!(status, 401 | 403) {
                let _ = ws.close(Some(4003), Some("authorization expired"));
            } else {
                let _ = send(
                    &ws,
                    &Frame::ControlError {
                        code: code.into(),
                        message: "Unable to route frame".into(),
                    },
                );
            }
        }
        Ok(())
    }

    async fn websocket_close(
        &self,
        ws: WebSocket,
        _code: usize,
        _reason: String,
        _clean: bool,
    ) -> worker::Result<()> {
        if let Some(me) = phone::socket(&ws)
            && me.role == "desktop"
        {
            self.phone_desktop_gone(&me.pair);
        }
        let device = ws
            .deserialize_attachment::<Identity>()
            .ok()
            .flatten()
            .is_some();
        let _ = ws.close(Some(1000), Some("closed"));
        if device {
            self.changed();
        }
        Ok(())
    }

    async fn websocket_error(&self, ws: WebSocket, _error: worker::Error) -> worker::Result<()> {
        if let Some(me) = phone::socket(&ws)
            && me.role == "desktop"
        {
            self.phone_desktop_gone(&me.pair);
        }
        let _ = ws.close(Some(1011), Some("connection error"));
        Ok(())
    }

    async fn alarm(&self) -> worker::Result<Response> {
        self.sweep().await?;
        Response::empty()
    }
}

fn send(ws: &WebSocket, frame: &Frame) -> Api<()> {
    let text = encode_mesh_frame(frame).map_err(|_| INVALID)?;
    ws.send_with_str(&text)
        .map_err(|_| Fault(409, "device_offline"))
}

fn identity(ws: &WebSocket) -> Option<Identity> {
    let peer = ws.deserialize_attachment::<Identity>().ok().flatten()?;
    (peer.expires > now() && ws.as_ref().ready_state() == 1).then_some(peer)
}

impl Account {
    fn online(&self) -> Vec<String> {
        self.state
            .get_websockets()
            .iter()
            .filter_map(identity)
            .map(|i| i.device)
            .collect()
    }

    fn socket(&self, id: &str) -> Api<WebSocket> {
        self.state
            .get_websockets_with_tag(id)
            .into_iter()
            .find(|ws| identity(ws).is_some_and(|peer| peer.device == id))
            .ok_or(Fault(409, "device_offline"))
    }

    async fn delete_account(&self, db: &worker::D1Database) -> Api {
        let _serial = self.pm_lock.lock().await;
        for socket in self.state.get_websockets() {
            let _ = socket.close(Some(4003), Some("account deleted"));
        }
        let desk = self.state.id().to_string();
        let mut batch = Vec::new();
        for table in [
            "pm_console_snapshots_v4",
            "pm_console_snapshots_v3",
            "pm_console_snapshots_v2",
            "pm_console_snapshots",
            "pm_console_messages",
            "pm_console_tickets",
            "pm_console_plans",
            "pm_console_timeline",
            "pm_console_redispatch",
            "pm_console_approval_decisions",
            "pm_approval_reminders",
        ] {
            batch.push(super::db::stmt(
                db,
                &format!("DELETE FROM {table} WHERE desk=?1"),
                &[desk.as_str().into()],
            )?);
        }
        db.batch(batch).await?;
        self.state.storage().delete_alarm().await?;
        self.state.storage().delete_all().await?;
        Ok(Response::empty()?.with_status(204))
    }

    async fn route(&self, mut req: Request) -> Api {
        let account = req
            .headers()
            .get("X-Kiana-Account")?
            .filter(|id| valid_id(id))
            .ok_or(DENIED)?;
        let expires = req
            .headers()
            .get("X-Kiana-Expires")?
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|v| *v > now())
            .ok_or(UNAUTHORIZED)?;
        let path = req.path();
        let db = self.env.d1("DB")?;
        let state = super::db::one::<serde_json::Value>(
            &db,
            "SELECT EXISTS(SELECT 1 FROM account_deletions WHERE account_id=a.id
             AND due_at<=?2 AND started_at IS NOT NULL) AS deleting FROM accounts a WHERE a.id=?1",
            &[account.as_str().into(), super::db::ms(now())],
        )
        .await?
        .ok_or(DENIED)?;
        let deleting = state["deleting"].as_u64() == Some(1);
        if path == "/account/delete" {
            if !deleting || req.method() != Method::Post {
                return Err(DENIED);
            }
            return self.delete_account(&db).await;
        }
        if deleting {
            return Err(DENIED);
        }
        match path.as_str() {
            path if path.starts_with("/phone/") => self.phone_route(req, &account, expires).await,
            "/pm/watch" => self.watch(req, &account, expires).await,
            "/pm/logout" => self.forget_browser(req).await,
            "/pm/devices" => {
                self.changed();
                Ok(Response::empty()?.with_status(204))
            }
            "/pm/push-filters" if req.method() == Method::Post => {
                let filters: serde_json::Value = body(&mut req, 8192).await?;
                let _guard = self.pm_lock.lock().await;
                let desk = self.state.id().to_string();
                crate::service::push::save_filters_locked(&db, &desk, &account, filters).await?;
                crate::service::push::digest::arm(&self.state, &db, &desk).await?;
                Ok(Response::empty()?.with_status(204))
            }
            "/pm/push-claim" if req.method() == Method::Post => {
                #[derive(Deserialize)]
                struct Claim {
                    trusted: bool,
                    sid: String,
                    claim_id: String,
                }
                let input: Claim = body(&mut req, 1024).await?;
                if input.sid.len() != 43 || input.claim_id.len() != 43 {
                    return Err(INVALID);
                }
                // This endpoint is reachable only through the internal account
                // binding; its caller supplies an already authenticated selection.
                let _guard = self.pm_lock.lock().await;
                let desk = self.state.id().to_string();
                let snapshot = self.read_pm_snapshot().await?;
                let claim = crate::service::push::digest::filter_claim(
                    &db,
                    &self.env,
                    &desk,
                    &snapshot,
                    now(),
                    (input.trusted, &input.sid, &input.claim_id),
                )
                .await?;
                crate::service::push::digest::arm(&self.state, &db, &desk).await?;
                json(json!({"claim":claim}))
            }
            "/pm/push-alarm" if req.method() == Method::Post => {
                // Schedule a sweep even after cancellation: the pause backlog can
                // now be due while other quiet-hour deadlines remain unchanged.
                let storage = self.state.storage();
                let at = now().saturating_add(1);
                if storage
                    .get_alarm()
                    .await?
                    .is_none_or(|alarm| alarm > at as i64)
                {
                    storage.set_alarm(1_i64).await?;
                }
                Ok(Response::empty()?.with_status(204))
            }
            "/pm/reminders" if req.method() == Method::Post => self.reminders(req).await,
            "/pm/plan/stop" => self.plan_stop(req).await,
            "/pm/plan/abandon" => self.plan_abandon(req).await,
            "/pm/history" | "/pm/history/export" | "/pm/history/clear" => {
                self.history_api(req).await
            }
            "/pm/tickets/cancel-queued" if req.method() == Method::Post => {
                self.cancel_queued(req, &account).await
            }
            path if path.starts_with("/pm/tickets/") => self.history_api(req).await,
            "/pm/handoff" => self.handoff(req, &account).await,
            "/pm/plan" => self.pm_plan(req, &account).await,
            "/pm/outcomes-v1" if req.method() == Method::Get => {
                let _guard = self.pm_lock.lock().await;
                let desk = self.read_pm_snapshot().await?;
                json(desk.history_view())
            }
            "/pm" => self.pm_request(req, &account).await,
            "/pm/grant" | "/pm/redeem" => self.proof(req, &account).await,
            "/online" => json(json!(self.online())),
            path if path.starts_with("/device-jobs/") => {
                let id = &path["/device-jobs/".len()..];
                self.device_jobs(id).await
            }
            "/relay" => {
                let device = req
                    .headers()
                    .get("X-Kiana-Device")?
                    .filter(|id| valid_id(id))
                    .ok_or(DENIED)?;
                self.accept(
                    &account,
                    Identity {
                        device,
                        expires,
                        last_seen_at: now(),
                        approval_v2: Vec::new(),
                        approval_probe_v2: Vec::new(),
                        connection_id: uuid::Uuid::new_v4().to_string(),
                    },
                )
                .await
            }
            path if path.starts_with("/revoke/") => {
                let id = path.trim_start_matches("/revoke/");
                if !valid_id(id) {
                    return Err(INVALID);
                }
                self.state
                    .storage()
                    .put(&format!("revoked/{id}"), true)
                    .await?;
                for ws in self.state.get_websockets_with_tag(id) {
                    let _ = ws.close(Some(4003), Some("revoked"));
                }
                self.device_revoked(id).await?;
                self.changed();
                Ok(Response::empty()?.with_status(204))
            }
            _ => Err(NOT_FOUND),
        }
    }

    async fn accept(&self, account: &str, peer: Identity) -> Api {
        let id = &peer.device;
        // Re-check at the object boundary in case a revoke raced the upgrade.
        let db = self.env.d1("DB")?;
        let active:Option<serde_json::Value>=super::db::one(&db,
            "SELECT 1 AS active FROM devices WHERE account_id=? AND id=? AND revoked_at IS NULL AND expires_at>?",
            &[account.into(),id.as_str().into(),super::db::ms(now())]).await?;
        if active.is_none() || self.revoked(id).await? {
            return Err(UNAUTHORIZED);
        }
        for ws in self.state.get_websockets_with_tag(id) {
            let _ = ws.close(Some(4001), Some("replaced"));
        }
        let pair = WebSocketPair::new()?;
        self.state.accept_websocket_with_tags(&pair.server, &[id]);
        pair.server.serialize_attachment(&peer)?;
        let _ = super::devices::seen(&db, id, peer.last_seen_at).await;
        send(
            &pair.server,
            &Frame::DeviceHello {
                device_id: id.clone(),
                heartbeat_interval_ms: 15_000,
                expires_at: peer.expires,
            },
        )?;
        self.schedule().await?;
        self.flush_pending_cancels(Some(id), true).await?;
        self.probe_approvals(id, &pair.server).await;
        self.changed();
        super::ops::relay_connected();
        Ok(Response::from_websocket(pair.client)?)
    }

    async fn flush_pending_cancels(&self, device: Option<&str>, force: bool) -> worker::Result<()> {
        let storage = self.state.storage();
        let entries = storage
            .list_with_options(worker::ListOptions::new().prefix("route/"))
            .await?;
        for key in entries
            .keys()
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_string())
        {
            let Some(mut route) = storage.get::<Route>(&key).await? else {
                continue;
            };
            if route.finished
                || route.expires <= now()
                || route.from != pm::PM
                || !route.work
                || device.is_some_and(|id| id != route.to)
            {
                continue;
            }
            let Some(mut pending) = route.pending_cancel.clone() else {
                continue;
            };
            if key != format!("route/{}", digest(&pending.task_id)) || !force && !pending.due(now())
            {
                continue;
            }
            let Ok(socket) = self.socket(&route.to) else {
                continue;
            };
            pending.last_attempt_at = Some(now());
            route.pending_cancel = Some(pending.clone());
            storage.put(&key, &route).await?;
            let _ = send(
                &socket,
                &Frame::TaskCancel {
                    task_id: pending.task_id,
                },
            );
        }
        Ok(())
    }

    async fn probe_approvals(&self, device: &str, socket: &WebSocket) {
        let _guard = self.pm_lock.lock().await;
        let mut peer = identity(socket);
        let desk = match self.read_pm_snapshot().await {
            Ok(desk) => desk,
            Err(_) => {
                worker::console_warn!("approval capability probe: account state unavailable");
                return;
            }
        };
        for ticket in desk.tickets.iter().filter(|t| {
            t.device.as_deref() == Some(device)
                && t.expires_at > now()
                // A probe is an approval handshake, not a general task
                // capability announcement.  Sending it for every active
                // ticket races the executor's normal task stream (and older
                // clients treat the auxiliary frame as task output).
                && !t.pending_approvals.is_empty()
        }) {
            if peer.as_ref().is_some_and(|value| {
                value
                    .approval_probe_v2
                    .iter()
                    .any(|known| known == &ticket.task_id)
            }) {
                continue;
            }
            let key = format!("route/{}", digest(&ticket.task_id));
            let route = self.state.storage().get::<Route>(&key).await;
            let Ok(Some(route)) = route else {
                continue;
            };
            if route.from != pm::PM || route.to != device || !route.work || route.expires <= now() {
                continue;
            }
            match (WorkMessage::ApprovalCapabilityProbeV2 {}).frame(&ticket.task_id) {
                Ok(frame) => {
                    if send(socket, &frame).is_err() {
                        worker::console_warn!("approval capability probe: send failed");
                    } else if let Some(value) = peer.as_mut() {
                        if value.approval_probe_v2.len() >= 64 {
                            value.approval_probe_v2.remove(0);
                        }
                        value.approval_probe_v2.push(ticket.task_id.clone());
                        if let Err(error) = socket.serialize_attachment(value) {
                            worker::console_warn!("approval capability probe state: {error:?}");
                        }
                    }
                }
                Err(_) => worker::console_warn!("approval capability probe: invalid frame"),
            }
        }
    }

    async fn revoked(&self, id: &str) -> worker::Result<bool> {
        Ok(self
            .state
            .storage()
            .get::<bool>(&format!("revoked/{id}"))
            .await?
            .unwrap_or(false))
    }

    async fn receive(&self, ws: &WebSocket, text: &str) -> Api<()> {
        let mut peer = identity(ws).ok_or(UNAUTHORIZED)?;
        let id = &peer.device;
        if self.revoked(id).await? {
            return Err(UNAUTHORIZED);
        }
        let frame = decode_mesh_frame(text).map_err(|_| INVALID)?;
        match &frame {
            Frame::Heartbeat => {
                let at = now();
                send(ws, &Frame::HeartbeatAck { at })?;
                if at.saturating_sub(peer.last_seen_at) >= super::devices::SEEN_INTERVAL {
                    if let Ok(db) = self.env.d1("DB") {
                        let _ = super::devices::seen(&db, id, at).await;
                    }
                    peer.last_seen_at = at;
                    ws.serialize_attachment(&peer)?;
                }
                return Ok(());
            }
            Frame::TaskDispatch(task) => {
                let route = Route::start(id, task, now()).ok_or(INVALID)?;
                let key = format!("route/{}", digest(&task.task_id));
                let storage = self.state.storage();
                if storage.get::<Route>(&key).await?.is_some() {
                    return Err(Fault(409, "task_exists"));
                }
                let target = self.socket(&route.to)?;
                storage.put(&key, &route).await?;
                self.schedule().await?;
                return send(&target, &frame);
            }
            _ => {}
        }
        let task = task_id(&frame).ok_or(INVALID)?;
        let key = format!("route/{}", digest(task));
        let storage = self.state.storage();
        let mut route = storage.get::<Route>(&key).await?.ok_or(NOT_FOUND)?;
        let recipient = route
            .destination(id, &frame)
            .ok_or(Fault(409, "invalid_direction"))?;
        let terminal = matches!(frame, Frame::TaskResult { .. });
        if route.finished && terminal && route.work {
            return Self::ack(ws, task);
        }
        if route.expires <= now() {
            return Err(EXPIRED);
        }
        let approval_message = if let Frame::StreamChunk { content, .. } = &frame {
            WorkMessage::parse(content).ok()
        } else {
            None
        };
        let late_control = recipient == pm::PM
            && route.work
            && matches!(
                approval_message.as_ref(),
                Some(WorkMessage::ApprovalResultV2 { .. } | WorkMessage::ApprovalCapabilityV2 {})
            );
        if route.finished && !late_control {
            return Err(EXPIRED);
        }
        if recipient == pm::PM
            && let Some(WorkMessage::ApprovalPresenceResult {
                probe_id,
                request_id,
                instance_id,
                presence,
            }) = approval_message.as_ref()
        {
            self.approval_presence_reply(&peer, task, probe_id, request_id, instance_id, *presence);
            return Ok(());
        }
        let send_approval_probe = recipient == pm::PM
            && !route.finished
            && !peer.approval_probe_v2.iter().any(|known| known == task)
            && matches!(
                approval_message.as_ref(),
                Some(WorkMessage::ApprovalRequest(_))
            );
        if recipient == pm::PM
            && matches!(
                approval_message.as_ref(),
                Some(WorkMessage::ApprovalCapabilityV2 {})
            )
        {
            if !peer.approval_v2.iter().any(|known| known == task) {
                if peer.approval_v2.len() >= 64 {
                    peer.approval_v2.remove(0);
                }
                peer.approval_v2.push(task.to_owned());
                ws.serialize_attachment(&peer)?;
            }
            return Ok(());
        }
        if recipient == pm::PM {
            self.pm_reply(id, &frame).await?;
        } else {
            let target = self.socket(recipient)?;
            send(&target, &frame)?;
        }
        if terminal {
            route.finished = true;
            route.pending_cancel = None;
            storage.put(&key, &route).await?;
            if route.work {
                Self::ack(ws, task)?;
            }
        }
        if send_approval_probe {
            let probe = WorkMessage::ApprovalCapabilityProbeV2 {}
                .frame(task)
                .map_err(|_| INVALID)?;
            if send(ws, &probe).is_err() {
                worker::console_warn!("approval capability probe: send failed");
            } else {
                if peer.approval_probe_v2.len() >= 64 {
                    peer.approval_probe_v2.remove(0);
                }
                peer.approval_probe_v2.push(task.to_owned());
                if let Err(error) = ws.serialize_attachment(&peer) {
                    worker::console_warn!("approval capability probe state: {error:?}");
                }
            }
        }
        Ok(())
    }

    fn ack(ws: &WebSocket, task: &str) -> Api<()> {
        send(
            ws,
            &WorkMessage::TaskAck {}.frame(task).map_err(|_| INVALID)?,
        )
    }

    async fn schedule(&self) -> worker::Result<()> {
        let storage = self.state.storage();
        if storage.get_alarm().await?.is_none() {
            storage.set_alarm(60_000_i64).await?;
        }
        Ok(())
    }

    async fn sweep(&self) -> worker::Result<()> {
        for socket in self.state.get_websockets() {
            if !watch::active(&socket) && identity(&socket).is_none() && !phone::active(&socket) {
                let _ = socket.close(Some(4003), Some("expired"));
            }
        }
        let storage = self.state.storage();
        let entries = storage
            .list_with_options(worker::ListOptions::new().prefix("route/"))
            .await?;
        let mut alive = self.pm_alarm().await?;
        alive |= self.expire_proofs().await?;
        alive |= self.phone_sweep().await?;
        self.flush_pending_cancels(None, false).await?;
        for key in entries
            .keys()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_string())
        {
            if let Some(route) = storage.get::<Route>(&key).await? {
                if route.expires <= now() {
                    storage.delete(&key).await?;
                } else {
                    alive = true;
                }
            }
        }
        let next_digest = {
            // Keep the snapshot current while claims are filtered against it.
            // A later mutation still records resolved items for the wake reader.
            let _guard = self.pm_lock.lock().await;
            match self.read_pm_snapshot().await {
                Ok(desk) => crate::service::push::digest::flush(&self.state, &self.env, &desk)
                    .await
                    .unwrap_or_else(|_| Some(now() + 60_000)),
                Err(_) => Some(now() + 60_000),
            }
        };
        let next = if alive || !self.state.get_websockets().is_empty() {
            Some(next_digest.unwrap_or(u64::MAX).min(now() + 60_000))
        } else {
            next_digest
        };
        if let Some(at) = next {
            storage
                .set_alarm(at.saturating_sub(now()).max(1) as i64)
                .await?;
        }
        Ok(())
    }
}
