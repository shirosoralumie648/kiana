//! 手机接续：一次性配对、端到端加密帧的转发和有界离线 outbox。
//! 中继只看 JSON 形状、帧大小和序号，不解密，也不落明文。
use super::*;
use crate::phone_pair::{PAIR_VERSION, Pair};
use crate::service::auth::Principal;
use kiana_json::stringify_native;
use std::cell::RefCell;
use std::rc::Rc;

const PAIR_PREFIX: &str = "phone/pair/";
const TOKEN_PREFIX: &str = "phone/token/";
const OUT_PREFIX: &str = "phone/out/";
const CMD_PREFIX: &str = "phone/cmd/";
const DEDUP_PREFIX: &str = "phone/dedup/";
const PAIR_ALGORITHM: &str = "x25519-chacha20poly1305-v2";
const PAIR_UPDATE: Fault = Fault(410, "phone_pair_update");
const PAIR_TTL_MAX_S: u64 = 120;
const SESSION_TTL_MS: u64 = 8 * 3600 * 1000;
/// 中继一帧的字节上限。48 KiB 密文的 JSON 帧约 66 KiB，装不进 64 KiB，
/// 所以放宽到 96 KiB（Rust 的 `phone_remote::relay::FRAME_MAX` 同步）。
const FRAME_MAX: usize = 96 * 1024;
/// 48 KiB 密文 base64url 后的长度（ceil(49152 * 4 / 3)）。
const CIPHERTEXT_B64_MAX: usize = 65_536;
const OUT_LIMIT: usize = 200;
const OUT_BYTES: usize = 256 * 1024;
const DEDUP_LIMIT: usize = 512;

#[derive(Serialize, Deserialize)]
struct Seen {
    client_id: String,
    seq: u64,
}

#[derive(Serialize, Deserialize)]
pub(super) struct PhoneSocket {
    pub pair: String,
    pub role: String,
    pub expires: u64,
}

pub(super) fn socket(ws: &WebSocket) -> Option<PhoneSocket> {
    ws.deserialize_attachment::<PhoneSocket>().ok().flatten()
}

pub(super) fn active(ws: &WebSocket) -> bool {
    socket(ws).is_some_and(|s| s.expires > now() && ws.as_ref().ready_state() == 1)
}

fn b64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

/// 严格 base64url：不带 `=` 填充，尾部未用位必须为 0。
fn b64(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 == 1 {
        return false;
    }
    let Some(last) = bytes.last().copied().and_then(b64_value) else {
        return false;
    };
    if !bytes.iter().all(|byte| b64_value(*byte).is_some()) {
        return false;
    }
    match bytes.len() % 4 {
        2 => last & 0x0f == 0,
        3 => last & 0x03 == 0,
        _ => true,
    }
}

fn pub_key(value: &str) -> bool {
    value.len() == 43 && b64(value)
}

fn envelope_ok(value: &serde_json::Value, frame_seq: u64) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    if obj.len() != 5 || obj.get("algorithm").and_then(|v| v.as_str()) != Some(PAIR_ALGORITHM) {
        return false;
    }
    let (Some(eph), Some(nonce), Some(ct)) = (
        obj.get("ephemeral_pub_b64").and_then(|v| v.as_str()),
        obj.get("nonce_b64").and_then(|v| v.as_str()),
        obj.get("ciphertext_b64").and_then(|v| v.as_str()),
    ) else {
        return false;
    };
    pub_key(eph)
        && b64(nonce)
        && nonce.len() == 16
        && b64(ct)
        && (22..=CIPHERTEXT_B64_MAX).contains(&ct.len())
        && obj.get("aad_seq").and_then(|v| v.as_u64()) == Some(frame_seq)
}

fn warn_failed(what: &str, result: worker::Result<()>) {
    if let Err(error) = result {
        worker::console_warn!("phone {what} failed: {error}");
    }
}

// Subrequest headers are immutable. Keep an upgraded socket untouched, but
// give error responses writable headers for the public security policy.
fn socket_response(response: Response) -> Api {
    if response.status_code() == 101 {
        return Ok(response);
    }
    let headers = worker::Headers::new();
    headers.set("Content-Type", "application/json; charset=utf-8")?;
    Ok(response.with_headers(headers))
}

pub(crate) async fn public(req: &mut Request, env: &Env, user: &Principal, origin: &str) -> Api {
    let path = req.path();
    let method = req.method();
    if method == Method::Get && path.starts_with("/api/phone/relay/") {
        user.device_id.as_deref().ok_or(DENIED)?;
        if req.url()?.query().is_some()
            || req.headers().has("Origin")?
            || !req
                .headers()
                .get("Upgrade")?
                .is_some_and(|s| s.eq_ignore_ascii_case("websocket"))
        {
            return Err(DENIED);
        }
        return socket_response(internal(env, user, &path[4..], None).await?);
    }
    if method == Method::Get && path.starts_with("/api/phone/watch/") {
        user.browser()?;
        if !is_same_origin(req, origin)?
            || req.url()?.query().is_some()
            || !req
                .headers()
                .get("Upgrade")?
                .is_some_and(|s| s.eq_ignore_ascii_case("websocket"))
        {
            return Err(DENIED);
        }
        let sid =
            crate::domain::digest(&cookie(req, crate::service::auth::COOKIE)?.ok_or(UNAUTHORIZED)?);
        return socket_response(internal(env, user, &path[4..], Some(sid)).await?);
    }
    let response = match (method, path.as_str()) {
        (Method::Post, "/api/phone/pair/start") => {
            user.device_id.as_deref().ok_or(DENIED)?;
            if req.headers().has("Origin")? {
                return Err(DENIED);
            }
            let value = body::<serde_json::Value>(req, 4096).await?;
            internal(env, user, &path[4..], Some(stringify_native(&value))).await
        }
        (Method::Post, "/api/phone/pair/claim") => {
            user.browser()?;
            let value = body::<serde_json::Value>(req, 4096).await?;
            internal(env, user, &path[4..], Some(stringify_native(&value))).await
        }
        (Method::Post, "/api/phone/pair/revoke") => {
            if user.device_id.is_some() {
                if req.headers().has("Origin")? {
                    return Err(DENIED);
                }
            } else {
                user.browser()?;
                if !is_same_origin(req, origin)? {
                    return Err(DENIED);
                }
            }
            let value = body::<serde_json::Value>(req, 1024).await?;
            internal(env, user, &path[4..], Some(stringify_native(&value))).await
        }
        (Method::Post, "/api/phone/send") => {
            user.browser()?;
            let db = env.d1("DB")?;
            crate::service::db::rate(&db, &format!("phone_send/{}", user.account_id), 120).await?;
            let value = body::<serde_json::Value>(req, FRAME_MAX + 4096).await?;
            internal(env, user, &path[4..], Some(stringify_native(&value))).await
        }
        _ => Err(NOT_FOUND),
    }?;
    let headers = worker::Headers::new();
    headers.set("Content-Type", "application/json; charset=utf-8")?;
    Ok(response.with_headers(headers))
}

impl Account {
    fn phone_key(id: &str) -> String {
        format!("{PAIR_PREFIX}{id}")
    }

    async fn phone_pair(&self, id: &str) -> worker::Result<Option<Pair>> {
        self.state.storage().get::<Pair>(&Self::phone_key(id)).await
    }

    async fn phone_outbox(&self, prefix: &str) -> worker::Result<Vec<(u64, String, String)>> {
        let storage = self.state.storage();
        let entries = storage
            .list_with_options(worker::ListOptions::new().prefix(prefix))
            .await?;
        let mut out = Vec::new();
        for key in entries
            .keys()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_string())
        {
            let Some(text) = storage.get::<String>(&key).await? else {
                continue;
            };
            if let Some(seq) = key.rsplit('/').next().and_then(|s| s.parse::<u64>().ok()) {
                out.push((seq, key, text));
            }
        }
        out.sort_by_key(|entry| entry.0);
        Ok(out)
    }

    async fn phone_trim(&self, prefix: &str) -> worker::Result<()> {
        let items = self.phone_outbox(prefix).await?;
        let mut total: usize = items.iter().map(|entry| entry.2.len()).sum();
        let mut over = items.len().saturating_sub(OUT_LIMIT);
        for (_, key, text) in &items {
            if over == 0 && total <= OUT_BYTES {
                break;
            }
            self.state.storage().delete(key).await?;
            total = total.saturating_sub(text.len());
            over = over.saturating_sub(1);
        }
        Ok(())
    }

    async fn phone_clear(&self, id: &str) -> worker::Result<()> {
        let storage = self.state.storage();
        for prefix in [format!("{OUT_PREFIX}{id}/"), format!("{CMD_PREFIX}{id}/")] {
            let entries = storage
                .list_with_options(worker::ListOptions::new().prefix(&prefix))
                .await?;
            for key in entries
                .keys()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_string())
            {
                storage.delete(&key).await?;
            }
        }
        storage.delete(&format!("{DEDUP_PREFIX}{id}")).await?;
        Ok(())
    }

    async fn phone_ack(&self, prefix: &str, seq: u64) -> worker::Result<()> {
        for (entry_seq, key, _) in self.phone_outbox(prefix).await? {
            if entry_seq <= seq {
                self.state.storage().delete(&key).await?;
            }
        }
        Ok(())
    }

    fn phone_send_to(&self, tag: &str, text: &str) -> bool {
        let mut online = false;
        for ws in self.state.get_websockets_with_tag(tag) {
            if active(&ws) && ws.send_with_str(text).is_ok() {
                online = true;
            }
        }
        online
    }

    pub(super) fn phone_desktop_gone(&self, id: &str) {
        self.phone_send_to(&format!("phone-watch:{id}"), "{\"t\":\"offline\"}");
    }

    async fn phone_revoke(&self, id: &str) -> worker::Result<()> {
        let storage = self.state.storage();
        if let Some(pair) = self.phone_pair(id).await? {
            storage
                .delete(&format!("{TOKEN_PREFIX}{}", pair.token_hash))
                .await?;
        }
        self.phone_clear(id).await?;
        storage.delete(&Self::phone_key(id)).await?;
        let msg = "{\"t\":\"revoked\"}";
        for tag in [format!("phone-watch:{id}"), format!("phone-desktop:{id}")] {
            for ws in self.state.get_websockets_with_tag(&tag) {
                warn_failed("revoke notice", ws.send_with_str(msg));
                warn_failed("revoke close", ws.close(Some(4003), Some("revoked")));
            }
        }
        Ok(())
    }

    pub(super) async fn phone_sweep(&self) -> worker::Result<bool> {
        let storage = self.state.storage();
        let entries = storage
            .list_with_options(worker::ListOptions::new().prefix(PAIR_PREFIX))
            .await?;
        let mut alive = false;
        for key in entries
            .keys()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_string())
        {
            let Some(pair) = storage.get::<Pair>(&key).await? else {
                continue;
            };
            let id = key.strip_prefix(PAIR_PREFIX).unwrap_or("");
            let expired = pair.revoked
                || pair.expires_at <= now()
                || (!pair.claimed && pair.claim_by <= now());
            if expired {
                self.phone_clear(id).await?;
                for tag in [format!("phone-watch:{id}"), format!("phone-desktop:{id}")] {
                    for ws in self.state.get_websockets_with_tag(&tag) {
                        warn_failed("expire close", ws.close(Some(4003), Some("expired")));
                    }
                }
                storage.delete(&key).await?;
                storage
                    .delete(&format!("{TOKEN_PREFIX}{}", pair.token_hash))
                    .await?;
            } else {
                alive = true;
            }
        }
        Ok(alive)
    }

    pub(super) async fn phone_route(&self, req: Request, account: &str, expires: u64) -> Api {
        let path = req.path();
        match (req.method(), path.as_str()) {
            (Method::Post, "/phone/pair/start") => {
                self.phone_pair_start(req, account, expires).await
            }
            (Method::Post, "/phone/pair/claim") => self.phone_pair_claim(req, account).await,
            (Method::Post, "/phone/pair/revoke") => self.phone_pair_revoke(req, account).await,
            (Method::Post, "/phone/send") => self.phone_send(req, account).await,
            (Method::Get, path) if path.starts_with("/phone/relay/") => {
                let id = &path["/phone/relay/".len()..];
                self.phone_relay(req, account, id).await
            }
            (Method::Get, path) if path.starts_with("/phone/watch/") => {
                let id = &path["/phone/watch/".len()..];
                self.phone_watch(req, account, id).await
            }
            _ => Err(NOT_FOUND),
        }
    }

    async fn phone_pair_start(&self, mut req: Request, account: &str, _expires: u64) -> Api {
        let device = req
            .headers()
            .get("X-Kiana-Device")?
            .filter(|id| valid_id(id))
            .ok_or(DENIED)?;
        let value = body::<serde_json::Value>(&mut req, 4096).await?;
        if value.get("version").and_then(|v| v.as_u64()) != Some(PAIR_VERSION) {
            return Err(PAIR_UPDATE);
        }
        let desktop_pub = value
            .get("desktop_pub_b64")
            .and_then(|v| v.as_str())
            .ok_or(INVALID)?;
        if !pub_key(desktop_pub) {
            return Err(INVALID);
        }
        let ttl_s = value
            .get("ttl_s")
            .and_then(|v| v.as_u64())
            .unwrap_or(PAIR_TTL_MAX_S)
            .clamp(1, PAIR_TTL_MAX_S);
        let token = crate::domain::nonce();
        let id = crate::domain::nonce();
        let created_at = now();
        let claim_by = created_at + ttl_s * 1000;
        let pair = Pair {
            account: account.to_string(),
            device,
            token_hash: digest(&token),
            desktop_pub: desktop_pub.to_string(),
            created_at,
            claim_by,
            expires_at: claim_by,
            version: PAIR_VERSION,
            claimed: false,
            phone_pub: None,
            revoked: false,
            last_seq: 0,
            last_event_seq: 0,
        };
        let storage = self.state.storage();
        storage.put(&Self::phone_key(&id), &pair).await?;
        storage
            .put(&format!("{TOKEN_PREFIX}{}", pair.token_hash), &id)
            .await?;
        self.schedule().await?;
        json(
            json!({"pair_id": id, "token": token, "expires_at": claim_by, "version": PAIR_VERSION}),
        )
    }

    async fn phone_pair_claim(&self, mut req: Request, account: &str) -> Api {
        let value = body::<serde_json::Value>(&mut req, 4096).await?;
        if value.get("version").and_then(|v| v.as_u64()) != Some(PAIR_VERSION) {
            return Err(PAIR_UPDATE);
        }
        let token = value.get("token").and_then(|v| v.as_str()).ok_or(INVALID)?;
        let phone_pub = value
            .get("phone_pub_b64")
            .and_then(|v| v.as_str())
            .ok_or(INVALID)?;
        if !pub_key(phone_pub) {
            return Err(INVALID);
        }
        let storage = self.state.storage();
        let id = storage
            .get::<String>(&format!("{TOKEN_PREFIX}{}", digest(token)))
            .await?
            .ok_or(Fault(410, "phone_pair_expired"))?;
        let pair_key = Self::phone_key(&id);
        let account = account.to_string();
        let phone_pub_owned = phone_pub.to_string();
        let at = now();
        let outcome = Rc::new(RefCell::new(None::<Api<(String, u64)>>));
        let slot = outcome.clone();
        storage
            .transaction(move |txn| async move {
                let Some(mut pair) = txn.get::<Pair>(&pair_key).await.ok() else {
                    *slot.borrow_mut() = Some(Err(Fault(410, "phone_pair_expired")));
                    return Ok(());
                };
                if pair.account != account || pair.revoked || pair.claim_by <= at {
                    *slot.borrow_mut() = Some(Err(Fault(410, "phone_pair_expired")));
                    return Ok(());
                }
                if !pair.is_current() {
                    *slot.borrow_mut() = Some(Err(PAIR_UPDATE));
                    return Ok(());
                }
                if pair.claimed {
                    *slot.borrow_mut() = Some(Err(Fault(410, "phone_pair_used")));
                    return Ok(());
                }
                pair.claimed = true;
                pair.phone_pub = Some(phone_pub_owned);
                pair.expires_at = at + SESSION_TTL_MS;
                let desktop_pub = pair.desktop_pub.clone();
                let expires_at = pair.expires_at;
                txn.put(&pair_key, &pair).await?;
                *slot.borrow_mut() = Some(Ok((desktop_pub, expires_at)));
                Ok(())
            })
            .await?;
        let (desktop_pub, expires_at) = match outcome.borrow_mut().take() {
            Some(Ok(value)) => value,
            Some(Err(fault)) => return Err(fault),
            None => return Err(Fault(500, "phone_claim_unknown")),
        };
        let msg = stringify_native(&json!({
            "t": "claimed",
            "pair_id": id,
            "phone_pub_b64": phone_pub,
            "expires_at": expires_at,
        }));
        self.phone_send_to(&format!("phone-desktop:{id}"), &msg);
        if let Err(error) = self.schedule().await {
            worker::console_warn!("phone claim schedule failed: {error}");
        }
        json(json!({
            "pair_id": id,
            "desktop_pub": desktop_pub,
            "expires_at": expires_at,
            "version": PAIR_VERSION,
        }))
    }

    async fn phone_pair_revoke(&self, mut req: Request, account: &str) -> Api {
        let value = body::<serde_json::Value>(&mut req, 1024).await?;
        let id = value
            .get("pair_id")
            .and_then(|v| v.as_str())
            .ok_or(INVALID)?;
        if id.len() != 43 || !b64(id) {
            return Err(INVALID);
        }
        let device = req.headers().get("X-Kiana-Device")?;
        if let Some(pair) = self.phone_pair(id).await? {
            if pair.account != account {
                return Err(DENIED);
            }
            if let Some(device) = &device
                && device != &pair.device
            {
                return Err(DENIED);
            }
        }
        self.phone_revoke(id).await?;
        Ok(Response::empty()?.with_status(204))
    }

    async fn phone_relay(&self, req: Request, account: &str, id: &str) -> Api {
        let pair = self.phone_pair(id).await?.ok_or(NOT_FOUND)?;
        if pair.account != account || pair.revoked || pair.expires_at <= now() {
            return Err(DENIED);
        }
        let device = req.headers().get("X-Kiana-Device")?.ok_or(DENIED)?;
        if device != pair.device {
            return Err(DENIED);
        }
        if !pair.is_current() {
            return Err(PAIR_UPDATE);
        }
        if !pair.claimed {
            return Err(Fault(409, "phone_pair_pending"));
        }
        let tag = format!("phone-desktop:{id}");
        for ws in self.state.get_websockets_with_tag(&tag) {
            warn_failed("relay replace", ws.close(Some(4001), Some("replaced")));
        }
        let pair_ws = WebSocketPair::new()?;
        self.state
            .accept_websocket_with_tags(&pair_ws.server, &[tag.as_str()]);
        pair_ws.server.serialize_attachment(&PhoneSocket {
            pair: id.to_string(),
            role: "desktop".to_string(),
            expires: pair.expires_at,
        })?;
        self.schedule().await?;
        if let Some(phone_pub) = &pair.phone_pub {
            warn_failed(
                "relay claimed",
                pair_ws.server.send_with_str(stringify_native(&json!({
                    "t": "claimed",
                    "pair_id": id,
                    "phone_pub_b64": phone_pub,
                    "expires_at": pair.expires_at,
                }))),
            );
        }
        for (_, _, text) in self.phone_outbox(&format!("{CMD_PREFIX}{id}/")).await? {
            warn_failed("relay replay", pair_ws.server.send_with_str(&text));
        }
        Ok(Response::from_websocket(pair_ws.client)?)
    }

    async fn phone_watch(&self, req: Request, account: &str, id: &str) -> Api {
        let sid = req.headers().get("X-Kiana-Watch")?.ok_or(DENIED)?;
        let db = self.env.d1("DB")?;
        let ok: Option<serde_json::Value> = crate::service::db::one(
            &db,
            "SELECT 1 AS active FROM browser_sessions WHERE account_id=? AND digest=? AND expires_at>?",
            &[
                account.into(),
                sid.as_str().into(),
                crate::service::db::ms(now()),
            ],
        )
        .await?;
        if ok.is_none() {
            return Err(UNAUTHORIZED);
        }
        let pair = self.phone_pair(id).await?.ok_or(NOT_FOUND)?;
        if pair.account != account || pair.revoked || !pair.claimed || pair.expires_at <= now() {
            return Err(DENIED);
        }
        if !pair.is_current() {
            return Err(PAIR_UPDATE);
        }
        let tag = format!("phone-watch:{id}");
        let pair_ws = WebSocketPair::new()?;
        self.state
            .accept_websocket_with_tags(&pair_ws.server, &[tag.as_str()]);
        pair_ws.server.serialize_attachment(&PhoneSocket {
            pair: id.to_string(),
            role: "watch".to_string(),
            expires: pair.expires_at,
        })?;
        self.schedule().await?;
        for (_, _, text) in self.phone_outbox(&format!("{OUT_PREFIX}{id}/")).await? {
            warn_failed("watch outbox", pair_ws.server.send_with_str(&text));
        }
        if !self
            .state
            .get_websockets_with_tag(&format!("phone-desktop:{id}"))
            .iter()
            .any(active)
        {
            warn_failed(
                "watch offline",
                pair_ws.server.send_with_str("{\"t\":\"offline\"}"),
            );
        }
        Ok(Response::from_websocket(pair_ws.client)?)
    }

    async fn phone_send(&self, mut req: Request, account: &str) -> Api {
        let value = body::<serde_json::Value>(&mut req, FRAME_MAX + 4096).await?;
        let id = value
            .get("pair_id")
            .and_then(|v| v.as_str())
            .ok_or(INVALID)?;
        if id.len() != 43 || !b64(id) {
            return Err(INVALID);
        }
        let client_id = value
            .get("client_id")
            .and_then(|v| v.as_str())
            .ok_or(INVALID)?;
        if client_id.is_empty() || client_id.len() > 64 {
            return Err(INVALID);
        }
        let seq = value.get("seq").and_then(|v| v.as_u64()).ok_or(INVALID)?;
        if seq == 0 {
            return Err(INVALID);
        }
        let kind = value.get("kind").and_then(|v| v.as_str()).unwrap_or("send");
        if kind.is_empty() || kind.len() > 32 {
            return Err(INVALID);
        }
        let envelope = value.get("envelope").ok_or(INVALID)?;
        if !envelope_ok(envelope, seq) {
            return Err(INVALID);
        }
        let text = stringify_native(&json!({
            "t": "cmd",
            "pair_id": id,
            "seq": seq,
            "client_id": client_id,
            "kind": kind,
            "envelope": envelope,
        }));
        if text.len() > FRAME_MAX {
            return Err(INVALID);
        }
        let pair_key = Self::phone_key(id);
        let dkey = format!("{DEDUP_PREFIX}{id}");
        let out_key = format!("{CMD_PREFIX}{id}/{seq:020}");
        let account = account.to_string();
        let client_id = client_id.to_string();
        let stored = text.clone();
        let outcome = Rc::new(RefCell::new(None::<Api<(u64, bool)>>));
        let slot = outcome.clone();
        self.state
            .storage()
            .transaction(move |txn| async move {
                let Some(mut pair) = txn.get::<Pair>(&pair_key).await.ok() else {
                    *slot.borrow_mut() = Some(Err(NOT_FOUND));
                    return Ok(());
                };
                if pair.account != account
                    || pair.revoked
                    || !pair.claimed
                    || pair.expires_at <= now()
                {
                    *slot.borrow_mut() = Some(Err(DENIED));
                    return Ok(());
                }
                if !pair.is_current() {
                    *slot.borrow_mut() = Some(Err(PAIR_UPDATE));
                    return Ok(());
                }
                let mut seen = txn.get::<Vec<Seen>>(&dkey).await.ok().unwrap_or_default();
                if let Some(entry) = seen.iter().find(|entry| entry.client_id == client_id) {
                    *slot.borrow_mut() = Some(Ok((entry.seq, true)));
                    return Ok(());
                }
                if seq <= pair.last_seq {
                    *slot.borrow_mut() = Some(Err(Fault(409, "phone_seq")));
                    return Ok(());
                }
                pair.last_seq = seq;
                txn.put(&pair_key, &pair).await?;
                seen.push(Seen { client_id, seq });
                if seen.len() > DEDUP_LIMIT {
                    let drop = seen.len() - DEDUP_LIMIT;
                    seen.drain(0..drop);
                }
                txn.put(&dkey, &seen).await?;
                txn.put(&out_key, &stored).await?;
                *slot.borrow_mut() = Some(Ok((seq, false)));
                Ok(())
            })
            .await?;
        let (out_seq, duplicate) = match outcome.borrow_mut().take() {
            Some(Ok(value)) => value,
            Some(Err(fault)) => return Err(fault),
            None => return Err(Fault(500, "phone_send_unknown")),
        };
        if duplicate {
            return json(json!({"ok": true, "duplicate": true, "seq": out_seq}));
        }
        if let Err(error) = self.phone_trim(&format!("{CMD_PREFIX}{id}/")).await {
            worker::console_warn!("phone send trim failed: {error}");
        }
        let online = self.phone_send_to(&format!("phone-desktop:{id}"), &text);
        json(json!({"ok": true, "offline": !online, "seq": out_seq}))
    }

    pub(super) async fn phone_message(&self, ws: &WebSocket, text: &str) -> Api<()> {
        let me = socket(ws).ok_or(UNAUTHORIZED)?;
        if me.expires <= now() {
            return Err(DENIED);
        }
        if text.len() > FRAME_MAX {
            return Err(INVALID);
        }
        let value: serde_json::Value = kiana_json::parse(text).map_err(|_| INVALID)?;
        let id = me.pair.as_str();
        let pair = self.phone_pair(id).await?.ok_or(DENIED)?;
        if pair.revoked || !pair.claimed || pair.expires_at <= now() {
            return Err(DENIED);
        }
        if !pair.is_current() {
            self.phone_revoke(id).await?;
            return Err(PAIR_UPDATE);
        }
        match (me.role.as_str(), value.get("t").and_then(|v| v.as_str())) {
            ("desktop", Some("event")) => {
                if value.get("pair_id").and_then(|v| v.as_str()) != Some(id) {
                    return Err(INVALID);
                }
                let seq = value.get("seq").and_then(|v| v.as_u64()).ok_or(INVALID)?;
                if seq == 0 {
                    return Err(INVALID);
                }
                let kind = value.get("kind").and_then(|v| v.as_str()).ok_or(INVALID)?;
                if kind.is_empty() || kind.len() > 32 {
                    return Err(INVALID);
                }
                let envelope = value.get("envelope").ok_or(INVALID)?;
                if !envelope_ok(envelope, seq) {
                    return Err(INVALID);
                }
                let frame = stringify_native(&json!({
                    "t": "event",
                    "pair_id": id,
                    "seq": seq,
                    "kind": kind,
                    "envelope": envelope,
                }));
                if frame.len() > FRAME_MAX {
                    return Err(INVALID);
                }
                let pair_key = Self::phone_key(id);
                let out_key = format!("{OUT_PREFIX}{id}/{seq:020}");
                let stored = frame.clone();
                let outcome: Rc<RefCell<Option<Api<()>>>> = Rc::new(RefCell::new(None));
                let slot = outcome.clone();
                self.state
                    .storage()
                    .transaction(move |txn| async move {
                        let Some(mut pair) = txn.get::<Pair>(&pair_key).await.ok() else {
                            *slot.borrow_mut() = Some(Err(DENIED));
                            return Ok(());
                        };
                        if pair.revoked || !pair.claimed || pair.expires_at <= now() {
                            *slot.borrow_mut() = Some(Err(DENIED));
                            return Ok(());
                        }
                        if seq <= pair.last_event_seq {
                            *slot.borrow_mut() = Some(Err(Fault(409, "phone_event_seq")));
                            return Ok(());
                        }
                        pair.last_event_seq = seq;
                        txn.put(&pair_key, &pair).await?;
                        txn.put(&out_key, &stored).await?;
                        *slot.borrow_mut() = Some(Ok(()));
                        Ok(())
                    })
                    .await?;
                match outcome.borrow_mut().take() {
                    Some(Ok(())) => {}
                    Some(Err(fault)) => return Err(fault),
                    None => return Err(Fault(500, "phone_event_unknown")),
                }
                if let Err(error) = self.phone_trim(&format!("{OUT_PREFIX}{id}/")).await {
                    worker::console_warn!("phone event trim failed: {error}");
                }
                self.phone_send_to(&format!("phone-watch:{id}"), &frame);
                Ok(())
            }
            ("desktop", Some("ack")) => {
                let seq = value.get("seq").and_then(|v| v.as_u64()).ok_or(INVALID)?;
                self.phone_ack(&format!("{CMD_PREFIX}{id}/"), seq).await?;
                Ok(())
            }
            ("watch", Some("ack")) => {
                let seq = value.get("seq").and_then(|v| v.as_u64()).ok_or(INVALID)?;
                self.phone_ack(&format!("{OUT_PREFIX}{id}/"), seq).await?;
                Ok(())
            }
            ("watch", Some("resume")) => {
                let after = value.get("after_seq").and_then(|v| v.as_u64()).unwrap_or(0);
                for (seq, _, text) in self.phone_outbox(&format!("{OUT_PREFIX}{id}/")).await? {
                    if seq > after {
                        warn_failed("watch resume", ws.send_with_str(&text));
                    }
                }
                Ok(())
            }
            ("watch", Some("resync")) => {
                let after = value.get("after_seq").and_then(|v| v.as_u64()).unwrap_or(0);
                let frame = stringify_native(&json!({"t": "resync", "after_seq": after}));
                let online = self.phone_send_to(&format!("phone-desktop:{id}"), &frame);
                if !online {
                    warn_failed(
                        "watch resync offline",
                        ws.send_with_str("{\"t\":\"offline\"}"),
                    );
                }
                Ok(())
            }
            (_, Some("ping")) => {
                warn_failed("pong", ws.send_with_str("{\"t\":\"pong\"}"));
                Ok(())
            }
            _ => Err(INVALID),
        }
    }
}
