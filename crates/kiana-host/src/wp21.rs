//! Stdio framing, compatibility requests, and response writing for the v3 host protocol.

use std::fs::File;
use std::future::Future;
use std::io::{self, Write};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_config::logging::LogLevel;
use kiana_server::RawStdout;
use kiana_server::rpc_mode::run_rpc_mode_with_io;
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_session_core::work_protocol::envelope::{Frame, Request, ResultResponse};
use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError};
use kiana_session_core::work_protocol::framing::{MAX_LINE_BYTES, encode_frame};
use kiana_session_core::work_protocol::{SCHEMA_VERSION, TRANSPORT_VERSION};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::logging::Diagnostics;

pub(crate) async fn serve(
    runtime: AgentSessionRuntime,
    input: impl AsyncRead + Unpin,
    output: File,
    token: String,
    workspace_trusted: bool,
    cancel: CancellationToken,
    diagnostics: &Arc<Diagnostics>,
) -> io::Result<u8> {
    let output = Arc::new(ProtocolOutput::new(
        output,
        cancel.clone(),
        workspace_trusted,
        Arc::clone(diagnostics),
    )?);
    let (rpc_input, ingress) = tokio::io::duplex(64 * 1024);
    let rpc = run_rpc_mode_with_io(
        runtime,
        rpc_input,
        output.clone(),
        Some(token),
        cancel,
        false,
    );
    tokio::pin!(rpc);
    let result = tokio::select! {
        result = &mut rpc => result,
        result = forward_input(input, ingress, &output) => {
            if let Err(error) = result {
                diagnostics.write_level(LogLevel::Warn, &format!("host input closed: {error}"));
            }
            match tokio::time::timeout(Duration::from_secs(4), rpc).await {
                Ok(code) => code,
                Err(_) => {
                    diagnostics.write_level(LogLevel::Warn, "RPC shutdown timed out");
                    0
                }
            }
        }
    };
    Ok(u8::try_from(result).unwrap_or(1))
}

async fn forward_input(
    input: impl AsyncRead + Unpin,
    mut rpc: DuplexStream,
    output: &ProtocolOutput,
) -> io::Result<()> {
    let mut reader = BufReader::new(input);
    let mut line = Vec::new();
    loop {
        let mut bounded = (&mut reader).take((MAX_LINE_BYTES + 2) as u64);
        if bounded.read_until(b'\n', &mut line).await? == 0 {
            break;
        }
        let bytes = line.strip_suffix(b"\n").unwrap_or(&line);
        if bytes.strip_suffix(b"\r").unwrap_or(bytes).len() > MAX_LINE_BYTES {
            output.write_frame(
                &json!({"v": TRANSPORT_VERSION, "schema_version": SCHEMA_VERSION,
                "kind": "error", "id": "", "error": ProtocolError::new(ErrorCode::LineTooLong)}),
            );
            break;
        }
        // The shared server owns authentication and v3 authorization. Only the
        // authenticated v1 shutdown projection is local to this host.
        let hello = match compatibility_request(bytes) {
            Some((request, _)) if request.method == "hello" => Some(output.track_hello(request.id)),
            Some((request, schema))
                if schema <= u64::from(TRANSPORT_VERSION)
                    && output.legacy.load(Ordering::Acquire)
                    && request.decode_params::<Value>().is_ok() =>
            {
                output.write_frame(&ResultResponse {
                    v: TRANSPORT_VERSION,
                    id: request.id,
                    result: json!({"accepted": true}),
                });
                break;
            }
            _ => None,
        };
        rpc.write_all(&line).await?;
        if let Some(hello) = hello {
            let _ = tokio::time::timeout(Duration::from_secs(1), hello).await;
        }
        line.clear();
    }
    rpc.shutdown().await
}

fn compatibility_request(bytes: &[u8]) -> Option<(Request, u64)> {
    let frame = serde_json::from_slice::<Value>(bytes).ok()?;
    if !matches!(frame["method"].as_str(), Some("hello" | "shutdown")) {
        return None;
    }
    let schema = frame["schema_version"].as_u64().unwrap_or(1);
    match Frame::decode(frame).ok()? {
        Frame::Request(request) if !request.id.is_empty() => Some((request, schema)),
        _ => None,
    }
}

struct ProtocolOutput {
    queue: mpsc::UnboundedSender<WriteRecord>,
    output_budget: Arc<Semaphore>,
    cancel: CancellationToken,
    workspace_trusted: bool,
    diagnostics: Arc<Diagnostics>,
    legacy: AtomicBool,
    pending_hello: Mutex<Option<(String, oneshot::Sender<()>)>>,
}

enum WriteRecord {
    Line(String, OwnedSemaphorePermit),
    Flush(oneshot::Sender<()>),
}

impl ProtocolOutput {
    #[expect(
        clippy::disallowed_methods,
        reason = "输出队列在入队前按字节向 output_budget 信号量申请配额（每条 line.len()+64），超预算直接取消连接，队列字节数有界；有界通道的 try_send 满时无法无损退回已分配的 permit，故保留无界队列"
    )]
    fn new(
        mut pipe: File,
        cancel: CancellationToken,
        workspace_trusted: bool,
        diagnostics: Arc<Diagnostics>,
    ) -> io::Result<Self> {
        let (queue, mut receiver) = mpsc::unbounded_channel();
        let output_cancel = cancel.clone();
        let writer_diagnostics = Arc::clone(&diagnostics);
        std::thread::Builder::new()
            .name("host-protocol".into())
            .spawn(move || {
                while let Some(record) = receiver.blocking_recv() {
                    match record {
                        WriteRecord::Line(line, _permit) => {
                            if pipe.write_all(line.as_bytes()).is_err() {
                                writer_diagnostics
                                    .write_level(LogLevel::Warn, "host output pipe closed");
                                output_cancel.cancel();
                                return;
                            }
                        }
                        WriteRecord::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            })?;
        Ok(Self {
            queue,
            output_budget: Arc::new(Semaphore::new(4 * MAX_LINE_BYTES)),
            cancel,
            workspace_trusted,
            diagnostics,
            legacy: AtomicBool::new(false),
            pending_hello: Mutex::new(None),
        })
    }

    fn enqueue(&self, line: String) {
        // Charge storage and per-record overhead until the writer finishes the line.
        let cost = u32::try_from(line.len().saturating_add(64)).unwrap_or(u32::MAX);
        let Ok(permit) = self.output_budget.clone().try_acquire_many_owned(cost) else {
            self.diagnostics.write_level(
                LogLevel::Warn,
                "host output exceeded its byte budget; closing stalled connection",
            );
            self.cancel.cancel();
            return;
        };
        if self.queue.send(WriteRecord::Line(line, permit)).is_err() {
            self.diagnostics
                .write_level(LogLevel::Warn, "host output queue closed");
            self.cancel.cancel();
        }
    }

    fn write_frame(&self, frame: &impl serde::Serialize) {
        if let Ok(line) = encode_frame(frame) {
            self.enqueue(line);
        }
    }

    fn track_hello(&self, id: String) -> oneshot::Receiver<()> {
        let (done, waiting) = oneshot::channel();
        *self.pending_hello.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, done));
        waiting
    }

    fn project_hello(&self, text: &str) -> Option<(String, oneshot::Sender<()>)> {
        let mut pending = self.pending_hello.lock().unwrap_or_else(|e| e.into_inner());
        let (id, _) = pending.as_ref()?;
        let mut reply = serde_json::from_str::<Value>(text).ok()?;
        if reply["id"].as_str() != Some(id) || reply["v"] != TRANSPORT_VERSION {
            return None;
        }
        let (_, done) = pending.take()?;
        if reply["result"]["protocol"].is_number() && reply["result"]["server"].is_object() {
            self.legacy.store(
                reply["result"]["legacy_projection"] == true,
                Ordering::Release,
            );
            reply["result"]["workspace_trusted"] = Value::Bool(self.workspace_trusted);
        }
        Some((
            encode_frame(&reply).unwrap_or_else(|_| text.to_owned()),
            done,
        ))
    }
}

impl RawStdout for ProtocolOutput {
    fn write_raw(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some((line, done)) = self.project_hello(text) {
            self.enqueue(line);
            let _ = done.send(());
        } else {
            self.enqueue(text.to_owned());
        }
    }

    fn wait_for_backpressure(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.flush()
    }

    fn flush(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let (done, flushed) = oneshot::channel();
            if self.queue.send(WriteRecord::Flush(done)).is_ok()
                && tokio::time::timeout(Duration::from_secs(4), flushed)
                    .await
                    .is_err()
            {
                self.diagnostics
                    .write_level(LogLevel::Warn, "host protocol flush timed out");
                self.cancel.cancel();
            }
        })
    }

    fn take_over(&self) {
        kiana_core::output_guard::take_over_stdout();
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek};

    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn short_output_bursts_are_flushed_in_order() {
        let mut file = tempfile::tempfile().unwrap();
        let cancel = CancellationToken::new();
        let diagnostics = crate::logging::Diagnostics::new(tempfile::tempfile().unwrap(), None);
        let output = ProtocolOutput::new(
            file.try_clone().unwrap(),
            cancel.clone(),
            false,
            diagnostics,
        )
        .unwrap();
        for n in 0..256 {
            output.write_raw(&encode_frame(&json!({"seq":n})).unwrap());
        }
        output.flush().await;
        assert!(!cancel.is_cancelled());
        file.rewind().unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        let seq: Vec<_> = text
            .lines()
            .map(|line| {
                serde_json::from_str::<Value>(line).unwrap()["seq"]
                    .as_u64()
                    .unwrap()
            })
            .collect();
        assert_eq!(seq, (0..256).collect::<Vec<_>>());
    }
}
