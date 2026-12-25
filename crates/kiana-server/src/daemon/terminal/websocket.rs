//! Bridges terminal input, output, and control messages over a WebSocket.

use std::fs::File;
use std::io;
use std::num::NonZeroU16;
use std::os::unix::process::ExitStatusExt;
use std::time::Duration;

use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::io::unix::AsyncFd;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

use super::{Socket, plan::LaunchPlan, pty};

const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const EXIT_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ClientFrame {
    Input { data: String },
    Resize { cols: NonZeroU16, rows: NonZeroU16 },
    Interrupt,
}

pub(super) async fn connect(plan: LaunchPlan, socket: Socket) {
    let (mut output, input) = socket.split();
    let Ok(mut terminal) = pty::Pty::spawn(&plan) else {
        finish(&mut output, 126).await;
        return;
    };
    let environment = plan.environment_summary();
    if !environment.is_empty()
        && send(
            &mut output,
            Message::Binary((environment.join("\r\n") + "\r\n").into_bytes().into()),
        )
        .await
        .is_err()
    {
        return;
    }
    let (master, child) = terminal.master();
    let status = tokio::select! {
        status = child.wait() => {
            // The kernel may still have output buffered after reaping the child.
            let _ = timeout(EXIT_DRAIN_TIMEOUT, forward_output(&mut output, master)).await;
            status.ok()
        }
        result = forward_output(&mut output, master) => {
            if result.is_err() {
                return;
            }
            timeout(WRITE_TIMEOUT, child.wait()).await.ok().and_then(Result::ok)
        }
        () = forward_input(input, master) => return,
    };
    let code = status.map_or(1, |status| {
        status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal))
            .unwrap_or(1)
    });
    finish(&mut output, code).await;
}

async fn finish(output: &mut SplitSink<Socket, Message>, code: i32) {
    let frame = kiana_json::js_object::stringify(&json!({"type": "exit", "code": code}));
    let _ = send(output, Message::Text(frame.into())).await;
    let _ = timeout(WRITE_TIMEOUT, output.close()).await;
}

async fn forward_output(
    output: &mut SplitSink<Socket, Message>,
    master: &AsyncFd<File>,
) -> io::Result<()> {
    let mut buffer = [0; 8192];
    loop {
        let size = pty::read(master, &mut buffer).await?;
        if size == 0 {
            return Ok(());
        }
        send(output, Message::Binary(buffer[..size].to_vec().into())).await?;
    }
}

async fn send(output: &mut SplitSink<Socket, Message>, frame: Message) -> io::Result<()> {
    timeout(WRITE_TIMEOUT, output.send(frame))
        .await?
        .map_err(io::Error::other)
}

async fn forward_input(mut input: SplitStream<Socket>, master: &AsyncFd<File>) {
    while let Some(Ok(frame)) = input.next().await {
        let result = match frame {
            Message::Binary(data) => pty::write(master, &data).await,
            Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                Ok(ClientFrame::Input { data }) => pty::write(master, data.as_bytes()).await,
                Ok(ClientFrame::Resize { cols, rows }) => {
                    pty::resize(master, cols.get(), rows.get())
                }
                Ok(ClientFrame::Interrupt) => pty::signal_foreground(master, libc::SIGINT),
                Err(_) => break,
            },
            Message::Close(_) => break,
            _ => continue,
        };
        if result.is_err() {
            break;
        }
    }
}
