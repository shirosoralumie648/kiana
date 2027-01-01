//! In-process Kiana RPC shared by interactive clients. Only a selected
//! compatibility client needs an external transport.
mod output;
use kiana_ai::types::ImageContent;
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use serde_json::{Value, json};
use std::{io, sync::Arc};
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(crate) struct Launch {
    pub cwd: String,
    pub work: bool,
    pub local_project: bool,
    pub messages: Vec<String>,
    pub images: Vec<ImageContent>,
    pub benchmark: bool,
    pub inline: bool,
}

pub(crate) struct Rpc {
    runtime: std::rc::Rc<AgentSessionRuntime>,
    input: DuplexStream,
    pub(crate) output: output::Packets,
}

impl Rpc {
    // In-process only. The session owns the system turn and its scoped delivery.
    pub(crate) fn review_background(
        &self,
        sid: String,
        receipt: (String, u64),
        cancel: CancellationToken,
    ) -> tokio::task::JoinHandle<Result<(), String>> {
        let session = self.current_session();
        tokio::task::spawn_local(async move {
            session
                .continue_background_command(&sid, &receipt, &cancel)
                .await
                .map_err(|error| error.to_string())
        })
    }

    pub(crate) fn current_session(&self) -> kiana_session::AgentSession {
        self.runtime.session()
    }

    #[cfg(test)]
    pub(crate) fn detached_for_test(
        runtime: std::rc::Rc<kiana_session::agent_session_runtime::AgentSessionRuntime>,
    ) -> Self {
        let (rpc, reader) = Self::duplex_for_test(runtime);
        std::mem::forget(reader);
        rpc
    }

    #[cfg(test)]
    pub(crate) fn duplex_for_test(
        runtime: std::rc::Rc<kiana_session::agent_session_runtime::AgentSessionRuntime>,
    ) -> (Self, DuplexStream) {
        let (input, reader) = tokio::io::duplex(64 * 1024);
        let (_sender, output) =
            output::channel(false, CancellationToken::new(), CancellationToken::new());
        (
            Self {
                runtime,
                input,
                output,
            },
            reader,
        )
    }

    pub(crate) fn subscribe_wake(&self) -> tokio::sync::watch::Receiver<u64> {
        self.output.subscribe_wake()
    }

    pub(crate) async fn send(&mut self, value: &Value) -> io::Result<()> {
        send_request(&mut self.input, &self.output.input_closed, value).await
    }

    // 这里独占回复队列，遇到扩展交互会回送取消。只在启动或回合之间调用。
    // 模型运行期间由当前终端读队列，否则待审批请求无法到达用户。
    pub(crate) async fn call(&mut self, request: Value) -> io::Result<Value> {
        self.call_observing(request, |_| {}).await
    }

    // Extension startup can publish non-blocking UI updates before the
    // command catalog arrives. These messages don't require a response.
    pub(crate) async fn call_observing(
        &mut self,
        mut request: Value,
        mut on_update: impl FnMut(Value),
    ) -> io::Result<Value> {
        let id = json!(Uuid::new_v4().to_string());
        request["id"] = id.clone();
        self.send(&request).await?;
        while let Some(packet) = self.output.recv().await {
            if packet["type"] == "response" && packet["id"] == id {
                return if packet["success"] == true {
                    Ok(packet["data"].clone())
                } else {
                    Err(io::Error::other(
                        packet["error"].as_str().unwrap_or("Kiana RPC failed"),
                    ))
                };
            }
            if packet["type"] == "extension_ui_request" {
                if matches!(
                    packet["method"].as_str(),
                    Some("notify" | "setStatus" | "setWidget")
                ) {
                    on_update(packet);
                    continue;
                }
                self.send(
                    &json!({"type":"extension_ui_response","id":packet["id"],"cancelled":true}),
                )
                .await?;
            }
        }
        Err(io::Error::other("Kiana session ended"))
    }
}

pub(crate) fn external() -> bool {
    std::env::var_os("KIANA_TERMINAL_CLIENT").as_deref() == Some(std::ffi::OsStr::new("external"))
}

// The embedded server still owns the live session. The desk handles its own
// prompts directly. Consume mirrored events without accumulating a second
// transcript, and never grant an outstanding interactive request on its behalf.
async fn run_desk(mut rpc: Rpc, desk: impl Future<Output = Result<(), String>>) -> io::Result<i32> {
    tokio::pin!(desk);
    loop {
        tokio::select! {
            result = &mut desk => return result.map(|_| 0).map_err(io::Error::other),
            packet = rpc.output.recv() => {
                let Some(packet) = packet else {
                    return Err(io::Error::other("管家会话已结束。"));
                };
                if packet["type"] == "extension_ui_request" {
                    rpc.send(&json!({"type":"extension_ui_response","id":packet["id"],"cancelled":true})).await?;
                }
            }
        }
    }
}

async fn send_request(
    input: &mut DuplexStream,
    closed: &CancellationToken,
    value: &Value,
) -> io::Result<()> {
    let mut bytes = kiana_json::stringify_native(value).into_bytes();
    // The server detaches its reader at this boundary. Never leave the
    // client writing the rest of a rejected line while shutdown flushes.
    if bytes.len() > kiana_session_core::work_protocol::framing::MAX_LINE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "终端 RPC 请求超过 8 MiB。",
        ));
    }
    bytes.push(b'\n');
    tokio::select! {
        biased;
        () = closed.cancelled() => Err(io::Error::new(io::ErrorKind::BrokenPipe, "终端 RPC 已停止读取请求。")),
        result = input.write_all(&bytes) => result,
    }
}

async fn serve_external(
    overload: &CancellationToken,
    client: impl Future<Output = io::Result<i32>>,
) -> io::Result<i32> {
    // The external client may itself be blocked on a socket write.
    tokio::select! {
        biased;
        () = overload.cancelled() => {}
        result = client => if !overload.is_cancelled() { return result; }
    }
    Err(output::overload_error())
}

pub(crate) async fn run(
    runtime: AgentSessionRuntime,
    opts: Launch,
    desk: Option<impl Future<Output = Result<(), String>>>,
    screen: Option<super::Screen>,
) -> io::Result<i32> {
    let (input, reader) = tokio::io::duplex(64 * 1024);
    let overload = CancellationToken::new();
    let stop = CancellationToken::new();
    let runtime = std::rc::Rc::new(runtime);
    let session = runtime.session();
    let external = external();
    let stop_watch = CancellationToken::new();
    let watch_guard = stop_watch.clone().drop_guard();
    super::signals::watch(&session, stop_watch);
    let (sender, output) = output::channel(!opts.work && !external, stop.clone(), overload.clone());
    let runner = tokio::task::spawn_local(kiana_server::rpc_mode::run_rpc_mode_with_io(
        runtime.clone(),
        reader,
        Arc::new(sender),
        None,
        stop.clone(),
        false,
    ));
    let mut rpc = Rpc {
        input,
        output,
        runtime,
    };
    // An external client is an explicit compatibility choice only. Its
    // installation, environment and startup cannot affect a normal launch.
    let result = if external {
        serve_external(&overload, crate::codex_ui::launch(&session, rpc, opts)).await
    } else {
        // Native clients must run finish_open, including cancellation and
        // joining of plan approvals. Never drop the UI future on overload.
        use crate::agent_tui::{self, Exit};
        match agent_tui::open(session.clone(), &mut rpc, opts, desk.is_some(), screen).await {
            Ok(Exit::Desk) => match desk {
                Some(office) => run_desk(rpc, office).await,
                None => Err(io::Error::other("此会话没有个人工作台。")),
            },
            Ok(Exit::Quit) => Ok(0),
            Err(error) => Err(error),
        }
    };
    drop(watch_guard);
    if overload.is_cancelled() {
        session.request_abort();
        session.abort_bash();
    }
    super::signals::settle(&session).await;
    stop.cancel();
    let exit_code = runner.await.map_err(io::Error::other)?;
    if overload.is_cancelled() {
        return Err(output::overload_error());
    }
    result.map(|status| if status == 0 { exit_code } else { status })
}
