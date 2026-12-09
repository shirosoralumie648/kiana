//! Replay transport for sessions backed by recorded stream-JSON events.

use std::collections::VecDeque;
use std::path::Path;

use kiana_protocol::control::{
    ControlRequest, ControlRequestPayload, ControlResponse, ProtocolCapabilities,
};
use kiana_protocol::jsonl::JsonlLineReader;
use serde_json::Value;

use crate::{KianaOptions, KianaSession, SdkError};

use super::mock::next_inbound_frame;
use super::{VirtualIo, connect_virtual};

/// 基于录制 JSONL 轨迹的确定性离线回放传输替身。
///
/// 会话建立时自动重放开头的 `session` / `system_init` 帧，随后每次收到 `user` 查询时
/// 按录制顺序回放到对应的 `result` 帧，自动响应 `initialize`、`interrupt` 与 `end_session`。
pub struct ReplayTransport {
    startup_lines: Vec<String>,
    turn_batches: VecDeque<Vec<String>>,
    capabilities: ProtocolCapabilities,
    options: KianaOptions,
}

impl ReplayTransport {
    /// 从内存中的 JSONL 录制文本构建回放替身。
    pub fn from_jsonl(jsonl: impl AsRef<str>) -> Result<Self, SdkError> {
        let mut startup_lines = Vec::new();
        let mut turn_batches = VecDeque::new();
        let mut current_turn = Vec::new();
        let mut saw_turn_event = false;

        for (index, raw_line) in jsonl.as_ref().lines().enumerate() {
            let trimmed = kiana_json::js_trim(raw_line);
            if trimmed.is_empty() {
                continue;
            }
            let value = kiana_json::js_parse::parse(trimmed).map_err(|error| {
                SdkError::Protocol(format!(
                    "Invalid replay JSONL at line {}: {error}",
                    index + 1
                ))
            })?;
            let msg_type = value.get("type").and_then(Value::as_str);
            if !saw_turn_event && matches!(msg_type, Some("session" | "header" | "system_init")) {
                startup_lines.push(trimmed.to_owned());
                continue;
            }
            saw_turn_event = true;
            current_turn.push(trimmed.to_owned());
            if msg_type == Some("result") {
                turn_batches.push_back(std::mem::take(&mut current_turn));
            }
        }
        if !current_turn.is_empty() {
            turn_batches.push_back(current_turn);
        }

        Ok(Self {
            startup_lines,
            turn_batches,
            capabilities: ProtocolCapabilities::default(),
            options: KianaOptions::new(),
        })
    }

    /// 从磁盘 JSONL 文件构建回放替身。
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, SdkError> {
        let content = std::fs::read_to_string(path)?;
        Self::from_jsonl(content)
    }

    /// Overrides the capabilities advertised by the replay session.
    pub fn capabilities(mut self, capabilities: ProtocolCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Supplies the SDK options to use for replay.
    pub fn with_options(mut self, options: KianaOptions) -> Self {
        self.options = options;
        self
    }

    /// 建立离线回放会话。
    pub async fn connect(self) -> Result<KianaSession, SdkError> {
        let ReplayTransport {
            startup_lines,
            turn_batches,
            capabilities,
            options,
        } = self;
        let expect_startup_header = !startup_lines.is_empty();
        connect_virtual(options, expect_startup_header, move |io| async move {
            run_replay_driver(io, startup_lines, turn_batches, capabilities).await
        })
        .await
    }
}

async fn run_replay_driver(
    mut io: VirtualIo,
    startup_lines: Vec<String>,
    mut turn_batches: VecDeque<Vec<String>>,
    capabilities: ProtocolCapabilities,
) -> Option<i32> {
    for line in startup_lines {
        if io.send_line(&line).await.is_err() {
            return Some(1);
        }
    }

    let mut reader = JsonlLineReader::new();
    let mut pending_lines = VecDeque::new();
    let mut last_failed = false;

    while let Some(frame) = next_inbound_frame(&mut io, &mut reader, &mut pending_lines).await {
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
                let Some(batch) = turn_batches.pop_front() else {
                    return Some(0);
                };
                for line in batch {
                    if let Ok(val) = kiana_json::js_parse::parse(&line)
                        && val.get("type").and_then(Value::as_str) == Some("result")
                    {
                        last_failed = val.get("is_error").and_then(Value::as_bool) == Some(true);
                    }
                    if io.send_line(&line).await.is_err() {
                        return Some(1);
                    }
                }
            }
            _ => {}
        }
    }
    Some(if last_failed { 1 } else { 0 })
}
