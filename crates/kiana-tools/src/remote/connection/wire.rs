use std::sync::Weak;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::ChildStdout;

use super::client::Inner;
use super::session::{Session, now_ms};
use super::*;

pub(super) const REQUEST: u8 = 1;
pub(super) const RESULT: u8 = 2;
pub(super) const ERROR: u8 = 3;
pub(super) const EVENT: u8 = 4;
pub(super) const CANCEL: u8 = 5;
pub(super) const PING: u8 = 6;

pub(super) const MAX_FRAME: usize = 16 * 1024 * 1024;
const NOISE_LIMIT: usize = 1024 * 1024;
pub(super) const STDOUT_DRAIN_GRACE: Duration = Duration::from_millis(50);

pub(super) fn frame(kind: u8, id: u32, json: Json, payload: &[u8]) -> Result<Vec<u8>, RemoteError> {
    let body = encode_json(json);
    let length = 9usize
        .saturating_add(body.len())
        .saturating_add(payload.len());
    if length > MAX_FRAME {
        return Err(local_error("EINVAL", "kiana-env frame exceeds 16 MiB"));
    }
    let mut bytes = Vec::with_capacity(4 + length);
    bytes.extend_from_slice(&(length as u32).to_be_bytes());
    bytes.push(kind);
    bytes.extend_from_slice(&id.to_be_bytes());
    bytes.extend_from_slice(&(body.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&body);
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

fn encode_json(json: Json) -> Vec<u8> {
    // The daemon uses u64 file handles. Keep JS formatting for normal protocol values while
    // preserving handles that cannot be represented exactly by a JavaScript number.
    const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
    let native_handle = json
        .get("handle")
        .and_then(Value::as_u64)
        .is_some_and(|handle| handle > MAX_SAFE_INTEGER);
    let json = Value::Object(json);
    if native_handle {
        kiana_json::stringify_native(&json)
    } else {
        kiana_json::stringify(&json)
    }
    .into_bytes()
}

pub(super) fn request_frame(
    op: &str,
    mut json: Json,
    payload: Option<Vec<u8>>,
) -> Result<Vec<u8>, RemoteError> {
    json.insert("op".to_owned(), Value::String(op.to_owned()));
    frame(REQUEST, 0, json, payload.as_deref().unwrap_or_default())
}

pub(super) fn close_body(handle: u64) -> Json {
    let mut body = Json::new();
    body.insert("handle".to_owned(), Value::from(handle));
    body
}

struct ReadGuard {
    inner: Weak<Inner>,
    session: Arc<Session>,
}

impl ReadGuard {
    fn stop(&self, error: RemoteError) {
        if let Some(inner) = self.inner.upgrade() {
            inner.teardown(&self.session, error);
        } else {
            self.session.stop(error);
        }
    }
}

impl Drop for ReadGuard {
    fn drop(&mut self) {
        self.stop(lost());
    }
}

pub(super) async fn read_stdout(
    inner: Weak<Inner>,
    session: Arc<Session>,
    mut stdout: ChildStdout,
    token: String,
    log: Option<LogCallback>,
) {
    let guard = ReadGuard { inner, session };
    let session = &guard.session;
    let marker = format!("KIANA-ENV {token}\n").into_bytes();
    let mut buffer = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut synced = false;
    loop {
        let read = tokio::select! {
            biased;
            () = session.stopped.cancelled() => return,
            read = stdout.read(&mut chunk) => read,
        };
        match read {
            Ok(0) | Err(_) => {
                // Keep the exit-code diagnostic during startup if the process is already exiting.
                if !session.hello_received.load(Ordering::Acquire) {
                    let _ =
                        tokio::time::timeout(STDOUT_DRAIN_GRACE, session.reaped.cancelled()).await;
                }
                return;
            }
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
        session.last_seen.store(now_ms(), Ordering::Relaxed);
        if !synced {
            synced = sync_marker(&mut buffer, &marker, log.as_ref());
            if !synced {
                continue;
            }
        }
        while session.is_live() {
            match decode(&mut buffer) {
                Ok(Some((kind, id, json, payload))) => {
                    session
                        .dispatch(&guard.inner, kind, id, json, payload)
                        .await;
                }
                Ok(None) => break,
                Err(error) => {
                    guard.stop(error);
                    return;
                }
            }
        }
    }
}

fn sync_marker(buffer: &mut Vec<u8>, marker: &[u8], log: Option<&LogCallback>) -> bool {
    if let Some(index) = find_subslice(buffer, marker) {
        if let Some(log) = log {
            let noise = crate::remote::decode_utf8_lossy(&buffer[..index]);
            let noise = kiana_json::js_trim(&noise);
            if !noise.is_empty() {
                log(noise);
            }
        }
        buffer.drain(..index + marker.len());
        true
    } else {
        if buffer.len() > NOISE_LIMIT {
            buffer.drain(..buffer.len() - marker.len());
        }
        false
    }
}

pub(super) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

type Incoming = (u8, u32, Json, Vec<u8>);

fn decode(buffer: &mut Vec<u8>) -> Result<Option<Incoming>, RemoteError> {
    let corrupt = || RemoteError::lost("Corrupt frame from kiana-env");
    let Some(header) = buffer.first_chunk::<4>() else {
        return Ok(None);
    };
    let length = u32::from_be_bytes(*header) as usize;
    if !(9..=MAX_FRAME).contains(&length) {
        return Err(corrupt());
    }
    let Some(body) = buffer.get(4..4 + length) else {
        return Ok(None);
    };
    let kind = body[0];
    let id = u32::from_be_bytes([body[1], body[2], body[3], body[4]]);
    let json_length = u32::from_be_bytes([body[5], body[6], body[7], body[8]]) as usize;
    if json_length > length - 9 {
        return Err(corrupt());
    }
    let json = match std::str::from_utf8(&body[9..9 + json_length])
        .ok()
        .and_then(|text| kiana_json::parse_native(text).ok())
    {
        Some(Value::Object(json)) => json,
        _ => return Err(corrupt()),
    };
    let payload = body[9 + json_length..].to_vec();
    buffer.drain(..4 + length);
    Ok(Some((kind, id, json, payload)))
}
