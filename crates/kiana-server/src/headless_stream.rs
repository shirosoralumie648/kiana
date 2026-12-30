//! 从标准输入读取 headless JSONL，在一个会话中按顺序处理用户消息。

mod host_tools;

use std::collections::VecDeque;
use std::sync::Arc;

use kiana_ai::types::{ImageContent, ImageKind};
use kiana_protocol::control::{
    ControlRequest, ControlRequestPayload, ControlResponse, ControlResponseFrame,
    ProtocolCapabilities,
};
use kiana_protocol::jsonl::{DEFAULT_MAX_LINE_BYTES, JsonlLineReader};
use kiana_protocol::permission::PermissionPromptRequest;
use kiana_protocol::stream_input::{
    StreamInputError, StreamInputFrame, StreamInputMessage, UserInputBlock, UserInputContent,
    UserInputFrame, parse_stream_input_frame, parse_stream_input_line,
};
use kiana_protocol::{ErrorInfo, ProtocolErrorCode};
use kiana_session::agent_session::external_permission::{
    ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
};
use kiana_session::agent_session::validate_structured_output_schema;
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::RawStdout;
use crate::last_message::LastMessageWriter;
use crate::print_mode::{
    InvokeOptions, PrintErrorSink, PrintOutputMode, PrintRun, PrintRuntimeHost, StderrErrorSink,
    local_print_host,
};
use crate::stdio_control::StdioControl;

/// 输入帧队列容量：prompt 运行中最多预读这么多行，其余由 stdin 读取端反压。
const INPUT_QUEUE_CAPACITY: usize = 32;
/// 当前轮次运行期间允许排队的用户轮次上限，达到后暂停读取输入。
const MAX_QUEUED_USER_TURNS: usize = 64;

const HEADLESS_CAPABILITIES: ProtocolCapabilities = ProtocolCapabilities {
    multimodal_input: true,
    work_events: false,
    subagent_events: false,
    structured_output: true,
    experimental: false,
};

/// Runtime and protocol settings for an interactive headless stream.
#[derive(Default)]
pub struct HeadlessStreamOptions {
    pub mode: PrintOutputMode,
    pub auto_approve_ask: bool,
    pub stdio_control: Option<StdioControl>,
    pub last_message: Option<LastMessageWriter>,
}

/// 在当前线程的 `LocalSet` 上运行，并注册生产信号处理器。
pub async fn run_headless_stream_mode<R: AsyncRead + Unpin + 'static>(
    runtime: AgentSessionRuntime,
    options: HeadlessStreamOptions,
    input: R,
    io: Arc<dyn RawStdout>,
) -> i32 {
    let (_guard, host) = local_print_host(runtime);
    run_stream(host, options, input, io, Arc::new(StderrErrorSink), true).await
}

/// 使用指定宿主，在当前线程的 `LocalSet` 上运行。
pub async fn run_headless_stream_mode_with_host<R: AsyncRead + Unpin + 'static>(
    host: Arc<dyn PrintRuntimeHost>,
    options: HeadlessStreamOptions,
    input: R,
    io: Arc<dyn RawStdout>,
) -> i32 {
    run_headless_stream_mode_with_host_and_error_sink(
        host,
        options,
        input,
        io,
        Arc::new(StderrErrorSink),
    )
    .await
}

/// 使用指定宿主及标准错误接收器。
pub async fn run_headless_stream_mode_with_host_and_error_sink<R: AsyncRead + Unpin + 'static>(
    host: Arc<dyn PrintRuntimeHost>,
    options: HeadlessStreamOptions,
    input: R,
    io: Arc<dyn RawStdout>,
    errors: Arc<dyn PrintErrorSink>,
) -> i32 {
    run_stream(host, options, input, io, errors, false).await
}

/// 输入关闭后，排队轮次仍可运行，但新权限请求也必须立即取消。
struct StreamPermissions {
    control: StdioControl,
    input_closed: CancellationToken,
}

impl ExternalPermissionHandler for StreamPermissions {
    fn decide(
        &self,
        request: PermissionPromptRequest,
        cancel: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        Box::pin(async move {
            if self.input_closed.is_cancelled() {
                return Err(ExternalPermissionError::Aborted);
            }
            // 先接收关闭前已交付的响应。并发发起的请求也会被关闭通知唤醒。
            tokio::select! {
                biased;
                result = self.control.decide(request, cancel) => result,
                () = self.input_closed.cancelled() => Err(ExternalPermissionError::Aborted),
            }
        })
    }
}

async fn run_stream<R: AsyncRead + Unpin + 'static>(
    host: Arc<dyn PrintRuntimeHost>,
    options: HeadlessStreamOptions,
    input: R,
    io: Arc<dyn RawStdout>,
    errors: Arc<dyn PrintErrorSink>,
    install_signal_handlers: bool,
) -> i32 {
    let HeadlessStreamOptions {
        mode,
        auto_approve_ask,
        stdio_control,
        mut last_message,
    } = options;
    let input_closed = CancellationToken::new();
    let permission_handler = stdio_control.clone().map(|control| {
        Arc::new(StreamPermissions {
            control,
            input_closed: input_closed.clone(),
        }) as Arc<dyn ExternalPermissionHandler>
    });
    let run = PrintRun::new(
        host,
        mode,
        auto_approve_ask,
        Arc::clone(&io),
        errors,
        install_signal_handlers,
        permission_handler,
    );
    if let Err(error) = run.bind().await {
        return run.finish(Err(error)).await;
    }

    let (sender, mut lines) = mpsc::channel(INPUT_QUEUE_CAPACITY);
    let reader = tokio::task::spawn_local(pump_input(input, sender));

    let control = stdio_control.unwrap_or_else(|| {
        let io = Arc::clone(&io);
        StdioControl::new(Arc::new(move |line| {
            io.write_raw(&line);
            Ok(())
        }))
    });
    let mut input = StreamInput {
        lines: &mut lines,
        input_closed,
        control,
        initialized: false,
        started_turn: false,
    };
    let result = drive(&run, &mut input, &*io, &mut last_message).await;
    reader.abort();
    input.close();
    run.finish(result).await
}

async fn pump_input<R: AsyncRead + Unpin>(
    mut input: R,
    sender: mpsc::Sender<std::io::Result<String>>,
) {
    let mut reader = JsonlLineReader::with_max_line_bytes(DEFAULT_MAX_LINE_BYTES);
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let read = match input.read(&mut chunk).await {
            Ok(read) => read,
            Err(error) => {
                let _ = sender.send(Err(error)).await;
                return;
            }
        };
        if read == 0 {
            break;
        }
        for line in reader.push_bytes_checked(&chunk[..read]) {
            let line = match line {
                Ok(line) => Ok(line),
                Err(error) => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
            };
            let failed = line.is_err();
            if sender.send(line).await.is_err() || failed {
                return;
            }
        }
    }
    for line in reader.finish_checked() {
        let line = match line {
            Ok(line) => Ok(line),
            Err(error) => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
        };
        let _ = sender.send(line).await;
    }
}

struct UserTurn {
    text: String,
    images: Option<Vec<ImageContent>>,
    query_id: Option<String>,
    json_schema: Option<Value>,
}

enum InputAction {
    User(UserTurn),
    Initialize(ControlRequest),
    Interrupt(String),
    EndSession(String),
}

struct StreamInput<'a> {
    lines: &'a mut mpsc::Receiver<std::io::Result<String>>,
    input_closed: CancellationToken,
    control: StdioControl,
    initialized: bool,
    started_turn: bool,
}

impl StreamInput<'_> {
    fn close(&self) {
        self.input_closed.cancel();
        self.control.cancel_all();
    }

    async fn next_action(&mut self, io: &dyn RawStdout) -> Result<Option<InputAction>, String> {
        while let Some(line) = self.lines.recv().await {
            let line = line.map_err(|error| format!("Error reading streaming input: {error}"))?;
            let parsed = parse_input_line(&line, self.initialized)?;
            match parsed {
                Some(StreamInputFrame::User(user)) => {
                    if let Some(schema) = &user.json_schema {
                        validate_structured_output_schema(schema)
                            .map_err(|error| format!("Error: {error}"))?;
                    }
                    self.started_turn = true;
                    return Ok(Some(InputAction::User(decode_user_turn(user))));
                }
                Some(StreamInputFrame::ControlResponse(frame)) => {
                    self.control.handle_response(frame.response().clone());
                }
                Some(StreamInputFrame::Other(StreamInputMessage::ControlRequest(request))) => {
                    let subtype = match &request.request {
                        ControlRequestPayload::Initialize(_) => {
                            return Ok(Some(InputAction::Initialize(request)));
                        }
                        ControlRequestPayload::Interrupt => {
                            return Ok(Some(InputAction::Interrupt(request.request_id)));
                        }
                        ControlRequestPayload::EndSession => {
                            return Ok(Some(InputAction::EndSession(request.request_id)));
                        }
                        ControlRequestPayload::CanUseTool(_) => "can_use_tool",
                        ControlRequestPayload::CallHostTool(_) => "call_host_tool",
                        ControlRequestPayload::Unknown { subtype, .. } => subtype,
                    };
                    let error = ErrorInfo::new(
                        ProtocolErrorCode::InvalidRequest,
                        format!("Unsupported inbound control request subtype {subtype:?}"),
                        false,
                    );
                    let frame = ControlResponseFrame::error(request.request_id, error);
                    io.write_raw(&frame.to_json_line());
                }
                Some(StreamInputFrame::Other(StreamInputMessage::ControlResponse(response))) => {
                    self.control.handle_response(response);
                }
                Some(StreamInputFrame::Other(StreamInputMessage::ControlCancelRequest(cancel))) => {
                    self.control.cancel_request(&cancel.request_id);
                }
                _ => {}
            }
        }
        self.close();
        Ok(None)
    }
}

fn parse_input_line(line: &str, initialized: bool) -> Result<Option<StreamInputFrame>, String> {
    match parse_stream_input_frame(line) {
        Ok(frame) => Ok(frame),
        Err(frame_error) => {
            let error = if !initialized
                && let Err(legacy_error @ StreamInputError::UnsupportedContent { .. }) =
                    parse_stream_input_line(line)
            {
                legacy_error
            } else {
                frame_error
            };
            let message = error.to_string();
            Err(if matches!(error, StreamInputError::ParseError { .. }) {
                message
            } else {
                format!("Error: {message}")
            })
        }
    }
}

fn decode_user_turn(user: UserInputFrame) -> UserTurn {
    let (text, images) = match user.content {
        UserInputContent::Text(text) => (text, None),
        UserInputContent::Blocks(blocks) => {
            let mut text = String::new();
            let mut images = Vec::new();
            for block in blocks {
                match block {
                    UserInputBlock::Text { text: chunk } => text.push_str(&chunk),
                    UserInputBlock::Image { media_type, data } => images.push(ImageContent {
                        kind_image: ImageKind::Image,
                        data,
                        mime_type: media_type,
                    }),
                }
            }
            (text, (!images.is_empty()).then_some(images))
        }
    };
    UserTurn {
        text,
        images,
        query_id: user.query_id,
        json_schema: user.json_schema,
    }
}

async fn drive(
    run: &PrintRun,
    input: &mut StreamInput<'_>,
    io: &dyn RawStdout,
    last_message: &mut Option<LastMessageWriter>,
) -> Result<i32, String> {
    let mut queued = VecDeque::new();
    let mut last_exit = 0;
    loop {
        let turn = match queued.pop_front() {
            Some(turn) => turn,
            None if input.input_closed.is_cancelled() => return Ok(last_exit),
            None => match input.next_action(io).await? {
                Some(InputAction::User(turn)) => turn,
                Some(InputAction::Initialize(request)) => {
                    handle_initialize(run, input, io, request);
                    continue;
                }
                Some(InputAction::Interrupt(request_id)) => {
                    acknowledge(io, request_id);
                    continue;
                }
                Some(InputAction::EndSession(request_id)) => {
                    acknowledge(io, request_id);
                    return Ok(last_exit);
                }
                None => return Ok(last_exit),
            },
        };

        let interrupt = CancellationToken::new();
        let prompt = run.invoke_with_options(
            turn.text,
            last_message.as_mut(),
            InvokeOptions {
                images: turn.images,
                interrupt: Some(&interrupt),
                query_id: turn.query_id,
                json_schema: turn.json_schema,
            },
        );
        tokio::pin!(prompt);
        let mut acknowledgments = Vec::new();
        let mut ending = false;
        loop {
            tokio::select! {
                biased;
                result = &mut prompt => {
                    last_exit = result?;
                    break;
                }
                action = input.next_action(io), if !ending && !input.input_closed.is_cancelled() && queued.len() < MAX_QUEUED_USER_TURNS => {
                    match action {
                        Ok(Some(InputAction::User(turn))) => queued.push_back(turn),
                        Ok(Some(InputAction::Initialize(request))) => {
                            handle_initialize(run, input, io, request);
                        }
                        Ok(Some(InputAction::Interrupt(request_id))) => {
                            abort_prompt(run, input, &interrupt);
                            acknowledgments.push(request_id);
                        }
                        Ok(Some(InputAction::EndSession(request_id))) => {
                            abort_prompt(run, input, &interrupt);
                            input.close();
                            acknowledgments.push(request_id);
                            ending = true;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            abort_prompt(run, input, &interrupt);
                            return Err(error);
                        }
                    }
                }
            }
        }

        // 控制响应必须排在被中断调用的结果之后。
        for request_id in acknowledgments {
            acknowledge(io, request_id);
        }
        if ending {
            return Ok(last_exit);
        }
    }
}

fn handle_initialize(
    run: &PrintRun,
    input: &mut StreamInput<'_>,
    io: &dyn RawStdout,
    request: ControlRequest,
) {
    let ControlRequestPayload::Initialize(init_req) = &request.request else {
        return;
    };
    let negotiated = init_req.negotiate(HEADLESS_CAPABILITIES).and_then(|settings| {
        if !init_req.host_tools.is_empty() {
            if input.started_turn || input.initialized {
                return Err(host_tools::invalid_request("Host tools must be registered during the initial handshake before starting a turn"));
            }
            let tools = host_tools::definitions(&init_req.host_tools, &input.control, &input.input_closed, settings.max_line_bytes)?;
            run.set_connection_tools(tools).map_err(host_tools::invalid_request)?;
        }
        Ok(settings)
    });
    let frame = match negotiated {
        Ok(settings) => {
            let response = serde_json::to_value(&settings).expect("serializable settings");
            run.set_initialize_response(settings);
            input.initialized = true;
            ControlResponseFrame::from(ControlResponse::Success {
                request_id: request.request_id,
                response: Some(response),
            })
        }
        Err(error) => ControlResponseFrame::error(request.request_id, error),
    };
    io.write_raw(&frame.to_json_line());
}

fn abort_prompt(run: &PrintRun, input: &StreamInput<'_>, interrupt: &CancellationToken) {
    if !interrupt.is_cancelled() {
        interrupt.cancel();
        run.session().request_abort();
        input.control.abort_pending();
    }
}

fn acknowledge(io: &dyn RawStdout, request_id: String) {
    io.write_raw(
        &ControlResponse::Success {
            request_id,
            response: None,
        }
        .to_json_line(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print_mode::PrintSession;
    use async_trait::async_trait;
    use kiana_agent_core::AgentMessage;
    use kiana_ai::{providers::faux::faux_assistant_message, types::Message};
    use kiana_ext_api::{LocalBoxFuture, types as ext};
    use kiana_protocol::control::InitializeResponse;
    use kiana_session::AgentSessionEvent;
    use kiana_session::agent_session as sess;
    use kiana_session::agent_session_runtime::{ForkSessionResult, SessionReplacementResult};
    use serde_json::json;
    use std::sync::Mutex;
    use tokio::io::AsyncWriteExt;

    type RebindCb = Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>;
    type ReplRes = Result<SessionReplacementResult, String>;

    #[derive(Default)]
    struct Sink(Mutex<Vec<String>>);
    impl RawStdout for Sink {
        fn write_raw(&self, text: &str) {
            self.0.lock().unwrap().push(text.to_owned());
        }
        fn wait_for_backpressure(&self) -> futures::future::BoxFuture<'_, ()> {
            Box::pin(async {})
        }
        fn flush(&self) -> futures::future::BoxFuture<'_, ()> {
            Box::pin(async {})
        }
        fn take_over(&self) {}
    }
    impl PrintErrorSink for Sink {
        fn write_line(&self, text: &str) {
            self.0.lock().unwrap().push(text.to_owned());
        }
    }

    #[derive(Default)]
    struct MockSession {
        captured: Mutex<Vec<(String, Option<Vec<ImageContent>>)>>,
        listener: Mutex<Option<sess::AgentSessionEventListener>>,
        messages: Mutex<Vec<AgentMessage>>,
    }
    #[async_trait(?Send)]
    impl PrintSession for MockSession {
        fn agent_session(&self) -> sess::AgentSession {
            unreachable!()
        }
        fn messages(&self) -> Vec<AgentMessage> {
            self.messages.lock().unwrap().clone()
        }
        fn session_id(&self) -> String {
            "s-init".into()
        }
        fn header_json(&self) -> Value {
            json!({"type": "session", "id": "s-init"})
        }
        fn subscribe(
            &self,
            listener: sess::AgentSessionEventListener,
        ) -> sess::AgentSessionUnsubscribe {
            *self.listener.lock().unwrap() = Some(listener);
            Box::new(|| {})
        }
        async fn bind_extensions(&self, _: sess::ExtensionBindings) {}
        async fn prompt(
            &self,
            text: String,
            opts: sess::PromptOptions,
        ) -> Result<(), sess::AgentSessionError> {
            self.captured.lock().unwrap().push((text, opts.images));
            if let Some(listener) = self.listener.lock().unwrap().clone() {
                listener(&AgentSessionEvent::AgentStart);
                listener(&AgentSessionEvent::TurnStart);
            }
            let reply = faux_assistant_message(r#"{"ok":true}"#, Default::default());
            self.messages
                .lock()
                .unwrap()
                .push(AgentMessage::Standard(Message::Assistant(reply)));
            Ok(())
        }
    }

    struct MockHost(Arc<MockSession>);
    #[async_trait(?Send)]
    impl PrintRuntimeHost for MockHost {
        fn session(&self) -> Arc<dyn PrintSession> {
            self.0.clone()
        }
        fn set_rebind_session(&self, _: RebindCb) {}
        async fn new_session(&self, _: Option<ext::NewSessionOptions>) -> ReplRes {
            unreachable!()
        }
        async fn fork(
            &self,
            _: String,
            _: Option<ext::ForkOptions>,
        ) -> Result<ForkSessionResult, String> {
            unreachable!()
        }
        async fn switch_session(&self, _: String, _: Option<ext::SwitchSessionOptions>) -> ReplRes {
            unreachable!()
        }
        async fn dispose(&self) {}
    }

    #[tokio::test(flavor = "current_thread")]
    async fn initialize_handshake_multimodal_query_id_and_per_turn_schema() {
        tokio::task::LocalSet::new().run_until(async {
            let (session, stdout, stderr) = (Arc::new(MockSession::default()), Arc::new(Sink::default()), Arc::new(Sink::default()));
            let (mut writer, reader) = tokio::io::duplex(8192);
            let task = tokio::task::spawn_local(run_headless_stream_mode_with_host_and_error_sink(
                Arc::new(MockHost(session.clone())),
                HeadlessStreamOptions { mode: PrintOutputMode::Json, ..Default::default() },
                reader, stdout.clone(), stderr.clone(),
            ));
            for line in [
                r#"{"type":"control_request","request_id":"bad","request":{"subtype":"initialize","protocol_version":{"min":"9.0","max":"9.1"}}}"#,
                r#"{"type":"control_request","request_id":"ok","request":{"subtype":"initialize","protocol_version":{"min":"1.0","max":"1.0"},"opt_out_events":["turn_start"]}}"#,
                r#"{"type":"user","query_id":"q-7","json_schema":{"type":"object","required":["ok"]},"message":{"role":"user","content":[{"type":"text","text":"look"},{"type":"image","media_type":"image/png","data":"AAAA"}]}}"#,
            ] {
                writer.write_all(format!("{line}\n").as_bytes()).await.unwrap();
            }
            writer.shutdown().await.unwrap();
            assert_eq!(task.await.unwrap(), 0);
            assert!(stderr.0.lock().unwrap().is_empty());
            let frames: Vec<Value> = stdout.0.lock().unwrap().iter().map(|l| kiana_json::js_parse::parse(l).unwrap()).collect();
            assert_eq!(frames[1]["response"]["subtype"], "error");
            assert_eq!(frames[1]["response"]["error_info"]["code"], "unsupported_version");
            let init: InitializeResponse = serde_json::from_value(frames[2]["response"]["response"].clone()).unwrap();
            assert_eq!(init.protocol_version, "1.0");
            assert!(init.capabilities.multimodal_input && init.capabilities.structured_output);
            assert!(!frames.iter().any(|f| f["type"] == "turn_start"));
            assert_eq!(frames[3]["query_id"], "q-7");
            let result = frames.last().unwrap();
            assert_eq!((&result["query_id"], &result["structured_output"], &result["exit_code"]), (&json!("q-7"), &json!({"ok": true}), &json!(0)));
            assert!(result["duration_ms"].is_number());
            assert_eq!(session.captured.lock().unwrap()[0].1.as_ref().unwrap()[0].mime_type, "image/png");
        }).await;
    }
}
