use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::future::{Future, poll_fn};
use std::io::{self, BufRead, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_rpc_print::RawStdout;
use kiana_rpc_print::rpc_mode::run_rpc_mode_with_token;
use kiana_session::agent_session_runtime::{
    AgentSessionRuntime, AgentSessionRuntimeError, CreateAgentSessionRuntimeFactory,
    CreateAgentSessionRuntimeOptions, CreateAgentSessionRuntimeResult,
    create_agent_session_runtime,
};
use kiana_session::agent_session_services::{
    CreateAgentSessionFromServicesOptions, CreateAgentSessionServicesOptions,
    create_agent_session_from_services, create_agent_session_services,
};
use kiana_session_core::session_manager::SessionManager;
use kiana_session_core::session_writer_lease::{SessionWriterLease, SessionWriterLeaseError};
use kiana_session_core::work_protocol::TRANSPORT_VERSION;
use kiana_session_core::work_protocol::envelope::{ErrorResponse, Frame, Request, ResultResponse};
use kiana_session_core::work_protocol::errors::{ErrorCode, ProtocolError};
use kiana_session_core::work_protocol::framing::{MAX_LINE_BYTES, encode_frame};
use kiana_session_core::work_protocol::hello::Limits;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::unix::pipe;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::cli::Options;
use crate::logging::Diagnostics;

// Leave time in the five-second shutdown window to close diagnostics and reap children.
const RPC_SHUTDOWN: Duration = Duration::from_millis(4400);
const LOG_FLUSH: Duration = Duration::from_millis(100);

pub(crate) fn run(options: Options) -> u8 {
    let token = std::env::var(&options.token_env)
        .ok()
        .filter(|token| !token.is_empty());
    let Ok(stderr) = duplicate(libc::STDERR_FILENO) else {
        return 1;
    };
    let token = match token.map_or_else(random_token, Ok) {
        Ok(token) => token,
        Err(error) => {
            Diagnostics::new(stderr, None).write(&format!("cannot generate host token: {error}"));
            return 1;
        }
    };
    let diagnostics = Diagnostics::new(stderr, Some(&token));
    diagnostics.install_panic_hook();
    match run_host(options, token, &diagnostics) {
        Ok(code) => code,
        Err(error) => {
            diagnostics.write(&error.to_string());
            1
        }
    }
}

#[derive(Default)]
struct HostResources {
    lease: Option<SessionWriterLease>,
    console: Option<Console>,
    signals: Option<ShutdownSignals>,
}

fn run_host(options: Options, token: String, diagnostics: &Arc<Diagnostics>) -> io::Result<u8> {
    let mut resources = HostResources::default();
    let mut group = ProcessGroup::isolate()?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = tokio::task::LocalSet::new();
    let result = local.block_on(
        &runtime,
        supervise(options, token, diagnostics, &mut resources),
    );
    if let Err(error) = &result {
        diagnostics.write(&error.to_string());
    }
    drop(local);
    group.reap();
    drop(resources.console.take());
    runtime.block_on(diagnostics.flush(LOG_FLUSH));
    drop(resources.lease.take());
    // Tokio's blocking reader for inherited stdin can remain blocked after a signal.
    runtime.shutdown_background();
    Ok(result.unwrap_or(1))
}

async fn supervise(
    options: Options,
    token: String,
    diagnostics: &Arc<Diagnostics>,
    resources: &mut HostResources,
) -> io::Result<u8> {
    let signals = resources.signals.insert(ShutdownSignals::install()?);
    let term_action = signals.action;
    let signal = signals.reader.read_u8();
    tokio::pin!(signal);

    let session = std::path::absolute(options.session)?;
    let parent = session
        .parent()
        .filter(|_| session.file_name().is_some())
        .ok_or_else(|| io::Error::other("invalid session path"))?;
    fs::create_dir_all(parent)?;
    let lease = match SessionWriterLease::acquire(&session) {
        Ok(lease) => lease,
        Err(error @ SessionWriterLeaseError::Busy { .. }) => {
            diagnostics.write(&format!("{}: {error}", ErrorCode::SessionBusy));
            return Ok(4);
        }
        Err(error) => return Err(io::Error::other(error)),
    };

    let lock_path = lease.lock_path().to_path_buf();
    resources.lease = Some(lease);
    if let Some(log) = options.log {
        match check_log_path(&log, &session, &lock_path)
            .and_then(|()| diagnostics.start_file_log(log))
        {
            Ok(()) => {}
            Err(error) => diagnostics.write(&format!("cannot use host log: {error}")),
        }
    }

    let cwd = fs::canonicalize(options.cwd.as_deref().unwrap_or(parent))?;
    if !cwd.is_dir() {
        return Err(io::Error::other("working directory must be a directory"));
    }
    let input = duplicate(libc::STDIN_FILENO)?;
    let rpc_output = duplicate(libc::STDOUT_FILENO)?;
    resources.console = Some(redirect_console(diagnostics)?);
    kiana_core::output_guard::take_over_stdout();

    let cancel = CancellationToken::new();
    let session_runtime = tokio::select! {
        biased;
        code = &mut signal => {
            cancel.cancel();
            return code;
        }
        result = open_runtime(&session, &cwd, diagnostics) => result?,
    };
    let (client_input, rpc_input) = pipe::pipe()?;
    // The RPC entry uses Tokio's blocking stdin reader; only the transport side is nonblocking.
    let rpc_input = rpc_input.into_blocking_fd()?;
    replace_fd(rpc_input.as_raw_fd(), libc::STDIN_FILENO)?;
    drop(rpc_input);

    let output = Arc::new(ProtocolOutput::new(
        rpc_output,
        cancel.clone(),
        token.clone(),
    )?);
    let mut rpc_future = Box::pin(run_rpc_mode_with_token(
        session_runtime,
        output.clone(),
        Some(token),
    ));
    let mut restored_term = false;
    let mut rpc = Box::pin(poll_fn(|cx| {
        let result = rpc_future.as_mut().poll(cx);
        // The legacy RPC entry briefly installs its own SIGTERM handler. Keep the
        // host's handler once RPC has registered, so all exits share the same deadline.
        if !restored_term
            && let Ok(current) = sigterm_action()
            && current.sa_sigaction != term_action.sa_sigaction
        {
            restored_term = change_signal_action(libc::SIGTERM, &term_action).is_ok();
        }
        result
    }));
    let mut ingress = Box::pin(forward_input(
        input,
        client_input,
        output.clone(),
        cancel.child_token(),
    ));
    let (code, rpc_finished) = tokio::select! {
        biased;
        code = &mut signal => (code?, false),
        () = cancel.cancelled() => (0, false),
        result = &mut ingress => {
            if let Err(error) = result {
                diagnostics.write(&format!("host input closed: {error}"));
            }
            (0, false)
        }
        code = &mut rpc => (u8::try_from(code).unwrap_or(1), true),
    };
    cancel.cancel();
    // Closing the bridge interrupts RPC input and lets RpcServer dispose its session.
    drop(ingress);
    let deadline = Instant::now() + RPC_SHUTDOWN;
    if !rpc_finished && tokio::time::timeout_at(deadline, &mut rpc).await.is_err() {
        diagnostics.write("RPC shutdown timed out");
    }
    drop(rpc);
    drop(rpc_future);
    let _ = tokio::time::timeout_at(deadline, output.flush()).await;
    Ok(code)
}

fn random_token() -> io::Result<String> {
    let mut bytes = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(token, "{byte:02x}").expect("writing to String succeeds");
    }
    Ok(token)
}

fn check_log_path(log: &Path, session: &Path, lock: &Path) -> io::Result<()> {
    fn resolved(path: &Path) -> io::Result<PathBuf> {
        let path = std::path::absolute(path)?;
        if let Ok(canonical) = path.canonicalize() {
            return Ok(canonical);
        }
        let Some((parent, name)) = path.parent().zip(path.file_name()) else {
            return Ok(path);
        };
        Ok(parent
            .canonicalize()
            .map_or(path.clone(), |parent| parent.join(name)))
    }

    let session = resolved(session)?;
    for index in 0..3 {
        let path = if index == 0 {
            log.to_path_buf()
        } else {
            kiana_config::logging::rotated_path(log, index)
        };
        let path = resolved(&path)?;
        for protected in [&*session, lock] {
            let same_inode = fs::metadata(&path)
                .ok()
                .zip(fs::metadata(protected).ok())
                .is_some_and(|(a, b)| a.dev() == b.dev() && a.ino() == b.ino());
            if path == protected || same_inode {
                return Err(io::Error::other(
                    "host log overlaps the session or its lease",
                ));
            }
        }
    }
    Ok(())
}

async fn open_runtime(
    session: &Path,
    cwd: &Path,
    diagnostics: &Diagnostics,
) -> io::Result<AgentSessionRuntime> {
    let path = session
        .to_str()
        .ok_or_else(|| io::Error::other("session path must be UTF-8"))?;
    let cwd = cwd
        .to_str()
        .ok_or_else(|| io::Error::other("working directory must be UTF-8"))?;
    match fs::metadata(session) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(io::Error::other(format!(
                "session is not a regular file: {path}"
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(session)?;
        }
        Err(error) => return Err(error),
    }
    let manager = SessionManager::open(path, None, Some(cwd)).map_err(io::Error::other)?;
    let agent_dir_path = kiana_core::config::get_agent_dir();
    kiana_coding_agent::protocol_cli::migrate_if_present(&agent_dir_path)
        .map_err(io::Error::other)?;
    let agent_dir = agent_dir_path.to_string_lossy().into_owned();
    #[allow(clippy::arc_with_non_send_sync)]
    let factory: CreateAgentSessionRuntimeFactory = Arc::new(|options| {
        Box::pin(async move {
            let mut service_options = CreateAgentSessionServicesOptions {
                cwd: options.cwd,
                agent_dir: Some(options.agent_dir),
                ..Default::default()
            };
            // This binary has no ExtensionHost dependency. Avoid loading JS extensions
            // without their thread-local engine and keep resource resolution offline.
            service_options
                .resource_loader_options
                .get_or_insert_default()
                .no_extensions = true;
            let services = create_agent_session_services(service_options)
                .await
                .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
            let result =
                create_agent_session_from_services(CreateAgentSessionFromServicesOptions {
                    services: services.clone(),
                    session_manager: options.session_manager,
                    session_start_event: options.session_start_event,
                    model: None,
                    thinking_level: None,
                    scoped_models: Vec::new(),
                    tools: None,
                    exclude_tools: None,
                    no_tools: None,
                    custom_tools: Vec::new(),
                    loop_guard: None,
                    budget_config: None,
                    budget_overrides: None,
                    loop_guard_overrides: None,
                })
                .await
                .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
            Ok(CreateAgentSessionRuntimeResult {
                session: result.session,
                extensions_result: result.extensions_result,
                model_fallback_message: result.model_fallback_message,
                diagnostics: services.diagnostics.clone(),
                services,
            })
        })
    });
    let runtime = create_agent_session_runtime(
        factory,
        CreateAgentSessionRuntimeOptions {
            cwd: cwd.to_owned(),
            agent_dir,
            session_manager: manager,
            session_start_event: None,
        },
    )
    .await
    .map_err(io::Error::other)?;
    for diagnostic in runtime.diagnostics() {
        diagnostics.write(&diagnostic.message);
    }
    Ok(runtime)
}

async fn forward_input(
    input: File,
    mut rpc: pipe::Sender,
    output: Arc<ProtocolOutput>,
    cancel: CancellationToken,
) -> io::Result<()> {
    let mut reader = tokio::io::BufReader::new(tokio::fs::File::from_std(input));
    let mut line = Vec::new();
    loop {
        let mut bounded = (&mut reader).take((MAX_LINE_BYTES + 2) as u64);
        let len = tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(()),
            len = bounded.read_until(b'\n', &mut line) => len?,
        };
        if len == 0 {
            return Ok(());
        }
        let raw = line.strip_suffix(b"\n");
        let bytes = raw.unwrap_or(&line);
        let overlong = bytes.strip_suffix(b"\r").unwrap_or(bytes).len() > MAX_LINE_BYTES;
        if overlong {
            output.started.store(true, Ordering::Release);
            output.write_frame(&json!({"v": TRANSPORT_VERSION, "id": null,
                "error": ProtocolError::new(ErrorCode::LineTooLong)}));
            return Ok(());
        }
        let Some(raw) = raw else {
            return Ok(());
        };
        if raw.iter().all(u8::is_ascii_whitespace) {
            line.clear();
            continue;
        }
        output.started.store(true, Ordering::Release);

        let request = serde_json::from_slice::<Value>(raw)
            .ok()
            .filter(|value| matches!(value["method"].as_str(), Some("hello" | "shutdown")))
            .and_then(|value| match Frame::decode(value) {
                Ok(Frame::Request(request)) => Some(request),
                _ => None,
            });
        if let Some(request) = request
            .as_ref()
            .filter(|request| request.method == "shutdown")
        {
            output.write_frame(&ResultResponse {
                v: TRANSPORT_VERSION,
                id: request.id.clone(),
                result: json!({"accepted": true}),
            });
            return Ok(());
        }
        let hello = request.map(|request| output.track_hello(request));
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(()),
            result = rpc.write_all(&line) => result?,
        }
        if let Some(hello) = hello {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(()),
                _ = tokio::time::timeout(Duration::from_secs(1), hello) => {}
            }
        }
        line.clear();
    }
}

struct ProtocolOutput {
    started: AtomicBool,
    queue: mpsc::Sender<WriteRecord>,
    cancel: CancellationToken,
    pending: Mutex<Option<(Request, oneshot::Sender<()>)>>,
    legacy_hello: AtomicBool,
    token: String,
}

enum WriteRecord {
    Line(String),
    Flush(oneshot::Sender<()>),
}

impl ProtocolOutput {
    fn new(mut pipe: File, cancel: CancellationToken, token: String) -> io::Result<Self> {
        let (queue, mut receiver) = mpsc::channel(64);
        let output_cancel = cancel.clone();
        std::thread::Builder::new()
            .name("host-protocol".into())
            .spawn(move || {
                while let Some(record) = receiver.blocking_recv() {
                    match record {
                        WriteRecord::Line(line) => {
                            if pipe.write_all(line.as_bytes()).is_err() {
                                output_cancel.cancel();
                                return;
                            }
                        }
                        WriteRecord::Flush(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            })?;
        Ok(Self {
            started: AtomicBool::new(false),
            queue,
            cancel,
            pending: Mutex::new(None),
            legacy_hello: AtomicBool::new(false),
            token,
        })
    }

    fn enqueue(&self, line: String) {
        if self.queue.try_send(WriteRecord::Line(line)).is_err() {
            self.cancel.cancel();
        }
    }

    fn write_frame(&self, frame: &impl serde::Serialize) {
        if let Ok(line) = encode_frame(frame) {
            self.enqueue(line);
        }
    }

    fn track_hello(&self, request: Request) -> oneshot::Receiver<()> {
        let (done, waiting) = oneshot::channel();
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some((request, done));
        waiting
    }

    fn fallback_hello(&self, request: Request) {
        let invalid_token = request.params.get("token").is_some_and(|token| {
            !token.is_null()
                && !token
                    .as_str()
                    .is_some_and(|token| token_eq(token, &self.token))
        });
        let incompatible = request.params.get("protocol").is_some_and(|range| {
            !matches!(
                (range["min"].as_u64(), range["max"].as_u64()),
                (Some(1), Some(1..))
            )
        });
        let error = if invalid_token {
            Some(ErrorCode::TokenInvalid)
        } else if incompatible {
            Some(ErrorCode::ProtocolVersion)
        } else if self.legacy_hello.swap(true, Ordering::AcqRel) {
            Some(ErrorCode::AlreadyInitialized)
        } else {
            None
        };
        if let Some(error) = error {
            self.write_frame(&ErrorResponse {
                v: TRANSPORT_VERSION,
                id: request.id,
                error: ProtocolError::new(error),
            });
            return;
        }
        let limits = Limits::default();
        self.write_frame(&ResultResponse {
            v: TRANSPORT_VERSION,
            id: request.id,
            result: json!({
                "protocol": TRANSPORT_VERSION,
                "server": {"name": "kiana-host", "version": env!("CARGO_PKG_VERSION"), "build": ""},
                "limits": {"max_line_bytes": limits.max_line_bytes, "max_in_flight": limits.max_in_flight,
                    "heartbeat_ms": limits.heartbeat_ms, "approval_ttl_ms": limits.approval_ttl_ms.default},
                "schema_version": TRANSPORT_VERSION,
                "legacy_projection": true
            }),
        });
    }
}

fn token_eq(provided: &str, expected: &str) -> bool {
    provided.len() == expected.len()
        && provided
            .bytes()
            .zip(expected.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

impl RawStdout for ProtocolOutput {
    fn write_raw(&self, text: &str) {
        if !self.started.load(Ordering::Acquire) || text.is_empty() {
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((request, _)) = pending.as_ref()
            && let Ok(response) = serde_json::from_str::<Value>(text)
            && response["id"].as_str() == Some(request.id.as_str())
            && (response["v"] == TRANSPORT_VERSION || response["type"] == "response")
        {
            let (request, done) = pending.take().expect("matching hello");
            drop(pending);
            // Only the legacy dispatcher's exact unknown-command reply needs translation.
            if response["type"] == "response"
                && response["success"] == false
                && response["error"] == "Unknown command: undefined"
            {
                self.fallback_hello(request);
            } else {
                self.enqueue(text.to_owned());
            }
            let _ = done.send(());
        } else {
            self.enqueue(text.to_owned());
        }
    }

    fn wait_for_backpressure(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.flush()
    }

    fn flush(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            let (done, flushed) = oneshot::channel();
            if self.queue.send(WriteRecord::Flush(done)).await.is_ok() {
                let _ = flushed.await;
            }
        })
    }

    fn take_over(&self) {
        kiana_core::output_guard::take_over_stdout();
    }
}

fn duplicate(fd: RawFd) -> io::Result<File> {
    // SAFETY: fcntl returns a new descriptor on success, which File then owns.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(copy) })
}

fn replace_fd(from: RawFd, to: RawFd) -> io::Result<()> {
    // SAFETY: the caller owns from and is replacing one of the standard descriptors.
    if unsafe { libc::dup2(from, to) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

static SIGNAL_WRITER: AtomicI32 = AtomicI32::new(-1);

extern "C" fn wake_for_signal(signal: libc::c_int) {
    let fd = SIGNAL_WRITER.load(Ordering::Relaxed);
    if fd >= 0 {
        let code: u8 = if signal == libc::SIGTERM { 143 } else { 130 };
        // SAFETY: write is async-signal-safe. The nonblocking pipe accepts a single byte.
        unsafe { libc::write(fd, std::ptr::from_ref(&code).cast(), 1) };
    }
}

struct ShutdownSignals {
    reader: pipe::Receiver,
    _writer: pipe::Sender,
    action: libc::sigaction,
    previous_term: libc::sigaction,
    previous_interrupt: libc::sigaction,
}

impl ShutdownSignals {
    fn install() -> io::Result<Self> {
        let (writer, reader) = pipe::pipe()?;
        // SAFETY: sigaction is a C struct. Initialize the flag, mask, and handler below.
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = wake_for_signal as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        // SAFETY: the destination is a valid signal mask.
        unsafe { libc::sigemptyset(&mut action.sa_mask) };

        SIGNAL_WRITER.store(writer.as_raw_fd(), Ordering::Relaxed);
        let installed = (|| {
            let previous_term = change_signal_action(libc::SIGTERM, &action)?;
            match change_signal_action(libc::SIGINT, &action) {
                Ok(previous_interrupt) => Ok((previous_term, previous_interrupt)),
                Err(error) => {
                    let _ = change_signal_action(libc::SIGTERM, &previous_term);
                    Err(error)
                }
            }
        })();
        let (previous_term, previous_interrupt) = installed.inspect_err(|_| {
            SIGNAL_WRITER.store(-1, Ordering::Relaxed);
        })?;
        Ok(Self {
            reader,
            _writer: writer,
            action,
            previous_term,
            previous_interrupt,
        })
    }
}

impl Drop for ShutdownSignals {
    fn drop(&mut self) {
        let _ = change_signal_action(libc::SIGTERM, &self.previous_term);
        let _ = change_signal_action(libc::SIGINT, &self.previous_interrupt);
        SIGNAL_WRITER.store(-1, Ordering::Relaxed);
    }
}

fn change_signal_action(
    signal: libc::c_int,
    action: &libc::sigaction,
) -> io::Result<libc::sigaction> {
    let mut previous = std::mem::MaybeUninit::uninit();
    // SAFETY: sigaction initializes previous on success.
    if unsafe { libc::sigaction(signal, action, previous.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { previous.assume_init() })
}

fn sigterm_action() -> io::Result<libc::sigaction> {
    let mut action = std::mem::MaybeUninit::uninit();
    // SAFETY: sigaction initializes action on success.
    if unsafe { libc::sigaction(libc::SIGTERM, std::ptr::null(), action.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { action.assume_init() })
}

struct Console {
    drained: oneshot::Receiver<()>,
}

impl Drop for Console {
    fn drop(&mut self) {
        if let Ok(null) = File::options().write(true).open("/dev/null") {
            let _ = replace_fd(null.as_raw_fd(), libc::STDOUT_FILENO);
            let _ = replace_fd(null.as_raw_fd(), libc::STDERR_FILENO);
        }
        let deadline = std::time::Instant::now() + LOG_FLUSH;
        while matches!(
            self.drained.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ) && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn redirect_console(diagnostics: &Arc<Diagnostics>) -> io::Result<Console> {
    let (reader, writer) = io::pipe()?;
    let diagnostics = Arc::clone(diagnostics);
    let (done, drained) = oneshot::channel();
    std::thread::Builder::new()
        .name("host-console".into())
        .spawn(move || {
            let mut reader = io::BufReader::new(reader);
            let mut line = Vec::new();
            while let Ok(len) = reader.by_ref().take(64 * 1024).read_until(b'\n', &mut line) {
                if len == 0 {
                    break;
                }
                if len < 64 * 1024 || line.ends_with(b"\n") {
                    diagnostics.write(&String::from_utf8_lossy(&line));
                } else {
                    diagnostics.write("oversized console record discarded");
                    if reader.skip_until(b'\n').is_err() {
                        break;
                    }
                }
                line.clear();
            }
            let _ = done.send(());
        })?;
    replace_fd(writer.as_raw_fd(), libc::STDOUT_FILENO)?;
    replace_fd(writer.as_raw_fd(), libc::STDERR_FILENO)?;
    Ok(Console { drained })
}

struct ProcessGroup {
    reaped: bool,
}

impl ProcessGroup {
    fn isolate() -> io::Result<Self> {
        // SAFETY: these calls only query or change this process's session and group.
        unsafe {
            if libc::setsid() < 0 && libc::getpgrp() != libc::getpid() {
                return Err(io::Error::last_os_error());
            }
        }
        #[cfg(target_os = "linux")]
        // SAFETY: subreaper status applies only to this process and its descendants.
        if unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { reaped: false })
    }

    fn reap(&mut self) {
        if std::mem::replace(&mut self.reaped, true) {
            return;
        }
        kiana_core::shell::kill_tracked_detached_children();
        #[cfg(target_os = "linux")]
        {
            let deadline = std::time::Instant::now() + Duration::from_millis(200);
            loop {
                let children: Vec<libc::pid_t> = fs::read_dir("/proc/self/task")
                    .into_iter()
                    .flatten()
                    .filter_map(Result::ok)
                    .filter_map(|task| fs::read_to_string(task.path().join("children")).ok())
                    .flat_map(|list| {
                        list.split_whitespace()
                            .filter_map(|pid| pid.parse().ok())
                            .collect::<Vec<_>>()
                    })
                    .collect();
                for child in children {
                    // SAFETY: these PIDs are children of this host. Kill before reaping so
                    // an adopted child cannot be mistaken for a recycled PID.
                    unsafe { libc::kill(child, libc::SIGKILL) };
                }
                // SAFETY: waitpid only reaps this process's own children.
                let child = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
                if child < 0 || std::time::Instant::now() >= deadline {
                    break;
                }
                if child == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        // SAFETY: the host is in its own group. Ignore its own cleanup signal.
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
            libc::killpg(libc::getpgrp(), libc::SIGTERM);
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.reap();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::{Duration, ProcessGroup};
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    #[test]
    fn isolated_process_group_reaps_a_detached_descendant() {
        const PROBE: &str = "KIANA_TEST_HOST_GROUP_CHILD";
        if std::env::var_os(PROBE).is_none() {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "lifecycle::tests::isolated_process_group_reaps_a_detached_descendant",
                ])
                .env(PROBE, "1")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            return;
        }
        let mut group = ProcessGroup::isolate().unwrap();
        let mut child = Command::new("sh")
            .args(["-c", "setsid sleep 30 & echo $!; wait"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut pid = String::new();
        output.read_line(&mut pid).unwrap();
        let pid: libc::pid_t = pid.trim().parse().unwrap();
        // Give the new child time to move into a distinct session if it has not yet.
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        // SAFETY: getsid only queries the test child's process attributes.
        while unsafe { libc::getsid(pid) } != pid && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        // SAFETY: the PID came from the isolated test process's own child.
        let detached = unsafe { libc::getsid(pid) } == pid;
        group.reap();
        let _ = child.wait();
        // SAFETY: signal zero checks whether the test descendant still exists.
        let found = unsafe { libc::kill(pid, 0) };
        assert!(detached);
        assert_eq!(found, -1, "detached process {pid} survived host cleanup");
    }
}
