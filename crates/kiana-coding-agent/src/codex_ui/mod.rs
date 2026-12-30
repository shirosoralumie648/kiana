//! Optional external compatibility client. The native terminal never starts
//! this listener or delegates its input and credentials to another process.

mod bridge;
use crate::terminal_ui::events;
mod protocol;

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::terminal_ui::rpc::{Launch, Rpc};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use uuid::Uuid;

type Socket = WebSocketStream<TcpStream>;

fn executable() -> PathBuf {
    if let Some(value) = std::env::var_os("KIANA_CODEX_BIN") {
        return value.into();
    }
    if let Ok(exe) = std::env::current_exe() {
        let bundled = exe.with_file_name(format!("kiana-codex{}", std::env::consts::EXE_SUFFIX));
        if bundled.is_file() {
            return bundled;
        }
    }
    PathBuf::from("codex")
}

async fn connect(listener: TcpListener, token: &str) -> io::Result<Socket> {
    loop {
        let (stream, _) = listener.accept().await?;
        // 回环端口也可能收到其他本地进程的连接。鉴权失败只拒绝本次握手，
        // 继续等待本次启动的客户端，不能让抢先连接者占用当前会话。
        #[allow(
            clippy::result_large_err,
            reason = "the tungstenite handshake callback requires an unboxed HTTP ErrorResponse"
        )]
        let handshake =
            tokio_tungstenite::accept_hdr_async(stream, |req: &Request, response: Response| {
                if req
                    .headers()
                    .get("authorization")
                    .and_then(|h| h.to_str().ok())
                    == Some(token)
                {
                    Ok(response)
                } else {
                    let mut denied =
                        tokio_tungstenite::tungstenite::handshake::server::ErrorResponse::new(None);
                    *denied.status_mut() =
                        tokio_tungstenite::tungstenite::http::StatusCode::UNAUTHORIZED;
                    Err(denied)
                }
            });
        if let Ok(Ok(socket)) = tokio::time::timeout(Duration::from_secs(3), handshake).await {
            return Ok(socket);
        }
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "codex 子进程需保留 TTY/stdio 继承、参数透传与进程组/信号语义"
)]
pub(crate) async fn launch(
    runtime: &kiana_session::AgentSession,
    mut rpc: Rpc,
    opts: Launch,
) -> io::Result<i32> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = listener.local_addr()?;
    let token = Uuid::new_v4().simple().to_string();
    let auth = format!("Bearer {token}");
    let home = tempfile::Builder::new().prefix("kiana-codex-").tempdir()?;
    let mut state = rpc.call(json!({"type":"get_state"})).await?;
    state["permissionMode"] = json!(runtime.permission_mode());
    let mut catalog = rpc.call(json!({"type":"get_available_models"})).await?;
    let Value::Array(models) = catalog["models"].take() else {
        return Err(io::Error::other(
            "Kiana RPC returned an invalid model catalog",
        ));
    };
    let mut client = Command::new(executable());
    client
        .kill_on_drop(true)
        .arg("--remote")
        .arg(format!("ws://{addr}"))
        .args(["--remote-auth-token-env", "KIANA_UI_TOKEN"])
        .args(["-c", "check_for_update_on_startup=false"])
        .env("KIANA_UI_TOKEN", token)
        .env("KIANA_UI_APP", if opts.work { "work" } else { "agent" })
        .env("CODEX_HOME", home.path())
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CODEX_INTERNAL_ORIGINATOR_OVERRIDE")
        .current_dir(Path::new(&opts.cwd));
    if opts.inline {
        client.arg("--no-alt-screen");
    }
    if !opts.messages.is_empty() {
        client.arg("--").arg(opts.messages.join("\n"));
    }
    let mut child = client.spawn().map_err(|err| {
        io::Error::other(format!(
            "Cannot launch {} ({err}). Build kiana-codex or set KIANA_CODEX_BIN.",
            executable().display()
        ))
    })?;
    let socket = tokio::select! {
        code = child.wait() => return Ok(code?.code().unwrap_or(1)),
        connected = tokio::time::timeout(Duration::from_secs(30),connect(listener,&auth)) =>
            connected.map_err(|_| io::Error::other("Codex TUI did not connect within 30 seconds"))??,
    };
    let mut bridge = bridge::Bridge::new(rpc, state, models, opts, home.path(), runtime);
    let result = bridge.serve(socket).await;
    if let Err(error) = result {
        // An abrupt child exit can close the socket before its exit code is ready.
        if let Ok(Ok(status)) = tokio::time::timeout(Duration::from_millis(300), child.wait()).await
        {
            return Ok(status.code().unwrap_or(1));
        }
        return Err(error);
    }
    if bridge.benchmark() {
        let _ = child.kill().await;
        return Ok(0);
    }
    let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .map_err(|_| io::Error::other("Codex TUI did not shut down"))??;
    Ok(status.code().unwrap_or(1))
}
