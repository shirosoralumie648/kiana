//! Framed writes, bounded stderr collection, and stderr callbacks for the child transport.

use std::io;
use std::sync::{Arc, Mutex};

use kiana_protocol::control::{
    ControlCancelRequest, ControlResponseFrame, normalize_request_id_aliases,
};
use kiana_protocol::jsonl::JsonlLineReader;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::permission::PermissionCallbacks;
use crate::tools::ToolCallbacks;
use crate::{
    CancellationToken, ControlRequest, ControlRequestPayload, ProtocolEvent, ResultObject,
    SdkError, StreamEvent,
};

use super::supervisor::{StdoutFailure, StdoutResult};
use super::{Outgoing, PIPE_DRAIN_TIMEOUT, Routes, Transport};

pub(crate) async fn write_stdin(
    mut stdin: impl AsyncWrite + Unpin + Send + 'static,
    mut outbound: mpsc::UnboundedReceiver<Outgoing>,
    routes: Arc<Mutex<Routes>>,
    reaped: CancellationToken,
    force_kill: CancellationToken,
) {
    // 写入由单个任务完成，取消调用方的 future 不会在 stdin 留下半条消息。
    let result = tokio::select! {
        _ = reaped.cancelled() => return,
        result = async {
            while let Some(Outgoing { line, written }) = outbound.recv().await {
                stdin.write_all(line.as_bytes()).await?;
                stdin.flush().await?;
                if let Some(written) = written {
                    let _ = written.send(());
                }
            }
            Ok::<_, io::Error>(())
        } => result,
    };
    if let Err(error) = result {
        // 退出导致的 BrokenPipe 由 watcher 报告，以便保留退出码与 stderr。
        if error.kind() == io::ErrorKind::BrokenPipe
            && timeout(PIPE_DRAIN_TIMEOUT, reaped.cancelled())
                .await
                .is_ok()
        {
            return;
        }
        let pending = crate::lock_unpoisoned(&routes).finish(SdkError::Io(error));
        force_kill.cancel();
        if let Some(pending) = pending {
            pending.deliver().await;
        }
    }
}

pub(crate) async fn read_stdout(
    mut stdout: impl AsyncRead + Unpin,
    transport: Transport,
    mut permissions: PermissionCallbacks,
    mut tools: ToolCallbacks,
    stop: CancellationToken,
) -> StdoutResult {
    let mut reader = JsonlLineReader::new();
    let mut chunk = [0; 8192];
    loop {
        let count = tokio::select! {
            _ = stop.cancelled() => break,
            count = stdout.read(&mut chunk) => count.map_err(|error| {
                StdoutFailure::Fatal(SdkError::Io(io::Error::new(
                    error.kind(), format!("reading Kiana stdout: {error}"),
                )))
            })?,
            response = permissions.next_response(), if permissions.has_pending() => {
                if let Some(response) = response {
                    transport.send(response.to_json_line(), None);
                }
                continue;
            }
            response = tools.next_response(), if tools.has_pending() => {
                if let Some(response) = response {
                    transport.send(response.to_json_line(), None);
                }
                continue;
            }
        };
        if count == 0 {
            break;
        }
        for line in reader.push_bytes_checked(&chunk[..count]) {
            let line =
                line.map_err(|error| StdoutFailure::Fatal(SdkError::Protocol(error.to_string())))?;
            handle_line(&line, &transport, &mut permissions, &mut tools)
                .await
                .map_err(StdoutFailure::Fatal)?;
        }
    }
    // 异常退出可以截断最后一行，回收任务需要区分这种情况和完整帧错误。
    for line in reader.finish_checked() {
        let line =
            line.map_err(|error| StdoutFailure::Fatal(SdkError::Protocol(error.to_string())))?;
        handle_line(&line, &transport, &mut permissions, &mut tools)
            .await
            .map_err(StdoutFailure::Tail)?;
    }
    Ok(())
}

async fn handle_line(
    line: &str,
    transport: &Transport,
    permissions: &mut PermissionCallbacks,
    tools: &mut ToolCallbacks,
) -> Result<(), SdkError> {
    if kiana_json::js_trim(line).is_empty() {
        return Ok(());
    }
    let mut value = kiana_json::js_parse::parse(line)
        .map_err(|error| SdkError::Protocol(format!("Invalid JSONL message: {error}")))?;
    if matches!(
        value.get("type").and_then(Value::as_str),
        Some("control_request" | "control_cancel_request" | "control_response")
    ) {
        normalize_request_id_aliases(&mut value);
    }
    let event = match value.get("type").and_then(Value::as_str) {
        Some("session" | "header") => {
            if let Some(id) = value
                .get("id")
                .or_else(|| value.get("session_id"))
                .and_then(Value::as_str)
            {
                transport.record_session_id(id);
            }
            transport.mark_startup_ready();
            ProtocolEvent::Header(value)
        }
        Some("system_init") => {
            if let Ok(StreamEvent::SystemInit {
                initialize,
                metadata,
                ..
            }) = serde_json::from_value::<StreamEvent>(value.clone())
            {
                transport.record_system_init(initialize, metadata);
            }
            transport.mark_startup_ready();
            ProtocolEvent::Event(value)
        }
        Some("result") => {
            let result = ResultObject::from_json_value(&value)?;
            if !result.session_id.is_empty() {
                transport.record_session_id(&result.session_id);
            }
            ProtocolEvent::Result(result)
        }
        Some("control_request") => {
            let request = ControlRequest::from_json_value(&value)?;
            match &request.request {
                ControlRequestPayload::CanUseTool(prompt) => {
                    permissions.start(request.request_id.clone(), prompt.clone());
                }
                ControlRequestPayload::CallHostTool(call) => {
                    tools.start(
                        request.request_id.clone(),
                        Ok(crate::ToolCallRequest {
                            tool_name: call.name.clone(),
                            input: call.input.clone(),
                            tool_use_id: call.tool_use_id.clone(),
                        }),
                    );
                }
                ControlRequestPayload::Unknown { subtype, raw } if subtype == "call_tool" => {
                    tools.start(
                        request.request_id.clone(),
                        crate::ToolCallRequest::from_control_raw(raw),
                    );
                }
                _ => {}
            }
            ProtocolEvent::ControlRequest(request)
        }
        Some("control_cancel_request") => {
            let request = ControlCancelRequest::from_json_value(&value)?;
            permissions.cancel(&request.request_id);
            tools.cancel(&request.request_id);
            return Ok(());
        }
        Some("control_response") => {
            transport
                .respond(ControlResponseFrame::from_json_value(&value)?)
                .await;
            return Ok(());
        }
        Some(_) => ProtocolEvent::Event(value),
        None => return Err(SdkError::Protocol("Missing or invalid message type".into())),
    };
    transport.publish(Ok(event)).await;
    Ok(())
}
