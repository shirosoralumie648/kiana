//! In-process Kiana RPC shared by interactive clients. Only a selected
//! compatibility client needs an external transport.
use futures::future::BoxFuture;
use kiana_ai::types::ImageContent;
use kiana_server::RawStdout;
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use serde_json::{Value, json};
use std::{io, sync::Arc};
use tokio::io::{AsyncWriteExt, DuplexStream};
use tokio::sync::mpsc;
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

struct Output {
    sender: mpsc::UnboundedSender<Value>,
    mcp_recovery_commands: bool,
    wake: Arc<tokio::sync::watch::Sender<u64>>,
}

fn bump(wake: &tokio::sync::watch::Sender<u64>) {
    wake.send_modify(|generation| *generation = generation.wrapping_add(1));
}

impl Drop for Output {
    fn drop(&mut self) {
        bump(&self.wake);
    }
}

impl RawStdout for Output {
    fn structured_permissions(&self) -> bool {
        true
    }
    fn supports_mcp_recovery_commands(&self) -> bool {
        self.mcp_recovery_commands
    }
    fn write_raw(&self, text: &str) {
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let packet =
                serde_json::from_str(line).unwrap_or_else(|_| json!({"type":"invalid_frame"}));
            let _ = self.sender.send(packet);
        }
        bump(&self.wake);
    }
    fn wait_for_backpressure(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    fn flush(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    fn take_over(&self) {}
}

pub(crate) struct Rpc {
    runtime: std::rc::Rc<AgentSessionRuntime>,
    input: DuplexStream,
    pub(crate) output: mpsc::UnboundedReceiver<Value>,
    wake: Arc<tokio::sync::watch::Sender<u64>>,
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
        let (input, reader) = tokio::io::duplex(64 * 1024);
        std::mem::forget(reader);
        let (_sender, output) = mpsc::unbounded_channel();
        Self {
            runtime,
            input,
            output,
            wake: Arc::new(tokio::sync::watch::channel(0u64).0),
        }
    }

    #[cfg(test)]
    pub(crate) fn duplex_for_test(
        runtime: std::rc::Rc<kiana_session::agent_session_runtime::AgentSessionRuntime>,
    ) -> (Self, DuplexStream) {
        let (input, reader) = tokio::io::duplex(64 * 1024);
        let (_sender, output) = mpsc::unbounded_channel();
        (
            Self {
                runtime,
                input,
                output,
                wake: Arc::new(tokio::sync::watch::channel(0u64).0),
            },
            reader,
        )
    }

    pub(crate) fn subscribe_wake(&self) -> tokio::sync::watch::Receiver<u64> {
        self.wake.subscribe()
    }

    pub(crate) async fn send(&mut self, value: &Value) -> io::Result<()> {
        let mut bytes = kiana_json::stringify_native(value).into_bytes();
        bytes.push(b'\n');
        self.input.write_all(&bytes).await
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

#[expect(
    clippy::disallowed_methods,
    reason = "RawStdout::write_raw 是同步回调，协议帧不能 try_send 丢弃也不能 await，因此输出队列保留无界通道；接收端由终端/外部兼容客户端任务持续消费，服务端 transport 写出后会 await wait_for_backpressure，但同步 raw 写入可能领先于背压，客户端长时间不读时帧会在内存排队，剩余风险已列入遗留项"
)]
pub(crate) async fn run(
    runtime: AgentSessionRuntime,
    opts: Launch,
    desk: Option<impl Future<Output = Result<(), String>>>,
    screen: Option<super::Screen>,
) -> io::Result<i32> {
    let (input, reader) = tokio::io::duplex(64 * 1024);
    let (sender, output) = mpsc::unbounded_channel();
    let wake = Arc::new(tokio::sync::watch::channel(0u64).0);
    let stop = CancellationToken::new();
    let runtime = std::rc::Rc::new(runtime);
    let session = runtime.session();
    let external = external();
    let stop_watch = CancellationToken::new();
    let watch_guard = stop_watch.clone().drop_guard();
    super::signals::watch(&session, stop_watch);
    let runner = tokio::task::spawn_local(kiana_server::rpc_mode::run_rpc_mode_with_io(
        runtime.clone(),
        reader,
        Arc::new(Output {
            sender,
            mcp_recovery_commands: !opts.work && !external,
            wake: Arc::clone(&wake),
        }),
        None,
        stop.clone(),
        false,
    ));
    let mut rpc = Rpc {
        input,
        output,
        runtime,
        wake,
    };
    // An external client is an explicit compatibility choice only. Its
    // installation, environment and startup cannot affect a normal launch.
    let result = if external {
        crate::codex_ui::launch(&session, rpc, opts).await
    } else {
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
    super::signals::settle(&session).await;
    stop.cancel();
    let exit_code = runner.await.map_err(io::Error::other)?;
    result.map(|status| if status == 0 { exit_code } else { status })
}
