//! Reads legacy RPC inputs and writes response and event records.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

use kiana_session_core::work_protocol::{
    SCHEMA_VERSION,
    errors::ErrorCode,
    framing::{MAX_LINE_BYTES, encode_frame},
};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio_util::sync::CancellationToken;

use crate::jsonl::JsonlLineReader;
use crate::rpc_mode::approval::response_id;
use crate::rpc_mode::js_values::command_field;
use crate::rpc_mode::wire::error_response;
use crate::v3_control::dispatcher::{display_frame, error_frame};
use crate::v3_control::legacy_projection::{deprecated_method, extension_ui_reply};
use crate::v3_control::traits::wire_error;

use super::{RpcServer, lock};

impl RpcServer {
    /// 运行 RPC 模式（stdin -> stdout），返回退出码。
    ///
    /// 从进程 stdin 读 JSONL 协议请求，写出 wire 记录，直到 stdin EOF 或关停完成。
    /// 必须在 `LocalSet` 上调用（内部 `spawn_local`）；返回码交给调用方决定进程退出
    /// （生产入口 `bin/kiana-rpc` 用 `std::process::exit`）。
    pub async fn run(self: Arc<Self>) -> i32 {
        self.run_with_input(tokio::io::stdin()).await
    }

    /// 从任意异步 reader 读取 JSONL 并处理（测试 seam；与 [`run`](Self::run) 同一实现）。
    ///
    /// 返回退出码后，仍可能在途的行任务会被取消（见 `run_input_loop` 与
    /// `abort_line_tasks` 的注释）；调用方若复用同一个 [`crate::RawStdout`]，不必担心
    /// 迟到的协议记录。
    #[doc(hidden)]
    pub async fn run_with_input<R: AsyncRead + Unpin>(self: Arc<Self>, input: R) -> i32 {
        self.run_with_input_options(input, CancellationToken::new(), true)
            .await
    }

    /// Serve injected JSONL input and the configured output on a `LocalSet`.
    /// Cancellation shuts down the server without cancelling the caller's token. Pass
    /// `register_signals = false` when the host owns process signal handling.
    pub async fn run_with_input_options<R: AsyncRead + Unpin>(
        self: Arc<Self>,
        input: R,
        cancellation: CancellationToken,
        register_signals: bool,
    ) -> i32 {
        let code = Arc::clone(&self)
            .run_input_loop(input, &cancellation, register_signals)
            .await;
        // TS 的 `process.exit` 直接丢弃在途的 `handleInputLine`：关停完成后取消剩余行任务，
        // 避免它们在 `run_with_input` 返回后继续写 stdout（嵌入式调用方仍持有 io）。
        self.v3_connection.cancellation().cancel();
        if let Some(events) = lock(&self.v3_events).take() {
            events.abort();
        }
        self.abort_line_tasks();
        code
    }

    async fn run_input_loop<R: AsyncRead + Unpin>(
        self: Arc<Self>,
        mut input: R,
        cancellation: &CancellationToken,
        register_signals: bool,
    ) -> i32 {
        // 阶段 1：装配。rebind 必须先于信号注册——TS 的 `runRpcMode` 同序；随后进入
        // 阶段 2 的读循环，每轮 select 三个分支（见循环内的注释）。
        let rebind = tokio::select! {
            biased;
            () = cancellation.cancelled() => false,
            () = self.rebind_session() => true,
        };
        if !rebind {
            self.v3_connection.cancellation().cancel();
            return self.finish_run().await;
        }
        if register_signals {
            self.register_signal_handlers();
        }

        // 阶段 2：读循环。64 KiB 块读 + [`JsonlLineReader`] 切行（跨块行由 reader 缓存）；
        // `biased` select 让关停分支优先于新输入，保证停止读 stdin 后不再派发新命令。
        let mut line_reader = JsonlLineReader::new();
        let mut chunk = vec![0u8; 64 * 1024];
        let mut line_bytes = 0usize;
        'read: loop {
            let read = tokio::select! {
                biased;
                // `shutdown` 在 `dispose()` 之后取消 `input_stop`（TS 的 `detachInput` +
                // `stdin.pause()`）：立即停止读取，等 flush 结束后返回退出码。
                () = self.input_stop.cancelled() => return self.await_shutdown_code().await,
                // 关停完成（含重入强杀）时立刻返回：TS 在 dispose/flush 之后
                // `process.exit()`，**不等待**在途的 `handleInputLine`。
                code = self.await_shutdown_code() => return code,
                () = cancellation.cancelled() => {
                    self.v3_connection.cancellation().cancel();
                    break;
                }
                () = self.v3_connection.cancellation().cancelled() => break,
                read = input.read(&mut chunk) => read,
            };
            match read {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    for segment in chunk[..read].split_inclusive(|byte| *byte == b'\n') {
                        let complete = segment.last() == Some(&b'\n');
                        line_bytes += segment.len() - usize::from(complete);
                        let possible_crlf = segment
                            .len()
                            .checked_sub(1 + usize::from(complete))
                            .and_then(|index| segment.get(index))
                            == Some(&b'\r');
                        if line_bytes
                            > MAX_LINE_BYTES + usize::from(possible_crlf || segment == b"\n")
                        {
                            self.write_v3(&error_frame("", wire_error(ErrorCode::LineTooLong)));
                            break 'read;
                        }
                        for line in line_reader.push_bytes(segment) {
                            self.spawn_line(line);
                        }
                        if complete {
                            line_bytes = 0;
                        }
                    }
                }
            }
        }
        // EOF：TS 的 `onInputEnd` 立即 `void shutdown()`。最后一段完整行（含无 LF 的行）
        // 仍要先进入 `handleInputLine`（spec §2.6.11），但**不等待**它们完成：`dispose()`
        // 会中止在途命令，`process.exit()` 丢弃剩余任务。若关停早已被信号/扩展触发，
        // `finish_run` 会等待它（并可被重入强杀抢占）。
        for line in line_reader.finish() {
            if self.v3_connection.schema() == 0
                && !kiana_json::js_parse::parse(&line).is_ok_and(|frame| frame.get("v").is_some())
                && line_bytes <= MAX_LINE_BYTES
                && !self.v3_connection.cancellation().is_cancelled()
            {
                self.spawn_line(line);
            }
        }
        self.v3_connection.cancellation().cancel();
        self.finish_run().await
    }

    /// 取消所有仍在运行的行任务（`process.exit` 丢弃在途的 `handleInputLine`）。
    fn abort_line_tasks(&self) {
        let tasks: Vec<_> = std::mem::take(&mut *lock(&self.line_tasks));
        for task in tasks {
            task.abort();
        }
    }

    /// `void handleInputLine(line)`：并发处理，不排队。
    ///
    /// JS 调用 async 函数会**同步执行到第一个 `await`**，因此这里先手动 poll 一次再交给
    /// `spawn_local`：`data` 事件到达时命令的同步前缀（解析、`session.abort()` 的调用等）
    /// 立即发生，与 TS 的 `void handleInputLine(line)` 一致。EOF 关停不再等待行任务后，
    /// 这个同步前缀是“最后一行仍被处理”的唯一保证（spec §2.6.11）。
    fn spawn_line(self: &Arc<Self>, line: String) {
        {
            let mut tasks = lock(&self.line_tasks);
            tasks.retain(|task| !task.is_finished());
        }
        let server = Arc::clone(self);
        let mut future = Box::pin(async move {
            server.handle_input_line(&line).await;
        });
        // `Waker::noop`：只是驱动同步前缀；若挂起，交给 `spawn_local` 重新 poll（所有
        // 挂起中的 future 都会在重新 poll 时用运行时 waker 覆盖注册）。
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        if std::future::Future::poll(future.as_mut(), &mut context).is_pending() {
            lock(&self.line_tasks).push(tokio::task::spawn_local(future));
        }
    }

    /// 处理一行 stdin（TS 的 `handleInputLine`）。
    ///
    /// 错误传播（TS 的 try/catch 等价物）：
    /// - JSON 解析失败 -> `command: "parse"` 的错误响应（无 id，TS 的 `catch` 拿不到）；
    /// - 顶层 `null` -> 不写任何记录（TS 是 unhandled rejection）；
    /// - `handle_command` 的 `Err(message)` -> `success:false` 错误响应；
    /// - 命令内部提前返回的响应（`prompt` 的 spawn 分支）自己负责写出。
    ///
    /// 本函数内每次写出后 `wait_for_backpressure()`：响应记录在处理下一行前先落进写链
    /// （`prompt` 的响应在其 spawn 的任务里写出，不在此列）。
    #[doc(hidden)]
    pub async fn handle_input_line(self: &Arc<Self>, line: &str) {
        if line.len() > MAX_LINE_BYTES {
            self.write_v3(&error_frame("", wire_error(ErrorCode::LineTooLong)));
            self.v3_connection.cancellation().cancel();
            return;
        }
        if line.is_empty() && (self.is_v3() || self.awaiting_stdio_auth()) {
            return;
        }
        let parsed = match kiana_json::js_parse::parse(line) {
            Ok(value) => value,
            Err(error) => {
                if self.is_v3() || self.awaiting_stdio_auth() {
                    self.write_v3(&error_frame("", wire_error(ErrorCode::InvalidParams)));
                    self.io.wait_for_backpressure().await;
                    return;
                }
                self.output(&error_response(
                    None,
                    Some(Value::String("parse".to_string())),
                    Some(format!("Failed to parse command: {}", error.message)),
                ));
                self.io.wait_for_backpressure().await;
                return;
            }
        };

        if parsed.get("v").is_some() {
            self.handle_v3(line, &parsed).await;
            return;
        }
        if self.awaiting_stdio_auth() {
            self.write_v3(&error_frame(
                parsed["id"].as_str().unwrap_or_default(),
                wire_error(ErrorCode::TokenInvalid),
            ));
            self.io.wait_for_backpressure().await;
            return;
        }
        if self.v3_connection.schema() >= SCHEMA_VERSION
            && parsed["type"] != "extension_ui_response"
        {
            if !line.is_empty() {
                let error = parsed["type"]
                    .as_str()
                    .and_then(deprecated_method)
                    .unwrap_or_else(|| wire_error(ErrorCode::UnsupportedSchema));
                self.write_v3(&error_frame(
                    parsed["id"].as_str().unwrap_or_default(),
                    error,
                ));
                self.io.wait_for_backpressure().await;
            }
            return;
        }
        self.handle_legacy(parsed).await;
    }

    async fn handle_legacy(self: &Arc<Self>, parsed: Value) {
        // 顶层 null：TS 里 `command.id` 抛 TypeError，catch 块再次访问又抛，
        // 最终是 unhandled rejection —— 不写任何记录。
        if parsed.is_null() {
            return;
        }

        // extension_ui_response：只按 type/id 查 pending map，原样 resolve，不写记录。
        if parsed["type"] == "extension_ui_response" {
            if let Some((id, reply)) = extension_ui_reply(&parsed) {
                if !deliver_question(&self.question_enabled, &self.question_pending, id, reply)
                    && let Some(sender) = lock(&self.pending).remove(id)
                {
                    let _ = sender.send(reply.clone());
                }
            }
            return;
        }

        let id = response_id(&parsed);
        let command = command_field(&parsed, "type").cloned();
        if let Some(method) = command.as_ref().and_then(Value::as_str)
            && let Some(error) = deprecated_method(method)
        {
            let replaced_by = error
                .data
                .as_deref()
                .and_then(|data| data["replaced_by"].as_str())
                .unwrap_or_default();
            self.output(&error_response(
                id,
                command,
                Some(format!("{} (replaced_by: {replaced_by})", error.code)),
            ));
            self.io.wait_for_backpressure().await;
            return;
        }
        // Ok(Some)：立即响应；Ok(None)：`prompt` 已在 spawn 的任务里自行响应；
        // Err：catch 等价物，转成错误响应。非对象命令没有 `id`/`type` 字段，
        // 由 `handle_command` 的 `Unknown command` 分支统一兜住。
        match self.handle_command(&parsed).await {
            Ok(Some(response)) => {
                match response.raw_line.as_deref() {
                    Some(line) => {
                        self.write_legacy(|io| io.write_raw(line));
                    }
                    None => self.output(&response),
                }
                self.io.wait_for_backpressure().await;
                self.check_shutdown_requested().await;
            }
            Ok(None) => {
                self.check_shutdown_requested().await;
            }
            Err(message) => {
                self.output(&error_response(id, command, Some(message)));
                self.io.wait_for_backpressure().await;
            }
        }
    }

    fn write_v3(&self, frame: &Value) {
        let line = encode_frame(frame).or_else(|code| {
            encode_frame(&error_frame(
                frame["id"].as_str().unwrap_or_default(),
                wire_error(code),
            ))
        });
        if let Ok(line) = line {
            let _guard = lock(&self.protocol_output);
            self.io.write_raw(&line);
        }
    }

    async fn handle_v3(self: &Arc<Self>, line: &str, parsed: &Value) {
        let cancel = self.v3_connection.cancellation().child_token();
        let method = parsed["method"].as_str().unwrap_or_default();
        let limit = self.v3_connection.limits().max_line_bytes;
        if line.len() > limit {
            self.write_v3(&error_frame(
                parsed["id"].as_str().unwrap_or_default(),
                wire_error(ErrorCode::LineTooLong),
            ));
            self.v3_connection.cancellation().cancel();
            return;
        }
        let response = self
            .v3
            .dispatch_line(&self.v3_connection, line.as_bytes(), &cancel)
            .await;
        if method == "hello" && self.is_v3() && response.get("result").is_some() {
            *lock(&self.question_enabled) = false;
            lock(&self.question_pending).clear();
            lock(&self.pending).clear();
        }
        self.write_v3(&response);
        if let Some(snapshot) = self.v3_connection.take_initial_snapshot() {
            self.write_v3(&display_frame(serde_json::json!(snapshot)));
        }
        if response.get("result").is_some() && matches!(method, "hello" | "sessions.subscribe") {
            self.start_v3_events();
        }
        self.io.wait_for_backpressure().await;
        if self.v3_connection.should_close() {
            self.v3_connection.cancellation().cancel();
        } else if method == "shutdown" && response.get("result").is_some() {
            self.shutdown_requested.store(true, Ordering::SeqCst);
            self.check_shutdown_requested().await;
        }
    }

    fn start_v3_events(self: &Arc<Self>) {
        let Some(subscription) = self.v3_connection.subscription() else {
            return;
        };
        if let Some(previous) = lock(&self.v3_events).take() {
            previous.abort();
        }
        let server = Arc::clone(self);
        let cancel = self.v3_connection.cancellation().child_token();
        let task = tokio::task::spawn_local(async move {
            let interval =
                std::time::Duration::from_millis(server.v3_connection.limits().heartbeat_ms);
            let mut heartbeat =
                tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
            heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let event = tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    event = subscription.recv(&cancel) => match event {
                        Some(event) => serde_json::json!(*event),
                        None => break,
                    },
                    _ = heartbeat.tick() => {
                        let _ = server.v3.tick(&cancel).await;
                        serde_json::json!(server.v3.heartbeat())
                    },
                };
                server.write_v3(&display_frame(event));
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    () = server.io.wait_for_backpressure() => {}
                }
            }
        });
        *lock(&self.v3_events) = Some(task);
    }
}

/// Serialize ordinary question replies with capability revocation and session rebind.
fn deliver_question(
    enabled: &Mutex<bool>,
    pending: &Mutex<HashMap<String, oneshot::Sender<Value>>>,
    id: &str,
    reply: &Value,
) -> bool {
    let enabled = lock(enabled);
    if !*enabled {
        return false;
    }
    if let Some(sender) = lock(pending).remove(id) {
        if sender.send(reply.clone()).is_err() {
            kiana_core::tracing::debug!("question reply arrived after its receiver closed");
        }
        true
    } else {
        false
    }
}

#[cfg(test)]
mod question_race_tests {
    use super::*;
    use std::sync::Barrier;

    #[test]
    fn revocation_holds_the_same_lock_as_reply_delivery() {
        let enabled = Arc::new(Mutex::new(true));
        let (sender, mut receiver) = oneshot::channel();
        let pending = Arc::new(Mutex::new(HashMap::from([("q".to_string(), sender)])));
        let mut guard = lock(&enabled);
        let ready = Arc::new(Barrier::new(2));
        let thread = std::thread::spawn({
            let enabled = Arc::clone(&enabled);
            let pending = Arc::clone(&pending);
            let ready = Arc::clone(&ready);
            move || {
                ready.wait();
                deliver_question(&enabled, &pending, "q", &Value::Bool(true))
            }
        });
        ready.wait();
        *guard = false;
        lock(&pending).clear();
        drop(guard);
        assert!(!thread.join().unwrap());
        assert!(receiver.try_recv().is_err());
    }
}
