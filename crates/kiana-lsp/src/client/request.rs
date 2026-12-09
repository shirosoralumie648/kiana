//! Tracks pending JSON-RPC requests and decodes typed LSP operation results.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{LspError, LspOperation, LspResponse};

use super::{LspClient, RpcResult, rpc_message};

impl LspClient {
    /// Sends a raw request for an already-open document or a workspace-level operation.
    pub async fn request(
        &self,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
    ) -> RpcResult {
        let timeout = self.inner.config.request_timeout;
        let result = self
            .request_inner(method, params, cancellation, timeout)
            .await;
        if matches!(result, Err(LspError::Timeout { .. })) {
            if self.try_wait().is_ok_and(|status| status.is_some()) {
                let _ = self.wait_for_exit().await;
            }
            let error = self.request_timed_out(method, timeout);
            *crate::lock_unpoisoned(&self.inner.connection.last_request_timeout) =
                Some(error.clone());
            return Err(error);
        }
        result
    }

    /// Opens the file before sending the request. Params are passed through to the server.
    pub async fn request_for_file(
        &self,
        path: &Path,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
    ) -> RpcResult {
        self.open_document(path, cancellation).await?;
        self.request(method, params, cancellation).await
    }

    /// Opens the document, sends its typed operation, and normalizes the server's response.
    pub async fn request_operation(
        &self,
        path: &Path,
        operation: LspOperation,
        params: Value,
        cancellation: &CancellationToken,
    ) -> Result<LspResponse, LspError> {
        let uri = self.open_document(path, cancellation).await?;
        let response = self
            .request(operation.method(), params, cancellation)
            .await?;
        operation.normalize(response, uri.as_str())
    }

    pub(super) fn request_timed_out(&self, method: &str, timeout: Duration) -> LspError {
        LspError::RequestTimedOut {
            command: self.inner.config.command.clone(),
            method: method.to_owned(),
            timeout,
            diagnostics: self.process_diagnostics(),
        }
    }

    pub(super) async fn request_inner(
        &self,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
        timeout: Duration,
    ) -> RpcResult {
        let deadline = Instant::now() + timeout;
        for delay in [500, 1000, 2000].map(Duration::from_millis) {
            let result = self
                .request_once(method, params.clone(), cancellation, deadline, timeout)
                .await;
            if !is_transient(method, &result) || Instant::now() + delay >= deadline {
                return result;
            }
            tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err(LspError::Cancelled),
                () = self.inner.connection.closed.cancelled() => {
                    return Err(self.inner.connection.closed_error());
                }
                () = tokio::time::sleep(delay) => {}
            }
        }
        self.request_once(method, params, cancellation, deadline, timeout)
            .await
    }

    async fn request_once(
        &self,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
        deadline: Instant,
        timeout: Duration,
    ) -> RpcResult {
        if cancellation.is_cancelled() {
            return Err(LspError::Cancelled);
        }
        // JSON numbers are serialized with JS precision. Never reuse or round a request ID.
        let id = self
            .inner
            .connection
            .next_id
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                (id < (1 << 53)).then_some(id + 1)
            })
            .map_err(|_| LspError::Protocol("request IDs exhausted".to_owned()))?;
        let mut message = rpc_message(method, params);
        message["id"] = json!(id);
        let (sender, receiver) = oneshot::channel();
        self.inner
            .connection
            .enqueue(&message, Some((id, sender)))?;
        let _pending = Pending { client: self, id };

        tokio::select! {
            biased;
            result = receiver => result.unwrap_or_else(|_| Err(self.inner.connection.closed_error())),
            () = cancellation.cancelled() => Err(LspError::Cancelled),
            () = tokio::time::sleep_until(deadline) => Err(LspError::timeout(method, timeout)),
        }
    }

    pub(super) fn notify(&self, method: &str, params: Value) -> Result<(), LspError> {
        self.inner
            .connection
            .enqueue(&rpc_message(method, params), None)
    }
}

fn is_transient(method: &str, result: &RpcResult) -> bool {
    if matches!(method, "initialize" | "shutdown") {
        return false;
    }
    match result {
        Err(LspError::Rpc {
            code: -32801 | -32802 | -32002,
            ..
        }) => true,
        Err(LspError::Rpc {
            code: -32803 | -32603 | -32000,
            message,
            ..
        }) => {
            let message = message.to_ascii_lowercase();
            [
                "index not ready",
                "index is not ready",
                "indexing in progress",
                "workspace is loading",
            ]
            .iter()
            .any(|text| message.contains(text))
        }
        _ => false,
    }
}

struct Pending<'a> {
    client: &'a LspClient,
    id: u64,
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let removed = crate::lock_unpoisoned(&self.client.inner.connection.state)
            .pending
            .remove(&self.id);
        if removed.is_some() {
            // The single writer queues the cancel behind the request even when its pipe is busy.
            let _ = self
                .client
                .notify("$/cancelRequest", json!({ "id": self.id }));
        }
    }
}
