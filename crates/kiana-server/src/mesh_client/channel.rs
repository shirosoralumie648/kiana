//! Transport has no authority to run work. A fresh sender for each socket
//! prevents stale queued frames crossing a reconnect or account change.
use super::MeshClientError;
use super::{
    MeshReconnectPolicy, MeshRelayEndpoint, MeshRelaySocket, decode_mesh_frame, encode_mesh_frame,
};
use futures::{SinkExt, StreamExt};
use kiana_config::cloud::{DeviceSession, now_ms};
use kiana_protocol::mesh_sync::relay::MeshWireFrame as Frame;
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout};
use tokio_tungstenite::tungstenite::Message;

pub enum Event {
    Online(mpsc::Sender<Frame>),
    Offline,
    Received(Box<Frame>),
}

pub async fn drive(session: Arc<DeviceSession>, tx: mpsc::Sender<Event>) {
    let policy = MeshReconnectPolicy::default();
    let mut attempt = 0;
    while !tx.is_closed() && session.expires_at_ms > now_ms() {
        if let Ok(Ok((socket, interval))) = timeout(Duration::from_secs(10), open(&session)).await {
            attempt = 0;
            let _ = serve(socket, interval, &tx, &policy).await;
        }
        if tx.send(Event::Offline).await.is_err() {
            break;
        }
        tokio::time::sleep(policy.reconnect_delay(attempt, now_ms())).await;
        attempt = attempt.saturating_add(1);
    }
}

async fn open(session: &DeviceSession) -> Result<(MeshRelaySocket, Duration), MeshClientError> {
    let endpoint = MeshRelayEndpoint::parse(&session.relay_url(), true)?;
    let mut socket = endpoint.connect(session.access_token()).await?;
    if let Some(Ok(Message::Text(text))) = socket.next().await
        && let Frame::DeviceHello {
            device_id,
            heartbeat_interval_ms,
            expires_at,
        } = decode_mesh_frame(&text)?
        && device_id == session.device_id
        && expires_at > now_ms()
    {
        return Ok((
            socket,
            Duration::from_millis(heartbeat_interval_ms.clamp(1000, 15_000)),
        ));
    }
    Err(MeshClientError::InvalidState)
}

async fn send(socket: &mut MeshRelaySocket, frame: Frame) -> Result<(), ()> {
    let data = encode_mesh_frame(&frame).map_err(|_| ())?;
    timeout(
        Duration::from_secs(5),
        socket.send(Message::Text(data.into())),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())
}

async fn serve(
    mut socket: MeshRelaySocket,
    heartbeat: Duration,
    tx: &mpsc::Sender<Event>,
    policy: &MeshReconnectPolicy,
) -> Result<(), ()> {
    let (sender, mut outgoing) = mpsc::channel(128);
    tx.send(Event::Online(sender)).await.map_err(|_| ())?;
    let mut last = Instant::now();
    let mut clock = tokio::time::interval(heartbeat);
    loop {
        tokio::select! {
            _=clock.tick()=>{
                if policy.heartbeat_timed_out(last.elapsed()){return Err(())}
                send(&mut socket,Frame::Heartbeat).await?;
            }
            outgoing=outgoing.recv()=>{
                let Some(frame)=outgoing else{break};
                send(&mut socket,frame).await?;
            }
            input=socket.next()=>match input {
                Some(Ok(Message::Text(text)))=>{
                    let frame=decode_mesh_frame(&text).map_err(|_|())?;
                    if matches!(frame,Frame::HeartbeatAck{..}) {last=Instant::now();}
                    else {tx.send(Event::Received(Box::new(frame))).await.map_err(|_|())?;}
                }
                Some(Ok(Message::Ping(_)|Message::Pong(_)))=>continue,
                _=>break,
            }
        }
    }
    Ok(())
}
