//! Agent Client Protocol over newline-delimited JSON-RPC.
//!
//! The host supplies both streams and a factory for fresh, workspace-scoped
//! sessions. The adapter installs its permission handler on each owned session
//! and disposes those sessions when the connection closes.

mod projection;
mod projection_diffs;
mod session;
mod turn;
mod wire;

use std::{future::Future, path::PathBuf};

use agent_client_protocol::{
    Agent, Builder, Client, ConnectionTo, Dispatch, Error, HandleDispatchFrom, Handled, Lines,
    Result,
};
use kiana_session::agent_session::AgentSession;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::mpsc,
    task::LocalSet,
};
use tokio_util::sync::CancellationToken;

/// Runs ACP v1 or negotiated v2 on injected stdio streams.
///
/// Supply a factory that validates project trust and constructs a fresh session
/// for each requested absolute working directory. This future installs no
/// process-wide signal handlers or output redirection.
pub async fn run_acp_stdio<R, W, F, Fut>(
    input: R,
    output: W,
    cancel: CancellationToken,
    create_session: F,
) -> Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    F: Fn(PathBuf) -> Fut,
    Fut: Future<Output = std::result::Result<AgentSession, String>> + 'static,
{
    let (commands, receiver) = mpsc::channel(64);
    let connection = Builder::new(Agent)
        .name("kiana")
        .with_handler(AcpDispatch(commands))
        .connect_to(stdio_lines(input, output));
    LocalSet::new()
        .run_until(async {
            tokio::select! {
                result = connection => result,
                () = cancel.cancelled() => Ok(()),
                result = session::run(receiver, &create_session) => result,
            }
        })
        .await
}

fn stdio_lines<R, W>(
    input: R,
    output: W,
) -> Lines<
    impl futures::Sink<String, Error = std::io::Error> + Send + 'static,
    impl futures::Stream<Item = std::io::Result<String>> + Send + 'static,
>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let input =
        futures::stream::try_unfold(BufReader::new(input).lines(), |mut input| async move {
            Ok(input.next_line().await?.map(|line| (line, input)))
        });
    let output = futures::sink::unfold(output, |mut output, line: String| async move {
        output.write_all(line.as_bytes()).await?;
        output.write_all(b"\n").await?;
        output.flush().await?;
        Ok(output)
    });
    Lines::new(output, input)
}

struct AcpDispatch(mpsc::Sender<session::Command>);

impl HandleDispatchFrom<Client> for AcpDispatch {
    async fn handle_dispatch_from(
        &mut self,
        message: Dispatch,
        connection: ConnectionTo<Client>,
    ) -> Result<Handled<Dispatch>> {
        match message {
            Dispatch::Request(message, response) => {
                let command = session::Command::Request(Box::new(session::IncomingRequest {
                    message,
                    response,
                    connection,
                }));
                if let Err(mpsc::error::TrySendError::Full(session::Command::Request(request))) =
                    self.0.try_send(command)
                {
                    request
                        .response
                        .respond_with_error(Error::request_cancelled().data("ACP queue full"))?;
                }
                Ok(Handled::Yes)
            }
            Dispatch::Notification(message) if message.method() == "session/cancel" => {
                if let Ok(request) = wire::parse::<wire::SessionTarget>(message.params) {
                    let _ = self
                        .0
                        .send(session::Command::Cancel(request.session_id))
                        .await;
                }
                Ok(Handled::Yes)
            }
            message => Ok(Handled::No {
                message,
                retry: false,
            }),
        }
    }

    fn describe_chain(&self) -> impl std::fmt::Debug {
        "Kiana ACP adapter"
    }
}
