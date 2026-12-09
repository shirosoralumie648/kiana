//! Reads bounded RPC request bodies and distinguishes complete requests from disconnects.

use std::time::Duration;

use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::{Response, StatusCode};
use kiana_session_core::work_protocol::{errors::ErrorCode, framing::MAX_LINE_BYTES};
use tokio_util::sync::CancellationToken;

use super::{ServerBody, control::rpc_error};

pub(super) async fn read_rpc_body(
    body: Incoming,
    cancel: &CancellationToken,
    timeout: Duration,
) -> Result<Vec<u8>, Box<Response<ServerBody>>> {
    match tokio::time::timeout(timeout, read_complete_body(body, cancel)).await {
        Ok(result) => result,
        Err(_) => Err(Box::new(closing_error(
            StatusCode::REQUEST_TIMEOUT,
            ErrorCode::Invalid,
        ))),
    }
}

fn closing_error(status: StatusCode, code: ErrorCode) -> Response<ServerBody> {
    let mut response = rpc_error(status, code);
    response.headers_mut().insert(
        hyper::header::CONNECTION,
        hyper::header::HeaderValue::from_static("close"),
    );
    response
}

async fn read_complete_body(
    mut body: Incoming,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, Box<Response<ServerBody>>> {
    let mut bytes = Vec::new();
    let mut received = 0usize;
    loop {
        let frame = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Box::new(rpc_error(StatusCode::BAD_REQUEST, ErrorCode::Invalid))),
            frame = body.frame() => frame,
        };
        let Some(frame) = frame else { break };
        let frame = frame
            .map_err(|_| Box::new(rpc_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidParams)))?;
        if let Ok(data) = frame.into_data() {
            received = received.saturating_add(data.len());
            if received <= MAX_LINE_BYTES {
                bytes.extend_from_slice(&data);
            } else if received > MAX_LINE_BYTES * 2 {
                return Err(Box::new(closing_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    ErrorCode::LineTooLong,
                )));
            }
            // A slightly oversized body may finish draining to preserve HTTP/1 reuse.
        }
    }
    if received > MAX_LINE_BYTES {
        Err(Box::new(rpc_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::LineTooLong,
        )))
    } else {
        Ok(bytes)
    }
}
