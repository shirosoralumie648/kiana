//! Connect directly to an owner-only capability on the current machine.
//! A URL, DNS, HTTP proxy or redirect must never receive the bearer.
use super::*;
use futures::{StreamExt, stream};
use hyper_util::rt::TokioIo;
use kiana_session::personal_home::portfolio::approvals::ApprovalEndpoint;
use tokio::net::TcpStream;

async fn request(
    endpoint: &ApprovalEndpoint,
    decision: Option<(ApprovalDecide, WorkApproval)>,
    verify: Option<&WorkApproval>,
) -> Option<Value> {
    let addr = SocketAddr::from(([127, 0, 0, 1], endpoint.port));
    let stream = TcpStream::connect(addr).await.ok()?;
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .ok()?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let (method, path, bytes) = match decision {
        Some((params, card)) => (
            Method::POST,
            "/rpc",
            kiana_json::stringify_native(&json!({
                "v":TRANSPORT_VERSION,"schema_version":SCHEMA_VERSION,"method":"approval.decide.bound",
                "id":params.approval_id,"params":params,"displayed_card":card,
            }))
            .into_bytes(),
        ),
        None if verify.is_some() => (Method::POST, "/verify", kiana_json::stringify_native(&json!(verify?)).into_bytes()),
        None => (Method::GET, "/events/latest", vec![]),
    };
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", addr.to_string())
        .header("connection", "close")
        .header("authorization", format!("Bearer {}", endpoint.token()))
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(bytes)))
        .ok()?;
    let response = send.send_request(request).await.ok()?;
    if response.status() != StatusCode::OK {
        return None;
    }
    let body = http_body_util::Limited::new(response.into_body(), 256 * 1024)
        .collect()
        .await
        .ok()?;
    serde_json::from_slice(&body.to_bytes()).ok()
}

fn current(card: &WorkApproval, endpoint: &ApprovalEndpoint) -> bool {
    card.expires_at > now_ms()
        && card.ticket_id == endpoint.ticket
        && card.project == endpoint.project
        && card.run_id == endpoint.run_id
        && card.work_id == endpoint.work_id
}

async fn read(endpoint: ApprovalEndpoint) -> Vec<WorkApproval> {
    let Ok(Some(page)) =
        tokio::time::timeout(Duration::from_millis(400), request(&endpoint, None, None)).await
    else {
        return vec![];
    };
    page["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|event| event["type"] == "approval.requested")
        .filter_map(|event| serde_json::from_value::<WorkApproval>(event["data"].clone()).ok())
        .filter(|card| current(card, &endpoint))
        .collect()
}

/// Read only currently pending cards. A crashed or stale child never
/// prevents another project from surfacing a request.
pub async fn pending(inbox: &ApprovalInbox) -> Vec<WorkApproval> {
    let inbox = inbox.clone();
    let endpoints = tokio::task::spawn_blocking(move || inbox.endpoints())
        .await
        .unwrap_or_default();
    let pages = stream::iter(endpoints)
        .map(read)
        .buffer_unordered(8)
        .collect::<Vec<_>>()
        .await;
    let mut cards: Vec<_> = pages.into_iter().flatten().collect();
    cards.sort_by(|a, b| (a.expires_at, &a.request_id).cmp(&(b.expires_at, &b.request_id)));
    cards
}

/// A successful owner query distinguishes a matching live instance from a
/// resolved or replaced one. Missing endpoints and failed queries are unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPresence {
    Pending,
    NotPending,
    Unknown,
}

pub async fn verify_pending(inbox: &ApprovalInbox, card: &WorkApproval) -> ApprovalPresence {
    if card.instance_id.as_deref().is_none_or(str::is_empty) {
        return ApprovalPresence::Unknown;
    }
    if card.expires_at <= now_ms() {
        return ApprovalPresence::NotPending;
    }
    let inbox = inbox.clone();
    let Ok(endpoints) = tokio::task::spawn_blocking(move || inbox.endpoints()).await else {
        return ApprovalPresence::Unknown;
    };
    let Some(endpoint) = endpoints.iter().find(|endpoint| current(card, endpoint)) else {
        return ApprovalPresence::Unknown;
    };
    let Ok(Some(response)) =
        tokio::time::timeout(Duration::from_secs(2), request(endpoint, None, Some(card))).await
    else {
        return ApprovalPresence::Unknown;
    };
    serde_json::from_value(response.get("state").cloned().unwrap_or(Value::Null))
        .unwrap_or(ApprovalPresence::Unknown)
}

/// Respond only to a previously displayed card. A second client racing
/// this decision must refresh when the owner reports a conflict.
pub async fn decide(
    inbox: &ApprovalInbox,
    card: &WorkApproval,
    decision: WorkDecision,
    reason: Option<String>,
) -> Result<(), String> {
    let inbox = inbox.clone();
    let endpoints = tokio::task::spawn_blocking(move || inbox.endpoints())
        .await
        .map_err(|_| UNAVAILABLE)?;
    let endpoint = endpoints.iter().find(|e| current(card, e)).ok_or(STALE)?;
    let params = ApprovalDecide {
        approval_id: card.request_id.clone(),
        decision_seq: 0,
        decision: match decision {
            WorkDecision::Deny => ApprovalDecision::Deny,
            WorkDecision::Once if card.allow_once => ApprovalDecision::AllowOnce,
            WorkDecision::Ticket if card.allow_ticket => ApprovalDecision::AllowAlways,
            _ => return Err("当前请求不允许这项操作。".into()),
        },
        scope: (decision == WorkDecision::Ticket).then(|| ticket_scope(card)),
        reason,
        idempotency_key: None,
    };
    if params
        .reason
        .as_deref()
        .is_some_and(|reason| reason.len() > 512 || sanitize_text(reason, &[]) != reason)
        || (decision != WorkDecision::Deny && params.reason.is_some())
        || (decision == WorkDecision::Deny
            && params
                .reason
                .as_deref()
                .is_none_or(|reason| !valid_deny_reason(reason)))
    {
        return Err("请填写拒绝说明，限 512 字节，请勿填写密钥或控制字符。".into());
    }
    let envelope = json!({
        "v": TRANSPORT_VERSION, "schema_version": SCHEMA_VERSION,
        "method": "approval.decide.bound", "id": params.approval_id,
        "params": params, "displayed_card": card,
    });
    if kiana_json::stringify_native(&envelope).len() > 4096 {
        return Err("审批内容过长，无法通过本机审批服务提交，请回到项目中处理。".into());
    }
    let response = tokio::time::timeout(
        Duration::from_secs(3),
        request(endpoint, Some((params, card.clone())), None),
    )
    .await
    .map_err(|_| UNAVAILABLE)?
    .ok_or(STALE)?;
    if response["id"] != card.request_id || response["result"]["decision_seq"] != 1 {
        return Err(STALE.into());
    }
    Ok(())
}
