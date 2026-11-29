//! 从标准输入读取 headless JSONL，在一个会话中按顺序处理用户消息。

use std::collections::VecDeque;
use std::sync::Arc;

use kiana_headless_protocol::control::{
    ControlCancelRequest, ControlRequestPayload, ControlResponse, normalize_request_id_aliases,
};
use kiana_headless_protocol::jsonl::pump_jsonl;
use kiana_headless_protocol::permission::PermissionPromptRequest;
use kiana_headless_protocol::stream_input::{
    StreamInputError, StreamInputMessage, UserContent, parse_stream_input_line,
};
use kiana_session::agent_session::external_permission::{
    ExternalPermissionError, ExternalPermissionFuture, ExternalPermissionHandler,
};
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use tokio::io::AsyncRead;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::RawStdout;
use crate::last_message::LastMessageWriter;
use crate::print_mode::{
    PrintErrorSink, PrintOutputMode, PrintRun, PrintRuntimeHost, StderrErrorSink, local_print_host,
};
use crate::stdio_control::StdioControl;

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
    mut input: R,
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

    let (sender, mut lines) = mpsc::unbounded_channel();
    let reader = tokio::task::spawn_local(async move {
        let read = pump_jsonl(&mut input, &mut |line| {
            let _ = sender.send(Ok(line));
        })
        .await;
        if let Err(error) = read {
            let _ = sender.send(Err(error));
        }
    });

    let mut input = StreamInput {
        lines: &mut lines,
        input_closed,
        stdio_control,
    };
    let result = drive(&run, &mut input, &*io, &mut last_message).await;
    reader.abort();
    input.close();
    run.finish(result).await
}

enum InputAction {
    User(String),
    Interrupt(String),
    EndSession(String),
}

struct StreamInput<'a> {
    lines: &'a mut mpsc::UnboundedReceiver<std::io::Result<String>>,
    input_closed: CancellationToken,
    stdio_control: Option<StdioControl>,
}

impl StreamInput<'_> {
    fn cancel_permissions(&self) {
        if let Some(control) = &self.stdio_control {
            control.cancel_all();
        }
    }

    fn abort_permissions(&self) {
        if let Some(control) = &self.stdio_control {
            control.abort_pending();
        }
    }

    fn close(&self) {
        self.input_closed.cancel();
        self.cancel_permissions();
    }

    async fn next_action(&mut self) -> Result<Option<InputAction>, String> {
        while let Some(line) = self.lines.recv().await {
            let line = line.map_err(|error| format!("Error reading streaming input: {error}"))?;
            let parsed = parse_stream_input_line(&line).map_err(|error| {
                let message = error.to_string();
                if matches!(error, StreamInputError::ParseError { .. }) {
                    message
                } else {
                    format!("Error: {message}")
                }
            })?;
            match parsed {
                Some(StreamInputMessage::User { content }) => {
                    let text = match content {
                        UserContent::Text(text) => text,
                        UserContent::TextBlocks(blocks) => blocks.concat(),
                    };
                    return Ok(Some(InputAction::User(text)));
                }
                Some(StreamInputMessage::ControlRequest(request)) => match request.request {
                    ControlRequestPayload::Interrupt => {
                        return Ok(Some(InputAction::Interrupt(request.request_id)));
                    }
                    ControlRequestPayload::EndSession => {
                        return Ok(Some(InputAction::EndSession(request.request_id)));
                    }
                    _ => {}
                },
                Some(StreamInputMessage::ControlResponse(response)) => {
                    if let Some(control) = &self.stdio_control {
                        control.handle_response(response);
                    }
                }
                // 当前协议解析器将取消帧归为未知类型，直接复用控制帧解析。
                Some(StreamInputMessage::Unknown { msg_type })
                    if msg_type == "control_cancel_request" =>
                {
                    let mut value = kiana_json::js_parse::parse(&line).map_err(|error| {
                        format!("Error parsing streaming input line: {line}: {error}")
                    })?;
                    normalize_request_id_aliases(&mut value);
                    let cancel = ControlCancelRequest::from_json_value(&value)
                        .map_err(|error| format!("Error: {error}"))?;
                    if let Some(control) = &self.stdio_control {
                        control.cancel_request(&cancel.request_id);
                    }
                }
                _ => {}
            }
        }
        self.close();
        Ok(None)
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
        let text = match queued.pop_front() {
            Some(text) => text,
            None if input.input_closed.is_cancelled() => return Ok(last_exit),
            None => match input.next_action().await? {
                Some(InputAction::User(text)) => text,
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
        let prompt = run.invoke(text, None, last_message.as_mut(), Some(&interrupt));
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
                action = input.next_action(), if !ending && !input.input_closed.is_cancelled() => {
                    match action {
                        Ok(Some(InputAction::User(text))) => queued.push_back(text),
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

fn abort_prompt(run: &PrintRun, input: &StreamInput<'_>, interrupt: &CancellationToken) {
    if !interrupt.is_cancelled() {
        interrupt.cancel();
        run.session().request_abort();
        input.abort_permissions();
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
