//! `/phone` 的后台 bridge：配对、重连和加解密中继帧。

use super::{PAIR_TTL_S, RECONNECT_MAX_MS, RECONNECT_MS};
use crate::phone_remote::gate::{CommandGate, ReplayBuffer};
use crate::phone_remote::wire::PhoneCommand;
use crate::phone_remote::{PhoneError, e2ee, pairing, relay, wire};
use futures::stream::SplitSink;
use futures::{SinkExt, StreamExt};
use kiana_config::cloud::DeviceSession;
use serde_json::json;
use std::time::Duration;
use tokio::sync::mpsc::{Receiver, Sender, channel};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

/// 云端 claim 后把会话有效期设成 8 小时（`cloud/src/service/relay/phone.rs` 的 SESSION_TTL_MS）。
const SESSION_TTL_MS: u64 = 8 * 3600 * 1000;
/// UI → bridge：一次完整快照最多切 64 片，留出两轮快照的余量。
const TO_BRIDGE_CAPACITY: usize = 256;
/// bridge → UI：命令和事件不能丢，排队满了 bridge 会等 UI 来取。
const TO_UI_CAPACITY: usize = 256;

pub(super) enum ToBridge {
    Send { kind: String, payload: String },
    Stop,
}

pub(super) enum BridgeEvent {
    Paired {
        qr: Zeroizing<Vec<String>>,
        pair_id: String,
        expires_at: u64,
    },
    Claimed,
    Resync,
    Command {
        client_id: String,
        command: PhoneCommand,
    },
    Closed(String),
}

pub(super) fn spawn_bridge(
    device: DeviceSession,
) -> (
    Sender<ToBridge>,
    Receiver<BridgeEvent>,
    CancellationToken,
    JoinHandle<Result<(), String>>,
) {
    let (to_bridge, from_ui) = channel(TO_BRIDGE_CAPACITY);
    let (to_ui, from_bridge) = channel(TO_UI_CAPACITY);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::task::spawn_local(async move {
        let result = bridge(device, &to_ui, from_ui, &token).await;
        if let Err(error) = &result {
            if to_ui
                .send(BridgeEvent::Closed(error.clone()))
                .await
                .is_err()
            {
                kiana_core::tracing::warn!("phone bridge: UI 通道已关闭，无法报告错误：{error}");
            }
        }
        result
    });
    (to_bridge, from_bridge, cancel, task)
}

fn now_ms() -> u64 {
    kiana_config::cloud::now_ms()
}

async fn sleep_or_cancel(cancel: &CancellationToken, ms: u64) -> bool {
    tokio::select! {
        _ = cancel.cancelled() => true,
        _ = tokio::time::sleep(Duration::from_millis(ms)) => false,
    }
}

async fn sleep_until_expires(expires: u64) {
    tokio::time::sleep(Duration::from_millis(expires.saturating_sub(now_ms()))).await;
}

async fn revoke_pair(device: &DeviceSession, pair_id: &str) -> Result<(), String> {
    pairing::revoke(device, pair_id)
        .await
        .map_err(|error| format!("撤销手机连接失败：{error}"))
}

type Sink = SplitSink<relay::RelaySocket, Message>;

struct Link {
    pairing: e2ee::PairingKey,
    secret: e2ee::SecretKey,
    public: e2ee::PublicKey,
    pair_id: String,
    seq: u64,
    gate: CommandGate<e2ee::Envelope>,
    replay: ReplayBuffer,
    phone_pub: Option<e2ee::PublicKey>,
    claimed: bool,
    session_expires: Option<u64>,
}

impl Link {
    fn new(
        pairing: e2ee::PairingKey,
        secret: e2ee::SecretKey,
        public: e2ee::PublicKey,
        pair_id: String,
    ) -> Self {
        Self {
            pairing,
            secret,
            public,
            pair_id,
            seq: 0,
            gate: CommandGate::new(),
            replay: ReplayBuffer::new(),
            phone_pub: None,
            claimed: false,
            session_expires: None,
        }
    }

    async fn send_event(
        &mut self,
        sink: &mut Sink,
        kind: &str,
        payload: &str,
    ) -> Result<(), String> {
        let Some(peer) = &self.phone_pub else {
            return Ok(());
        };
        let next = self.seq + 1;
        let envelope = e2ee::seal(
            &self.pairing,
            peer,
            e2ee::Direction::DesktopToPhone,
            &self.pair_id,
            next,
            payload.as_bytes(),
        )
        .map_err(|error| format!("加密手机事件失败：{error}"))?;
        let frame = wire::event_frame(&self.pair_id, next, kind, &envelope);
        sink.send(Message::Text(frame.clone().into()))
            .await
            .map_err(|_| "手机中继连接已断开。".to_string())?;
        self.seq = next;
        self.replay.push(next, frame);
        Ok(())
    }

    async fn ack(&self, sink: &mut Sink, seq: u64) -> Result<(), String> {
        sink.send(Message::Text(wire::ack_frame(seq).into()))
            .await
            .map(|_| ())
            .map_err(|_| "手机中继连接已断开。".to_string())
    }

    async fn dispatch_cmd(
        &self,
        seq: u64,
        client_id: &str,
        envelope: &e2ee::Envelope,
        to_ui: &Sender<BridgeEvent>,
    ) -> Result<bool, PhoneError> {
        let plain = e2ee::open(
            &self.secret,
            &self.public,
            &self.pairing,
            e2ee::Direction::PhoneToDesktop,
            &self.pair_id,
            seq,
            envelope,
        )?;
        let Some(command) = wire::parse_command(&plain) else {
            return Ok(false);
        };
        if to_ui
            .send(BridgeEvent::Command {
                client_id: client_id.to_string(),
                command,
            })
            .await
            .is_err()
        {
            kiana_core::tracing::warn!("phone bridge: UI 通道已关闭，无法送出手机指令");
        }
        Ok(true)
    }

    async fn process_cmd(
        &mut self,
        seq: u64,
        client_id: &str,
        kind: &str,
        envelope: &e2ee::Envelope,
        sink: &mut Sink,
        to_ui: &Sender<BridgeEvent>,
    ) -> Result<(), String> {
        match self.dispatch_cmd(seq, client_id, envelope, to_ui).await {
            Ok(true) => {}
            Ok(false) => {
                let payload = kiana_json::stringify_native(&json!({
                    "type": "unsupported",
                    "client_id": client_id,
                    "kind": kind,
                    "message": "电脑端不支持这项操作。",
                }));
                self.send_event(sink, "unsupported", &payload).await?;
            }
            Err(error) => {
                let payload = kiana_json::stringify_native(&json!({
                    "type": "error",
                    "client_id": client_id,
                    "message": format!("无法解密这条指令：{error}"),
                }));
                self.send_event(sink, "error", &payload).await?;
            }
        }
        Ok(())
    }

    async fn on_text(
        &mut self,
        text: &str,
        sink: &mut Sink,
        to_ui: &Sender<BridgeEvent>,
    ) -> Result<bool, String> {
        match wire::parse(text) {
            wire::Incoming::Claimed {
                phone_pub_b64,
                expires_at,
            } => {
                let Some(bytes) =
                    e2ee::b64url_decode(&phone_pub_b64).filter(|bytes| bytes.len() == 32)
                else {
                    return Err("手机公钥无效，请重新输入 /phone。".into());
                };
                let mut array = [0u8; 32];
                array.copy_from_slice(&bytes);
                self.phone_pub = Some(e2ee::PublicKey::from_bytes(array));
                self.claimed = true;
                if let Some(expires_at) = expires_at {
                    self.session_expires = Some(expires_at);
                } else if self.session_expires.is_none() {
                    self.session_expires = Some(now_ms() + SESSION_TTL_MS);
                }
                if to_ui.send(BridgeEvent::Claimed).await.is_err() {
                    kiana_core::tracing::warn!("phone bridge: UI 通道已关闭，无法通知已连接");
                }
            }
            wire::Incoming::Cmd {
                seq: cmd_seq,
                client_id,
                kind,
                envelope,
            } => {
                if self.phone_pub.is_none() {
                    // 还没 claim，没有密钥可解：不 ack，让 cloud 的 outbox 留着。
                    return Ok(true);
                }
                let accepted = self.gate.accept(cmd_seq, &client_id, &kind, envelope);
                for (seq, client_id, kind, envelope) in accepted.ready {
                    self.process_cmd(seq, &client_id, &kind, &envelope, sink, to_ui)
                        .await?;
                }
                if let Some(seq) = accepted.ack {
                    self.ack(sink, seq).await?;
                }
            }
            wire::Incoming::Revoked => return Err("手机已断开。".into()),
            wire::Incoming::Resync { after_seq } => {
                for frame in self.replay.after(after_seq) {
                    sink.send(Message::Text(frame.into()))
                        .await
                        .map_err(|_| "手机中继连接已断开。".to_string())?;
                }
                if to_ui.send(BridgeEvent::Resync).await.is_err() {
                    kiana_core::tracing::warn!("phone bridge: UI 通道已关闭，无法通知重新同步");
                }
            }
            _ => {}
        }
        Ok(true)
    }
}

async fn bridge(
    device: DeviceSession,
    to_ui: &Sender<BridgeEvent>,
    mut from_ui: Receiver<ToBridge>,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let pairing_key = e2ee::PairingKey::generate().map_err(|error| error.to_string())?;
    let (secret, public) = e2ee::generate().map_err(|error| error.to_string())?;
    let start = pairing::start(&device, &e2ee::b64url_encode(public.as_bytes()), PAIR_TTL_S)
        .await
        .map_err(|error| error.to_string())?;
    let pair_id = start.pair_id;
    let qr = pairing::render_qr(&device.origin, &start.token, &pairing_key);
    drop(start.token);
    let qr = match qr {
        Ok(qr) => qr,
        Err(error) => {
            revoke_pair(&device, &pair_id).await?;
            return Err(error.to_string());
        }
    };
    let expires_at = start.expires_at;
    if to_ui
        .send(BridgeEvent::Paired {
            qr,
            pair_id: pair_id.clone(),
            expires_at,
        })
        .await
        .is_err()
    {
        kiana_core::tracing::warn!("phone bridge: UI 通道已关闭，无法显示二维码");
    }
    let link = Link::new(pairing_key, secret, public, pair_id.clone());
    let result = bridge_loop(&device, to_ui, &mut from_ui, cancel, expires_at, link).await;
    // 不管怎么退出（取消、Revoked、发送失败、过期），都在云端撤销这次配对。
    let revoked = revoke_pair(&device, &pair_id).await;
    match (result, revoked) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(error)) => Err(error),
        (Err(error), _) => Err(error),
    }
}

async fn bridge_loop(
    device: &DeviceSession,
    to_ui: &Sender<BridgeEvent>,
    from_ui: &mut Receiver<ToBridge>,
    cancel: &CancellationToken,
    claim_deadline: u64,
    mut link: Link,
) -> Result<(), String> {
    let mut backoff = RECONNECT_MS;
    loop {
        if cancel.is_cancelled() {
            return Ok(());
        }
        if !link.claimed && now_ms() >= claim_deadline {
            return Err("二维码已过期，请重新输入 /phone。".into());
        }
        if link
            .session_expires
            .is_some_and(|expires| now_ms() >= expires)
        {
            return Err("手机连接已过期，请重新输入 /phone。".into());
        }
        let socket = match relay::connect(device, &link.pair_id, cancel).await {
            Ok(socket) => socket,
            Err(PhoneError::RelayRejected { status })
                if matches!(status, 401 | 403 | 404 | 410) =>
            {
                return Err("手机配对已失效，请重新输入 /phone。".into());
            }
            Err(_) => {
                if !link.claimed && now_ms() >= claim_deadline {
                    return Err("二维码已过期，请重新输入 /phone。".into());
                }
                if sleep_or_cancel(cancel, backoff).await {
                    return Ok(());
                }
                backoff = (backoff * 2).min(RECONNECT_MAX_MS);
                continue;
            }
        };
        backoff = RECONNECT_MS;
        let (mut sink, mut stream) = socket.split();
        loop {
            let deadline = link.session_expires.unwrap_or(claim_deadline);
            tokio::select! {
                _ = cancel.cancelled() => return Ok(()),
                _ = sleep_until_expires(deadline) => {
                    return Err(if link.claimed {
                        "手机连接已过期，请重新输入 /phone。"
                    } else {
                        "二维码已过期，请重新输入 /phone。"
                    }.into());
                }
                incoming = stream.next() => {
                    match incoming {
                        Some(Ok(Message::Text(text))) => {
                            if !link.on_text(text.as_str(), &mut sink, to_ui).await? {
                                break;
                            }
                        }
                        Some(Ok(Message::Close(frame))) => {
                            if frame.is_some_and(|frame| u16::from(frame.code) == 4003) {
                                return Err("手机连接已过期，请重新输入 /phone。".into());
                            }
                            break;
                        }
                        None => break,
                        Some(Err(_)) => break,
                        _ => {}
                    }
                }
                message = from_ui.recv() => {
                    match message {
                        None => return Ok(()),
                        Some(ToBridge::Stop) => return Ok(()),
                        Some(ToBridge::Send { kind, payload }) => {
                            if let Err(error) = link.send_event(&mut sink, &kind, &payload).await {
                                let note = kiana_json::stringify_native(&json!({
                                    "type": "error",
                                    "message": error,
                                }));
                                if link.send_event(&mut sink, "error", &note).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone_remote::wire::PhoneApproval;

    #[tokio::test]
    async fn paired_commands_require_matching_pairing() {
        let (secret, public) = e2ee::generate().unwrap();
        let pairing = e2ee::PairingKey::for_test([6; 32]);
        let other_pairing = e2ee::PairingKey::for_test([7; 32]);
        let link = Link::new(pairing, secret, public, "pair-1".into());
        let (to_ui, mut events) = channel(2);
        let commands = [
            (
                r#"{"type":"send","text":"你好"}"#,
                PhoneCommand::Send("你好".into()),
            ),
            (
                r#"{"type":"approve","approval_id":"a1","decision":"allow_once"}"#,
                PhoneCommand::Approve {
                    approval_id: "a1".into(),
                    choice: PhoneApproval::Once,
                },
            ),
        ];

        for (index, (payload, expected)) in commands.into_iter().enumerate() {
            let seq = index as u64 + 1;
            let send = |key| {
                e2ee::seal(
                    key,
                    &public,
                    e2ee::Direction::PhoneToDesktop,
                    "pair-1",
                    seq,
                    payload.as_bytes(),
                )
                .unwrap()
            };

            assert!(
                link.dispatch_cmd(seq, "client", &send(&other_pairing), &to_ui)
                    .await
                    .is_err()
            );
            assert!(matches!(
                events.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
            ));

            assert!(
                link.dispatch_cmd(seq, "client", &send(&link.pairing), &to_ui)
                    .await
                    .unwrap()
            );
            let BridgeEvent::Command { client_id, command } = events.try_recv().unwrap() else {
                panic!("应收到手机指令");
            };
            assert_eq!(client_id, "client");
            assert_eq!(command, expected);
        }
    }
}
