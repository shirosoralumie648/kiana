//! Deterministic in-process sessions built from scripted turns and control exchanges.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use kiana_protocol::control::{
    ControlRequest, ControlRequestPayload, ControlResponse, ProtocolCapabilities,
};
use kiana_protocol::jsonl::{JsonlLineReader, serialize_json_line};
use kiana_protocol::permission::PermissionPromptRequest;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use crate::{KianaOptions, KianaSession, ResultObject, SdkError, StreamEvent};

use super::{VirtualIo, connect_virtual, sample_ok_result};

#[derive(Debug, Clone)]
enum MockStep {
    RawFrame(Value),
    PermissionRequest {
        request_id: String,
        prompt: PermissionPromptRequest,
    },
    HostToolCall {
        request_id: String,
        tool_name: String,
        input: Value,
        tool_use_id: Option<String>,
    },
    Stderr(String),
}

/// 编排 [`MockTransport`] 中单轮查询的响应事件、权限/工具回调及终态结果。
#[derive(Debug, Clone)]
pub struct MockTurn {
    steps: Vec<MockStep>,
    result: Option<ResultObject>,
    exit_after: Option<(i32, String)>,
}

impl Default for MockTurn {
    fn default() -> Self {
        Self::new()
    }
}

impl MockTurn {
    /// Creates a scripted turn with no events or terminal result configured yet.
    pub fn new() -> Self {
        Self {
            steps: Vec::new(),
            result: None,
            exit_after: None,
        }
    }

    /// 追加一条原始 JSONL 帧。
    pub fn raw_frame(mut self, frame: Value) -> Self {
        self.steps.push(MockStep::RawFrame(frame));
        self
    }

    /// 追加一条强类型 [`StreamEvent`]。
    pub fn event(self, event: StreamEvent) -> Self {
        let value = serde_json::to_value(event).expect("StreamEvent serializes to JSON");
        self.raw_frame(value)
    }

    /// 追加一条顶层 `text_delta` 增量。
    pub fn text_delta(self, delta: impl Into<String>) -> Self {
        self.raw_frame(json!({"type": "text_delta", "delta": delta.into()}))
    }

    /// 追加一条嵌套在 `message_update.assistantMessageEvent` 中的 `text_delta` 增量。
    pub fn message_text_delta(self, delta: impl Into<String>) -> Self {
        self.raw_frame(json!({
            "type": "message_update",
            "assistantMessageEvent": {
                "type": "text_delta",
                "contentIndex": 0,
                "delta": delta.into()
            }
        }))
    }

    /// 模拟 Kiana 向宿主发起 `can_use_tool` 审批请求，并等待宿主返回 `control_response`。
    pub fn permission_request(
        mut self,
        request_id: impl Into<String>,
        prompt: PermissionPromptRequest,
    ) -> Self {
        self.steps.push(MockStep::PermissionRequest {
            request_id: request_id.into(),
            prompt,
        });
        self
    }

    /// 模拟 Kiana 向宿主发起 `call_host_tool` 自定义工具调用，并等待宿主返回结果。
    pub fn host_tool_call(
        mut self,
        request_id: impl Into<String>,
        tool_name: impl Into<String>,
        input: Value,
        tool_use_id: Option<String>,
    ) -> Self {
        self.steps.push(MockStep::HostToolCall {
            request_id: request_id.into(),
            tool_name: tool_name.into(),
            input,
            tool_use_id,
        });
        self
    }

    /// 模拟本轮写入 `stderr` 的诊断文本。
    pub fn stderr(mut self, text: impl Into<String>) -> Self {
        self.steps.push(MockStep::Stderr(text.into()));
        self
    }

    /// 设置本轮最终返回的 [`ResultObject`]。
    pub fn result(mut self, result: ResultObject) -> Self {
        self.result = Some(result);
        self
    }

    /// 以成功纯文本结果结束本轮。
    pub fn ok_text(self, text: impl Into<String>) -> Self {
        self.result(sample_ok_result("mock-session", text))
    }

    /// 以成功结构化输出结束本轮。
    pub fn ok_structured(self, text: impl Into<String>, structured: Value) -> Self {
        let mut res = sample_ok_result("mock-session", text);
        res.structured_output = Some(structured);
        self.result(res)
    }

    /// 模拟在本轮执行完前述步骤后子进程异常退出。
    pub fn exit_after(mut self, code: i32, stderr: impl Into<String>) -> Self {
        self.exit_after = Some((code, stderr.into()));
        self
    }
}

/// 内存级可编排测试替身，无需真实 `kiana` 二进制即可验证完整 SDK 交互与边界分支。
pub struct MockTransport {
    session_id: String,
    capabilities: ProtocolCapabilities,
    startup_stderr: Option<String>,
    startup_failure: Option<(i32, String)>,
    turns: VecDeque<MockTurn>,
    options: KianaOptions,
    recorded: Arc<Mutex<Vec<Value>>>,
}

impl Default for MockTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl MockTransport {
    /// Creates a mock session builder with default startup state.
    pub fn new() -> Self {
        Self {
            session_id: "mock-session".into(),
            capabilities: ProtocolCapabilities {
                multimodal_input: true,
                work_events: true,
                subagent_events: true,
                structured_output: true,
                experimental: false,
            },
            startup_stderr: None,
            startup_failure: None,
            turns: VecDeque::new(),
            options: KianaOptions::new(),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Sets the session identifier returned during mock startup.
    pub fn session_id(mut self, id: impl Into<String>) -> Self {
        self.session_id = id.into();
        self
    }

    /// Overrides the capabilities announced by the mock process.
    pub fn capabilities(mut self, capabilities: ProtocolCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Supplies diagnostic stderr available during mock startup.
    pub fn startup_stderr(mut self, text: impl Into<String>) -> Self {
        self.startup_stderr = Some(text.into());
        self
    }

    /// 模拟子进程在启动期立即崩溃（测试 `connect()` 前置暴露错误与 `stderr`）。
    pub fn fail_startup(mut self, code: i32, stderr: impl Into<String>) -> Self {
        self.startup_failure = Some((code, stderr.into()));
        self
    }

    /// Queues a scripted turn after those already configured.
    pub fn push_turn(mut self, turn: MockTurn) -> Self {
        self.turns.push_back(turn);
        self
    }

    /// Supplies the SDK options to use for the mock session.
    pub fn with_options(mut self, options: KianaOptions) -> Self {
        self.options = options;
        self
    }

    /// 获取已记录的 SDK 入站 JSON 帧句柄，可在会话运行中或结束后断言发出的帧内容。
    pub fn recorded_frames(&self) -> Arc<Mutex<Vec<Value>>> {
        self.recorded.clone()
    }

    /// 启动内存会话并执行与真实 [`crate::KianaClient::connect`] 相同的校验与启动检查。
    pub async fn connect(self) -> Result<KianaSession, SdkError> {
        let MockTransport {
            session_id,
            capabilities,
            startup_stderr,
            startup_failure,
            turns,
            options,
            recorded,
        } = self;
        connect_virtual(options, true, move |io| async move {
            run_mock_driver(
                io,
                session_id,
                capabilities,
                startup_stderr,
                startup_failure,
                turns,
                recorded,
            )
            .await
        })
        .await
    }
}

async fn run_mock_driver(
    mut io: VirtualIo,
    session_id: String,
    capabilities: ProtocolCapabilities,
    startup_stderr: Option<String>,
    startup_failure: Option<(i32, String)>,
    mut turns: VecDeque<MockTurn>,
    recorded: Arc<Mutex<Vec<Value>>>,
) -> Option<i32> {
    if let Some(stderr) = startup_stderr {
        io.push_stderr(&stderr);
    }
    if let Some((code, stderr)) = startup_failure {
        io.push_stderr(&stderr);
        return Some(code);
    }
    let header = serialize_json_line(&json!({"type": "session", "id": session_id}));
    if io.send_line(&header).await.is_err() {
        return Some(1);
    }

    let mut reader = JsonlLineReader::new();
    let mut pending_lines = VecDeque::new();
    let mut last_failed = false;

    while let Some(frame) = next_inbound_frame(&mut io, &mut reader, &mut pending_lines).await {
        crate::lock_unpoisoned(&recorded).push(frame.clone());
        match frame.get("type").and_then(Value::as_str) {
            Some("control_request") => {
                if let Ok(req) = ControlRequest::from_json_value(&frame) {
                    match &req.request {
                        ControlRequestPayload::Initialize(_) => {
                            if let Some(resp) = req.initialize_response(capabilities) {
                                let _ = io.send_line(&resp.to_json_line()).await;
                            }
                        }
                        ControlRequestPayload::Interrupt => {
                            let ack = ControlResponse::Success {
                                request_id: req.request_id,
                                response: None,
                            };
                            let _ = io.send_line(&ack.to_json_line()).await;
                        }
                        ControlRequestPayload::EndSession => {
                            let ack = ControlResponse::Success {
                                request_id: req.request_id,
                                response: None,
                            };
                            let _ = io.send_line(&ack.to_json_line()).await;
                            return Some(if last_failed { 1 } else { 0 });
                        }
                        _ => {}
                    }
                }
            }
            Some("user") => {
                let query_id = frame
                    .get("query_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let Some(turn) = turns.pop_front() else {
                    let mut result = sample_ok_result(&session_id, "");
                    result.query_id = query_id;
                    let _ = io.send_line(&result.to_json_line()).await;
                    last_failed = false;
                    continue;
                };
                if let Some(code) = execute_mock_turn(
                    &mut io,
                    &mut reader,
                    &mut pending_lines,
                    &recorded,
                    turn,
                    &session_id,
                    query_id,
                    &mut last_failed,
                )
                .await
                {
                    return Some(code);
                }
            }
            _ => {}
        }
    }
    Some(if last_failed { 1 } else { 0 })
}

#[allow(clippy::too_many_arguments)]
async fn execute_mock_turn(
    io: &mut VirtualIo,
    reader: &mut JsonlLineReader,
    pending_lines: &mut VecDeque<String>,
    recorded: &Arc<Mutex<Vec<Value>>>,
    turn: MockTurn,
    session_id: &str,
    query_id: Option<String>,
    last_failed: &mut bool,
) -> Option<i32> {
    for step in turn.steps {
        match step {
            MockStep::RawFrame(frame) => {
                if io.send_line(&serialize_json_line(&frame)).await.is_err() {
                    return Some(1);
                }
            }
            MockStep::Stderr(text) => io.push_stderr(&text),
            MockStep::PermissionRequest { request_id, prompt } => {
                let req = ControlRequest {
                    request_id: request_id.clone(),
                    request: ControlRequestPayload::CanUseTool(prompt),
                };
                if io.send_line(&req.to_json_line()).await.is_err() {
                    return Some(1);
                }
                if !wait_for_control_response(io, reader, pending_lines, recorded, &request_id)
                    .await
                {
                    return Some(1);
                }
            }
            MockStep::HostToolCall {
                request_id,
                tool_name,
                input,
                tool_use_id,
            } => {
                let req = ControlRequest {
                    request_id: request_id.clone(),
                    request: ControlRequestPayload::Unknown {
                        subtype: "call_host_tool".into(),
                        raw: json!({
                            "subtype": "call_host_tool",
                            "tool_name": tool_name,
                            "input": input,
                            "tool_use_id": tool_use_id,
                        }),
                    },
                };
                if io.send_line(&req.to_json_line()).await.is_err() {
                    return Some(1);
                }
                if !wait_for_control_response(io, reader, pending_lines, recorded, &request_id)
                    .await
                {
                    return Some(1);
                }
            }
        }
    }
    if let Some((code, stderr)) = turn.exit_after {
        io.push_stderr(&stderr);
        return Some(code);
    }
    let mut result = turn
        .result
        .unwrap_or_else(|| sample_ok_result(session_id, ""));
    if result.session_id.is_empty() {
        result.session_id = session_id.to_owned();
    }
    if result.query_id.is_none() {
        result.query_id = query_id;
    }
    *last_failed = result.is_error();
    if io.send_line(&result.to_json_line()).await.is_err() {
        return Some(1);
    }
    None
}

async fn wait_for_control_response(
    io: &mut VirtualIo,
    reader: &mut JsonlLineReader,
    pending_lines: &mut VecDeque<String>,
    recorded: &Arc<Mutex<Vec<Value>>>,
    expected_id: &str,
) -> bool {
    while let Some(frame) = next_inbound_frame(io, reader, pending_lines).await {
        crate::lock_unpoisoned(recorded).push(frame.clone());
        if frame.get("type").and_then(Value::as_str) == Some("control_response")
            && frame
                .pointer("/response/request_id")
                .or_else(|| frame.pointer("/response/requestId"))
                .and_then(Value::as_str)
                == Some(expected_id)
        {
            return true;
        }
    }
    false
}

pub(super) async fn next_inbound_frame(
    io: &mut VirtualIo,
    reader: &mut JsonlLineReader,
    pending_lines: &mut VecDeque<String>,
) -> Option<Value> {
    let mut buf = [0u8; 4096];
    loop {
        if let Some(line) = pending_lines.pop_front() {
            if kiana_json::js_trim(&line).is_empty() {
                continue;
            }
            if let Ok(value) = kiana_json::js_parse::parse(&line) {
                return Some(value);
            }
            continue;
        }
        let count = if let Some(deadline) = io.shutdown_deadline {
            tokio::select! {
                biased;
                _ = io.force_kill.cancelled() => return None,
                read = io.inbound.read(&mut buf) => match read {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => n,
                },
                _ = tokio::time::sleep_until(deadline) => return None,
            }
        } else if let Some(shutdown_rx) = io.shutdown.as_mut() {
            tokio::select! {
                biased;
                _ = io.force_kill.cancelled() => return None,
                read = io.inbound.read(&mut buf) => match read {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => n,
                },
                requested = shutdown_rx => {
                    io.shutdown = None;
                    let grace = requested.map_or(std::time::Duration::ZERO, |(g, _)| g);
                    io.shutdown_deadline = Some(tokio::time::Instant::now() + grace);
                    continue;
                }
            }
        } else {
            tokio::select! {
                biased;
                _ = io.force_kill.cancelled() => return None,
                read = io.inbound.read(&mut buf) => match read {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => n,
                },
            }
        };
        for line in reader
            .push_bytes_checked(&buf[..count])
            .into_iter()
            .flatten()
        {
            pending_lines.push_back(line);
        }
    }
}
