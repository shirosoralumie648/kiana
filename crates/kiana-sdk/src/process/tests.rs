//! Child process transport and shutdown tests.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};

use super::supervisor::{PipeReaders, StderrTail, supervise};
use super::*;

struct BrokenStdout;

impl AsyncRead for BrokenStdout {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Poll::Ready(Err(io::Error::other("injected pipe error")))
    }
}

#[tokio::test]
async fn stdout_io_error_notifies_query_and_control_and_triggers_reaping() {
    let (transport, mut writer, _startup_rx) =
        Transport::new_pair(Duration::from_secs(5), CancellationToken::new());
    let query = transport.query("query".into(), None);
    let write = async {
        let Outgoing { written, .. } = writer.recv().await.unwrap();
        written.unwrap().send(()).unwrap();
    };
    let (query, ()) = tokio::join!(query, write);
    let mut query = query.unwrap();
    let control = transport.request(ControlRequestPayload::Interrupt).unwrap();

    let stop = CancellationToken::new();
    let reaped = CancellationToken::new();
    let kill = CancellationToken::new();
    let (exit, mut exit_status) = watch::channel(None);
    let readers = PipeReaders {
        stdout: tokio::spawn(read_stdout(
            BrokenStdout,
            transport.clone(),
            PermissionCallbacks::new(None),
            ToolCallbacks::new(Vec::new()),
            stop.clone(),
        )),
        stderr: tokio::spawn(async { Ok(()) }),
        stderr_tail: Arc::new(Mutex::new(StderrTail::new())),
        stop,
    };
    let watcher = tokio::spawn(supervise(
        {
            let kill = kill.clone();
            async move {
                kill.cancelled().await;
                Err(io::Error::other("injected wait error"))
            }
        },
        readers,
        transport.routes.clone(),
        reaped.clone(),
        kill.clone(),
        exit,
    ));
    timeout(Duration::from_secs(2), async {
        assert!(matches!(query.result().await, Err(error) if is_stdout_error(&error)));
        assert!(matches!(control.wait().await, Err(error) if is_stdout_error(&error)));
        let status = exit_status.wait_for(Option::is_some).await.unwrap();
        assert!(matches!(&*status, Some(Err(error)) if is_stdout_error(error)));
        drop(status);
        watcher.await.unwrap();
        assert!(kill.is_cancelled());
        assert!(reaped.is_cancelled());
    })
    .await
    .unwrap();
}

fn is_stdout_error(error: &SdkError) -> bool {
    matches!(error, SdkError::Io(io_error)
        if io_error.to_string() == "reading Kiana stdout: injected pipe error")
}
