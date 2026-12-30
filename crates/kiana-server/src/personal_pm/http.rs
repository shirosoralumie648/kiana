//! Narrow loopback endpoint. Every state read or mutation redeems a
//! request-specific grant from this host's enrolled account.
use super::*;
use http_body_util::{BodyExt, Full};
use hyper::{
    Method, Request, Response,
    body::{Bytes, Incoming},
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;

pub(super) async fn serve(socket: tokio::net::TcpStream, desk: Rc<Desk>) {
    let service = service_fn(move |req| {
        let desk = desk.clone();
        async move {
            let (status, body) = match handle(req, desk).await {
                Ok(view) => (200, view),
                Err(code) => (code, json!({"error":"pm_request_failed"})),
            };
            let response = Response::builder()
                .status(status)
                .header("Cache-Control", "no-store")
                .header("Content-Type", "application/json; charset=utf-8")
                .header("X-Content-Type-Options", "nosniff")
                .body(Full::new(Bytes::from(kiana_json::stringify_native(&body))))
                .expect("static headers");
            Ok::<_, Infallible>(response)
        }
    });
    let conn = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .keep_alive(false)
        .max_headers(32)
        .header_read_timeout(Duration::from_secs(5))
        .max_buf_size(32 * 1024)
        .serve_connection(TokioIo::new(socket), service);
    let _ = tokio::time::timeout(Duration::from_secs(40), conn).await;
}

async fn handle(req: Request<Incoming>, desk: Rc<Desk>) -> Result<Value, u16> {
    if req.uri().query().is_some()
        || req.headers().contains_key("origin")
        || req.headers().contains_key("authorization")
        || req.headers().contains_key("cookie")
    {
        return Err(403);
    }
    if req.method() == Method::GET && req.uri().path() == "/api/pm/identity" {
        return Ok(json!({"deviceId":desk.user.device_id}));
    }
    if req.uri().path() != "/api/pm" {
        return Err(404);
    }
    let mut headers = req.headers().get_all("x-kiana-pm-grant").iter();
    let proof = headers
        .next()
        .and_then(|h| h.to_str().ok())
        .filter(|v| v.len() == 43)
        .ok_or(401u16)?
        .to_owned();
    if headers.next().is_some() {
        return Err(401);
    }
    let method = req.method().clone();
    let history = match req.headers().get("x-kiana-pm-history-version") {
        None => false,
        Some(value) if value == "1" && method == Method::GET => true,
        Some(_) => return Err(400),
    };
    let data = tokio::time::timeout(Duration::from_secs(5), read(req.into_body()))
        .await
        .map_err(|_| 408u16)??;
    let body = match method {
        Method::GET if data.is_empty() => None,
        Method::POST => Some(std::str::from_utf8(&data).map_err(|_| 400u16)?),
        _ => return Err(400),
    };
    desk.user
        .redeem_pm_proof(&proof, body)
        .await
        .map_err(|_| 403u16)?;
    if history {
        let _guard = desk.gate.lock().await;
        return Ok(desk.store.load().await.map_err(|_| 503u16)?.history_view());
    }
    let request = body
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| 400u16)?;
    desk.command(request).await
}

async fn read(mut body: Incoming) -> Result<Vec<u8>, u16> {
    let mut data = Vec::new();
    while let Some(frame) = body.frame().await {
        let buf = frame.map_err(|_| 400u16)?.into_data().map_err(|_| 400u16)?;
        if data.len().saturating_add(buf.len()) > 24 * 1024 {
            return Err(413);
        }
        data.extend_from_slice(&buf);
    }
    Ok(data)
}
