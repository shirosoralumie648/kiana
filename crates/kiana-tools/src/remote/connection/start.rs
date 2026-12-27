use std::process::Stdio;
use std::sync::Weak;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, Command};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior, interval_at, timeout};
use tokio_util::sync::CancellationToken;

use super::client::{Inner, Ready};
use super::session::{Outgoing, STDIN_CAPACITY, Session, now_ms};
use super::wire::{PING, STDOUT_DRAIN_GRACE, frame, read_stdout, request_frame};
use super::*;
use crate::remote::child_process::terminate_child;
use crate::remote::ssh::{SshFailure, SshOperationControl, SshProgressStage, SshTarget};
use crate::remote::ssh_diagnostics::{
    SshOperation, ssh_cancelled_message, ssh_exit_failure, ssh_spawn_message, ssh_timeout_message,
};

const START_TIMEOUT: Duration = Duration::from_secs(60);
const PING_INTERVAL: Duration = Duration::from_secs(5);
const SILENCE_LIMIT_MS: i64 = 30_000;

pub(super) struct SshStartup {
    pub(super) target: SshTarget,
    pub(super) control: SshOperationControl,
}

impl SshStartup {
    fn cancelled_error(&self) -> RemoteError {
        let message = ssh_cancelled_message(&self.target, SshOperation::StartDaemon);
        ssh_cancelled(message)
    }
}

pub(super) async fn run(
    inner: Weak<Inner>,
    options: ConnectionOptions,
    ssh: Option<Arc<SshStartup>>,
    shutdown: CancellationToken,
) -> Result<Ready, RemoteError> {
    // Isolate startup panics so callers sharing this attempt always receive a result.
    match tokio::spawn(start(inner, options, ssh, shutdown)).await {
        Ok(result) => result,
        Err(error) if error.is_panic() => Err(RemoteError::lost("kiana-env start panicked")),
        Err(_) => Err(RemoteError::lost("kiana-env start task was cancelled")),
    }
}

async fn start(
    inner: Weak<Inner>,
    options: ConnectionOptions,
    ssh: Option<Arc<SshStartup>>,
    shutdown: CancellationToken,
) -> Result<Ready, RemoteError> {
    let args = tokio::select! {
        biased;
        () = shutdown.cancelled() => return Err(closed()),
        args = arguments(options.command) => args?,
    };
    let Some((program, args)) = args.split_first() else {
        return Err(RemoteError::spawn_error("No daemon command", false));
    };
    let ssh = ssh.as_deref();
    if let Some(ssh) = ssh {
        ssh.control
            .check_cancelled()
            .map_err(|_| ssh.cancelled_error())?;
        ssh.control.emit(SshProgressStage::StartingDaemon, 0, None);
        ssh.control
            .check_cancelled()
            .map_err(|_| ssh.cancelled_error())?;
    }
    let token = random_token();
    let mut child = spawn_child(program, args, &token, ssh)?;
    let (stdin, stdin_receiver) = mpsc::channel(STDIN_CAPACITY);
    #[cfg(test)]
    test_hooks::run(&test_hooks::BEFORE_SESSION_INSTALL, program);
    let session = match inner
        .upgrade()
        .ok_or_else(closed)
        .and_then(|inner| inner.install(stdin))
    {
        Ok(session) => session,
        Err(error) => {
            let _ = terminate_child(&mut child).await;
            return Err(error);
        }
    };
    let child_stdin = child.stdin.take().expect("stdin is piped");
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    tokio::spawn(supervise(child, inner.clone(), session.clone()));
    tokio::spawn(write_stdin(
        child_stdin,
        stdin_receiver,
        inner.clone(),
        session.clone(),
    ));
    tokio::spawn(read_stderr(
        stderr,
        session.stopped.clone(),
        options.on_log.clone(),
    ));
    tokio::spawn(read_stdout(
        inner.clone(),
        session.clone(),
        stdout,
        token,
        options.on_log,
    ));
    tokio::spawn(ping(inner.clone(), session.clone()));
    match ssh {
        Some(ssh) => ssh_handshake(inner, session, ssh).await,
        None => handshake(inner, session, None).await,
    }
}

async fn arguments(command: ConnectionCommand) -> Result<Vec<String>, RemoteError> {
    match command {
        ConnectionCommand::Static(args) => Ok(args),
        ConnectionCommand::Dynamic(command) => {
            command()
                .await
                .map_err(|error| match error.downcast_ref::<SshFailure>() {
                    Some(SshFailure::Cancelled { message }) => ssh_cancelled(message.clone()),
                    _ => RemoteError::spawn_error(error.to_string(), true),
                })
        }
    }
}

fn ssh_cancelled(message: String) -> RemoteError {
    let mut fields = Json::new();
    fields.insert("code".to_owned(), Value::String("aborted".to_owned()));
    fields.insert("message".to_owned(), Value::String(message));
    RemoteError::new(fields)
}

#[expect(
    clippy::disallowed_methods,
    reason = "远程连接子进程需保留 program、参数与 stdio 语义"
)]
fn spawn_child(
    program: &str,
    args: &[String],
    token: &str,
    ssh: Option<&SshStartup>,
) -> Result<Child, RemoteError> {
    Command::new(program)
        .args(args)
        .args(["serve", "--token", token])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            let message = match ssh {
                Some(ssh) => ssh_spawn_message(&ssh.target, SshOperation::StartDaemon, &error),
                None => local_spawn_message(&error),
            };
            if crate::remote::spawn_error_is_asynchronous(&error) {
                RemoteError::spawn_error(message, true)
            } else {
                RemoteError::thrown(message)
            }
        })
}

fn local_spawn_message(error: &std::io::Error) -> String {
    use std::io::ErrorKind;

    let cause = match error.kind() {
        ErrorKind::NotFound => "The local kiana-env executable could not be found.",
        ErrorKind::PermissionDenied => "Permission was denied when starting the local executable.",
        ErrorKind::ExecutableFileBusy => "The local executable is temporarily busy.",
        ErrorKind::InvalidFilename => "The local executable path is invalid or too long.",
        ErrorKind::ArgumentListTooLong => "The local daemon command has too many argument bytes.",
        _ => "The local kiana-env executable could not be started.",
    };
    format!(
        "{cause}\nWhile running the local kiana-env serve command.\nCheck the configured executable or build it with `cargo build --release -p kiana-env`."
    )
}

async fn ssh_handshake(
    inner: Weak<Inner>,
    session: Arc<Session>,
    ssh: &SshStartup,
) -> Result<Ready, RemoteError> {
    let result = tokio::select! {
        biased;
        () = ssh.control.cancelled() => Err(ssh.cancelled_error()),
        result = handshake(inner.clone(), session.clone(), Some(ssh)) => result,
    };
    match result {
        Err(error) if error.code == "aborted" => {
            teardown(&inner, &session, error.clone());
            session.reaped.cancelled().await;
            Err(error)
        }
        Ok(ready) => {
            let emitted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ssh.control.emit(SshProgressStage::Ready, 0, None);
            }));
            if emitted.is_err() {
                let error = RemoteError::lost("The SSH progress callback panicked");
                teardown(&inner, &session, error.clone());
                return Err(error);
            }
            Ok(ready)
        }
        Err(error) => Err(error),
    }
}

async fn handshake(
    inner: Weak<Inner>,
    session: Arc<Session>,
    ssh: Option<&SshStartup>,
) -> Result<Ready, RemoteError> {
    let mut body = Json::new();
    body.insert("protocol".to_owned(), Value::from(1));
    let bytes = request_frame("hello", body, None).expect("fixed-size hello");
    let reply = inner
        .upgrade()
        .ok_or_else(closed)?
        .begin_hello(&session, bytes);
    let result = match timeout(START_TIMEOUT, reply).await {
        Ok(result) => result.and_then(|reply| hello_info(reply.json)),
        Err(_) => Err(RemoteError::lost(match ssh {
            Some(ssh) => ssh_timeout_message(
                &ssh.target,
                SshOperation::StartDaemon,
                START_TIMEOUT.as_secs() * 1000,
            ),
            None => "The local kiana-env daemon did not answer within 60 s.\nWhile waiting for kiana-env serve to initialize.\nCheck the daemon's startup with `kiana-env --help`.".to_owned(),
        })),
    };
    match result {
        Ok(info) => Ok(Ready { info, session }),
        Err(error) => {
            let error = start_failure(&session, error, ssh);
            teardown(&inner, &session, error.clone());
            Err(error)
        }
    }
}

fn hello_info(json: Json) -> Result<RemoteInfo, RemoteError> {
    let protocol = json.get("protocol");
    if !matches!(protocol, Some(Value::Number(number)) if number.as_f64() == Some(1.0)) {
        return Err(RemoteError::lost(format!(
            "Unsupported protocol {}",
            crate::remote::js_string_of(protocol)
        )));
    }
    serde_json::from_value(Value::Object(json))
        .map_err(|error| RemoteError::lost(error.to_string()))
}

fn start_failure(session: &Session, error: RemoteError, ssh: Option<&SshStartup>) -> RemoteError {
    if error.message() != "kiana-env connection lost" || !is_connection_lost(&error) {
        return error;
    }
    if let Some(reason) = lock(&session.failure).as_ref()
        && reason.message() != error.message()
    {
        return reason.clone();
    }
    if let Some(exit_code) = *lock(&session.exit_code) {
        let message = match ssh {
            Some(ssh) => {
                ssh_exit_failure(&ssh.target, SshOperation::StartDaemon, exit_code, "").to_string()
            }
            None => {
                let cause = match exit_code {
                    Some(code) => format!("The local kiana-env daemon exited with code {code} before it was ready."),
                    None => "The local kiana-env daemon stopped without an exit status before it was ready.".to_owned(),
                };
                format!(
                    "{cause}\nWhile waiting for kiana-env serve to initialize.\nCheck the daemon's startup with `kiana-env --help`."
                )
            }
        };
        return RemoteError::lost(message);
    }
    error
}

async fn supervise(mut child: Child, inner: Weak<Inner>, session: Arc<Session>) {
    let status = tokio::select! {
        status = child.wait() => status,
        () = session.stopped.cancelled() => terminate_child(&mut child).await,
    };
    *lock(&session.exit_code) = Some(status.ok().and_then(|status| status.code()));
    session.reaped.cancel();
    // Give the reader a short chance to dispatch bytes already written before the child exited.
    if timeout(STDOUT_DRAIN_GRACE, session.stopped.cancelled())
        .await
        .is_err()
    {
        teardown(&inner, &session, lost());
    }
}

async fn write_stdin(
    mut stdin: ChildStdin,
    mut receiver: mpsc::Receiver<Outgoing>,
    inner: Weak<Inner>,
    session: Arc<Session>,
) {
    let write = async {
        while let Some(frame) = receiver.recv().await {
            stdin.write_all(&frame.bytes).await?;
        }
        Ok::<(), std::io::Error>(())
    };
    let result = tokio::select! {
        biased;
        () = session.stopped.cancelled() => return,
        result = write => result,
    };
    if result.is_err() {
        if !session.hello_received.load(Ordering::Acquire) {
            let _ = timeout(STDOUT_DRAIN_GRACE, session.reaped.cancelled()).await;
        }
        teardown(&inner, &session, lost());
    }
}

async fn read_stderr(
    mut stderr: ChildStderr,
    stopped: CancellationToken,
    log: Option<LogCallback>,
) {
    let read = async {
        let mut chunk = vec![0u8; 16 * 1024];
        while let Ok(read) = stderr.read(&mut chunk).await {
            if read == 0 {
                break;
            }
            if let Some(log) = &log {
                log(&crate::remote::decode_utf8_lossy(&chunk[..read]));
            }
        }
    };
    tokio::select! {
        biased;
        () = stopped.cancelled() => {}
        () = read => {}
    }
}

async fn ping(inner: Weak<Inner>, session: Arc<Session>) {
    let mut interval = interval_at(Instant::now() + PING_INTERVAL, PING_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = session.stopped.cancelled() => return,
            _ = interval.tick() => {}
        }
        if !session.read_backpressure.load(Ordering::Acquire)
            && now_ms() - session.last_seen.load(Ordering::Relaxed) > SILENCE_LIMIT_MS
        {
            teardown(
                &inner,
                &session,
                RemoteError::lost("kiana-env connection timed out"),
            );
            return;
        }
        session.ping(frame(PING, 0, Json::new(), &[]).expect("fixed-size ping"));
    }
}

fn teardown(inner: &Weak<Inner>, session: &Arc<Session>, error: RemoteError) {
    if let Some(inner) = inner.upgrade() {
        inner.teardown(session, error);
    } else {
        session.stop(error);
    }
}

pub(super) fn random_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the operating system provides random bytes");
    hex::encode(bytes)
}
