//! Self-hosted account PM. The HTTP side only accepts scoped one-use
//! proofs, while the outbound socket can only route Work envelopes.
//! No local workspace, shell or extension registry is created here.
use crate::mesh_client::channel::{self, Event};
use kiana_config::cloud::{DeviceSession, load_device_session, now_ms};
use kiana_pm_core::{self as core, Device, Outbound, Store};
use kiana_protocol::mesh_sync::relay::{MeshWireFrame as Frame, work::WorkMessage};
use kiana_session::personal_home::AccountDesk;
use serde_json::{Value, json};
use std::{io, net::SocketAddr, rc::Rc, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{Mutex, mpsc},
};

mod approval;
mod http;

use approval::Connection;

struct Desk {
    store: AccountDesk,
    user: Arc<DeviceSession>,
    gate: Mutex<Option<Connection>>,
}

pub async fn serve(
    address: SocketAddr,
    ready: impl FnOnce(SocketAddr) -> io::Result<()>,
) -> Result<(), String> {
    if !address.ip().is_loopback() || kiana_core::config::is_offline_mode_enabled() {
        return Err("自托管 PM 需要本机回环地址和在线账号。".into());
    }
    let session = load_device_session()
        .map_err(|e| e.to_string())?
        .ok_or("请先为 PM 服务器执行 kiana login --device-code。")?;
    let store = AccountDesk::open(
        &kiana_core::config::get_agent_dir(),
        &session.origin,
        &session.account_id,
    )
    .map_err(|e| e.to_string())?;
    store.load().await.map_err(|_| "PM 记录无法读取。")?;
    let listener = TcpListener::bind(address)
        .await
        .map_err(|_| "PM 端口不可用。")?;
    let user = Arc::new(session);
    let desk = Rc::new(Desk {
        store,
        user: user.clone(),
        gate: Mutex::new(None),
    });
    let (tx, mut rx) = mpsc::channel(128);
    let transport = tokio::spawn(channel::drive(user, tx));
    let result = desk.listen(listener, &mut rx, ready).await;
    transport.abort();
    let _ = transport.await;
    result
}

impl Desk {
    async fn listen(
        self: &Rc<Self>,
        listener: TcpListener,
        input: &mut mpsc::Receiver<Event>,
        ready: impl FnOnce(SocketAddr) -> io::Result<()>,
    ) -> Result<(), String> {
        let mut announce = Some(ready);
        let capacity = Arc::new(tokio::sync::Semaphore::new(24));
        let mut alarm = tokio::time::interval(Duration::from_secs(3));
        let interrupt = tokio::signal::ctrl_c();
        tokio::pin!(interrupt);
        loop {
            tokio::select! {
                _=&mut interrupt=>return Ok(()),
                accepted=listener.accept()=>{
                    let (socket,addr)=accepted.map_err(|_|"PM 连接失败。")?;
                    if !addr.ip().is_loopback(){continue;}
                    let Ok(slot)=capacity.clone().try_acquire_owned()else{continue};
                    let desk=self.clone();
                    tokio::task::spawn_local(async move{
                        let _slot=slot;
                        http::serve(socket,desk).await;
                    });
                }
                _=alarm.tick()=>{
                    if !load_device_session().map_err(|e| e.to_string())?.is_some_and(|active|
                        active.origin==self.user.origin&&active.device_id==self.user.device_id
                        &&active.access_token()==self.user.access_token()){
                        return Err("登录状态已变更，PM 已停止。".into());
                    }
                    let mut sender=self.gate.lock().await;
                    let (state,jobs)=core::advance(&self.store,now_ms()).await.map_err(|_|"PM 账本写入失败。")?;
                    if let Some(peer)=sender.as_mut(){
                        peer.refresh(&state,now_ms());
                    }
                    if deliver(sender.as_ref(),&state,jobs).is_err(){
                        kiana_core::tracing::warn!("PM scheduled delivery unavailable");
                    }
                }
                event=input.recv()=>match event{
                    Some(Event::Online(sender))=>{
                        let mut peer=Connection::new(sender);
                        let state=self.store.load().await.map_err(|_|"无法读取 PM 账本。")?;
                        peer.refresh(&state,now_ms());
                        *self.gate.lock().await=Some(peer);
                        if let Some(notify)=announce.take(){
                            notify(listener.local_addr().map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
                        }
                    }
                    Some(Event::Offline)=>*self.gate.lock().await=None,
                    Some(Event::Received(frame))=>self.on_frame(*frame).await?,
                    None=>return Err("登录已过期，请重新登录。".into()),
                }
            }
        }
    }

    async fn on_frame(&self, frame: Frame) -> Result<(), String> {
        // Ordinary relay direction checks admit replies only from the
        // assigned executor. Look up the immutable device for this route.
        let id = match &frame {
            Frame::StreamChunk { task_id, .. } | Frame::TaskResult { task_id, .. } => task_id,
            _ => return Ok(()),
        };
        let mut guard = self.gate.lock().await;
        let Some(peer) = guard.as_mut() else {
            return Ok(());
        };
        let view = self.store.load().await.map_err(|_| "无法读取 PM 账本。")?;
        let Some(ticket) = view.ticket(id) else {
            return Ok(());
        };
        let Some(device) = ticket.device.as_deref() else {
            return Ok(());
        };
        let now = now_ms();
        if ticket.expires_at <= now {
            return Ok(());
        }
        let message = match &frame {
            Frame::StreamChunk { content, .. } => WorkMessage::parse(content).ok(),
            _ => None,
        };
        if let Some(WorkMessage::ApprovalCapabilityV2 {}) = &message {
            if ticket.state.active() {
                peer.capability(id);
            }
            return Ok(());
        }
        // A reconnected executor projects a legacy card even if this
        // controller stayed online. Core refuses a downgrade, so renew
        // the handshake against the stored identity before that check.
        if let Some(WorkMessage::ApprovalRequest(card)) = &message
            && card.instance_id.is_none()
            && ticket.state.active()
        {
            let replay = ticket.approvals.iter().any(|existing| {
                let mut projection = existing.clone();
                projection.instance_id = None;
                projection == *card
            });
            if replay {
                peer.legacy_card(id, true);
                peer.refresh(&view, now);
            }
        }
        let state = match core::receive(&self.store, device, &frame, now).await {
            Ok(state) => state,
            Err(core::Error::Unavailable) => return Err("无法写入 PM 账本。".into()),
            Err(_) => return Ok(()),
        };
        if let Some(WorkMessage::ApprovalRequest(card)) = &message {
            if card.instance_id.is_none() {
                peer.legacy_card(id, false);
            }
            peer.refresh(&state, now_ms());
        } else if let Some(message) = message
            && let Some(saved) = state.ticket(id)
        {
            peer.after_commit(saved, message, now_ms());
        }
        Ok(())
    }

    async fn command(&self, request: Option<core::Request>) -> Result<Value, u16> {
        let mut devices = self.devices().await?;
        let mut proposal = None;
        if let Some(cmd) = &request {
            let desk = self.store.load().await.map_err(|_| 503u16)?;
            if let Some(payload) = desk.planning_request(cmd, &devices) {
                let response = self.user.pm_infer(&payload).await.map_err(|_| 502u16)?;
                proposal = Some(core::Proposal {
                    revision: desk.revision,
                    advice: core::Advice::parse(&response).map_err(|_| 502u16)?,
                });
                // The executor may have gone offline or lost a permission
                // while the hosted model was producing its answer.
                devices = self.devices().await?;
            }
        }
        self.apply_command(request, proposal, &devices).await
    }

    async fn devices(&self) -> Result<Vec<Device>, u16> {
        let devices = self.user.devices().await.map_err(|_| 503u16)?;
        let mut devices: Vec<Device> =
            serde_json::from_value(devices["devices"].clone()).map_err(|_| 503u16)?;
        devices.retain(|d| d.id != self.user.device_id);
        Ok(devices)
    }

    async fn apply_command(
        &self,
        request: Option<core::Request>,
        proposal: Option<core::Proposal>,
        devices: &[Device],
    ) -> Result<Value, u16> {
        let sender = self.gate.lock().await;
        let (state, jobs) = if let Some(mut cmd) = request {
            if let core::Action::Review {
                actor,
                actor_kind,
                actor_device,
                ..
            } = &mut cmd.action
            {
                *actor = Some(self.user.account_id.clone());
                *actor_kind = Some("device".into());
                *actor_device = Some(self.user.device_id.clone());
            }
            let review_accept = matches!(
                &cmd.action,
                core::Action::Review {
                    decision: core::ReviewDecision::Accept,
                    ..
                }
            );
            if sender.is_none() && !review_accept {
                return Err(503);
            }
            if let core::Action::Decide { task_id, .. } = &cmd.action {
                let desk = self.store.load().await.map_err(|_| 503u16)?;
                let target = desk
                    .ticket(task_id)
                    .and_then(|t| t.device.as_deref())
                    .ok_or(409u16)?;
                if (!desk.duplicate(&cmd.id)
                    && !sender.as_ref().is_some_and(|peer| peer.ready(task_id)))
                    || !devices.iter().any(|d| d.id == target && d.online)
                {
                    return Err(409);
                }
            }
            core::apply_advised(&self.store, devices, cmd, now_ms(), proposal).await
        } else {
            core::advance(&self.store, now_ms()).await
        }
        .map_err(|err| match err {
            core::Error::Unavailable => 503u16,
            core::Error::Invalid | core::Error::ReworkObjectiveTooLong => 400,
            _ => 409,
        })?;
        deliver(sender.as_ref(), &state, jobs)?;
        Ok(state.snapshot(devices))
    }
}

fn deliver(
    sender: Option<&Connection>,
    state: &core::Desk,
    jobs: Vec<Outbound>,
) -> Result<(), u16> {
    for job in jobs {
        let peer = sender.ok_or(503u16)?;
        peer.sender
            .try_send(peer.outbound(state, job)?)
            .map_err(|_| 503u16)?;
    }
    Ok(())
}
