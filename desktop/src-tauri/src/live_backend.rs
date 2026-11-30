use std::{
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use kiana_desktop_core::{
    ForegroundSnapshot, HostLink, HostLinkError, SidecarConfig, SidecarFailure, SidecarState,
    SidecarStatus, SidecarSupervisor, redact,
};
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION, TRANSPORT_VERSION,
    errors::{ErrorCode, ProtocolError},
};
use serde_json::{Map, Value, json};
use tokio::{
    runtime::{Builder as RuntimeBuilder, Runtime},
    sync::{Notify, mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::commands::Backend;

pub const HOST_BIN_ENV: &str = "KIANA_DESKTOP_HOST_BIN";
pub const SESSION_PATH_ENV: &str = "KIANA_DESKTOP_SESSION";
pub const WORKSPACE_PATH_ENV: &str = "KIANA_DESKTOP_WORKSPACE";

const READY_WAIT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const RESTART_READY_WAIT: Duration = Duration::from_secs(5);
const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_LOG_LINES: usize = 1000;

pub type EventSink = Arc<dyn Fn(Value) + Send + Sync>;
pub type EvidenceOpener = Arc<dyn Fn(&Path) -> Result<(), ProtocolError> + Send + Sync>;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HostLaunchOptions {
    pub host_bin: Option<PathBuf>,
    pub session: Option<PathBuf>,
    pub workspace: Option<PathBuf>,
    pub locale: Option<String>,
}

impl HostLaunchOptions {
    pub fn into_config_and_workspace(self) -> Result<(SidecarConfig, PathBuf), String> {
        let binary = resolve_host_binary(self.host_bin.as_deref())?;
        let session = resolve_session_path(self.session.as_deref())?;
        let workspace = resolve_workspace_path(self.workspace.as_deref())?;
        let mut config = SidecarConfig::new(binary, session);
        if let Some(locale) = self.locale.filter(|value| !value.trim().is_empty()) {
            config.locale = locale;
        }
        Ok((config, workspace))
    }
}

pub fn resolve_host_binary(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = explicit.filter(|path| !path.as_os_str().is_empty()) {
        return existing_file(path)
            .ok_or_else(|| format!("host binary not found: {}", path.display()));
    }
    if let Some(env_path) = env_path(HOST_BIN_ENV) {
        return existing_file(&env_path)
            .ok_or_else(|| format!("{HOST_BIN_ENV} not found: {}", env_path.display()));
    }
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let plain = format!("kiana-host{ext}");
    let target = option_env!("KIANA_DESKTOP_TARGET").filter(|value| !value.is_empty());
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let mut candidates = vec![dir.join(&plain)];
        if let Some(triple) = target {
            candidates.push(dir.join(format!("kiana-host-{triple}{ext}")));
        }
        if let Some(resources) = dir.parent().map(|parent| parent.join("Resources")) {
            candidates.push(resources.join(&plain));
            if let Some(triple) = target {
                candidates.push(resources.join(format!("kiana-host-{triple}{ext}")));
            }
        }
        for candidate in candidates {
            if let Some(found) = existing_file(&candidate) {
                return Ok(found);
            }
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(&plain);
            if let Some(found) = existing_file(&candidate) {
                return Ok(found);
            }
        }
    }
    Err(format!(
        "could not locate kiana-host binary; pass --host-bin <PATH>, set {HOST_BIN_ENV}, or bundle binaries/kiana-host"
    ))
}

pub fn resolve_session_path(explicit: Option<&Path>) -> Result<PathBuf, String> {
    let path = explicit
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| env_path(SESSION_PATH_ENV))
        .unwrap_or_else(default_session_path);
    ensure_parent_dir(&path)?;
    Ok(path)
}

pub fn resolve_workspace_path(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = explicit
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| env_path(WORKSPACE_PATH_ENV))
    {
        return Ok(path);
    }
    std::env::current_dir().map_err(|err| format!("failed to determine workspace directory: {err}"))
}

fn default_session_path() -> PathBuf {
    if let Some(xdg) = env_path("XDG_DATA_HOME") {
        return xdg.join("kiana").join("desktop").join("session.jsonl");
    }
    if let Some(home) = env_path("HOME").or_else(|| env_path("USERPROFILE")) {
        return home.join(".kiana").join("desktop").join("session.jsonl");
    }
    std::env::temp_dir()
        .join("kiana-desktop")
        .join("session.jsonl")
}

fn ensure_parent_dir(path: &Path) -> Result<(), String> {
    let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    else {
        return Ok(());
    };
    fs::create_dir_all(parent).map_err(|err| {
        format!(
            "failed to create desktop session directory {}: {err}",
            parent.display()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn env_path(name: &str) -> Option<PathBuf> {
    let value: OsString = std::env::var_os(name)?;
    if value.is_empty() {
        None
    } else {
        Some(PathBuf::from(value))
    }
}

fn existing_file(path: &Path) -> Option<PathBuf> {
    path.is_file().then(|| path.to_path_buf())
}

enum ActorCommand {
    StderrTail(oneshot::Sender<String>),
    Stop(oneshot::Sender<()>),
}

struct BridgeSnapshot {
    status: SidecarStatus,
    link: Option<HostLink>,
    last_snapshot: Option<Value>,
}

impl Default for BridgeSnapshot {
    fn default() -> Self {
        Self {
            status: SidecarStatus {
                state: SidecarState::Starting,
                attempt: 0,
                failure: None,
            },
            link: None,
            last_snapshot: None,
        }
    }
}

struct ActorHandle {
    cancel: CancellationToken,
    commands: mpsc::UnboundedSender<ActorCommand>,
    task: JoinHandle<()>,
}

pub struct LiveHostBackend {
    runtime: Runtime,
    config: SidecarConfig,
    workspace: PathBuf,
    bridge: Arc<Mutex<BridgeSnapshot>>,
    ready_notify: Arc<Notify>,
    event_sink: Arc<Mutex<Option<EventSink>>>,
    actor: Mutex<Option<ActorHandle>>,
    evidence_opener: EvidenceOpener,
}

impl LiveHostBackend {
    pub fn start(options: HostLaunchOptions) -> Result<Self, String> {
        let (config, workspace) = options.into_config_and_workspace()?;
        Self::start_with_config(config, workspace)
    }

    pub fn start_with_config(config: SidecarConfig, workspace: PathBuf) -> Result<Self, String> {
        ensure_parent_dir(&config.session)?;
        let runtime = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("kiana-desktop-host")
            .enable_all()
            .build()
            .map_err(|err| format!("failed to create desktop host runtime: {err}"))?;
        let bridge = Arc::new(Mutex::new(BridgeSnapshot::default()));
        let ready_notify = Arc::new(Notify::new());
        let event_sink = Arc::new(Mutex::new(None));
        let actor = spawn_actor(
            &runtime,
            clone_config(&config),
            Arc::clone(&bridge),
            Arc::clone(&ready_notify),
            Arc::clone(&event_sink),
        );
        Ok(Self {
            runtime,
            config,
            workspace,
            bridge,
            ready_notify,
            event_sink,
            actor: Mutex::new(Some(actor)),
            evidence_opener: Arc::new(open_path_with_os),
        })
    }

    pub fn with_evidence_opener(mut self, opener: EvidenceOpener) -> Self {
        self.evidence_opener = opener;
        self
    }

    pub fn wait_until_ready(&self, timeout: Duration) -> Result<SidecarStatus, ProtocolError> {
        self.runtime
            .block_on(wait_ready(&self.bridge, &self.ready_notify, timeout))
    }

    fn active_link(&self) -> Result<HostLink, ProtocolError> {
        let immediate = {
            let guard = self.bridge.lock().expect("bridge lock");
            (guard.status.clone(), guard.link.clone())
        };
        if let Some(link) = immediate.1 {
            return Ok(link);
        }
        if matches!(
            immediate.0.state,
            SidecarState::Starting | SidecarState::Restarting
        ) {
            self.wait_until_ready(READY_WAIT_TIMEOUT)?;
            let guard = self.bridge.lock().expect("bridge lock");
            if let Some(link) = guard.link.clone() {
                return Ok(link);
            }
            return Err(map_status_error(&guard.status));
        }
        Err(map_status_error(&immediate.0))
    }

    fn stop_actor(&self) {
        let handle = self.actor.lock().expect("actor lock").take();
        let Some(handle) = handle else {
            return;
        };
        let (tx, rx) = oneshot::channel();
        let _ = handle.commands.send(ActorCommand::Stop(tx));
        handle.cancel.cancel();
        self.runtime.block_on(async {
            let _ = tokio::time::timeout(SHUTDOWN_WAIT_TIMEOUT, async {
                let _ = rx.await;
                let _ = handle.task.await;
            })
            .await;
        });
    }

    fn emit_cached_snapshot(&self) {
        let snapshot = self
            .bridge
            .lock()
            .expect("bridge lock")
            .last_snapshot
            .clone();
        if let Some(frame) = snapshot {
            emit_event(&self.event_sink, frame);
        }
    }
}

impl Drop for LiveHostBackend {
    fn drop(&mut self) {
        self.stop_actor();
    }
}

impl Backend for LiveHostBackend {
    fn set_event_sink(&self, sink: EventSink) {
        *self.event_sink.lock().expect("event sink lock") = Some(sink);
        self.emit_cached_snapshot();
    }

    fn shutdown(&self) {
        self.stop_actor();
    }

    fn request(&self, frame: &str) -> Result<Value, ProtocolError> {
        let parsed: Value = serde_json::from_str(frame)
            .map_err(|_| ProtocolError::new(ErrorCode::InvalidParams))?;
        let method = parsed["method"]
            .as_str()
            .ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams))?;
        let params: Map<String, Value> = parsed["params"]
            .as_object()
            .cloned()
            .ok_or_else(|| ProtocolError::new(ErrorCode::InvalidParams))?;
        let link = self.active_link()?;
        self.runtime.block_on(async {
            let cancel = CancellationToken::new();
            let result =
                tokio::time::timeout(REQUEST_TIMEOUT, link.request(method, params, &cancel)).await;
            match result {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(error)) => Err(map_link_error(error)),
                Err(_) => {
                    cancel.cancel();
                    Err(ProtocolError::new(ErrorCode::Timeout))
                }
            }
        })
    }

    fn host_status(&self) -> Result<Value, ProtocolError> {
        let (status, hello, cached_snapshot) = {
            let guard = self.bridge.lock().expect("bridge lock");
            (
                guard.status.clone(),
                guard.link.as_ref().map(|link| link.hello().clone()),
                guard.last_snapshot.clone(),
            )
        };
        if let Some(frame) = cached_snapshot {
            emit_event(&self.event_sink, frame);
        }
        let binary_name = self
            .config
            .binary
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "kiana-host".into());
        let secret_refs: Vec<&str> = self
            .config
            .diagnostic_secrets
            .iter()
            .map(String::as_str)
            .collect();
        let failure = status
            .failure
            .as_ref()
            .map(|error| redact(&error.to_string(), &secret_refs));
        Ok(json!({
            "state": state_label(status.state),
            "attempt": status.attempt,
            "schema_version": SCHEMA_VERSION,
            "binary": binary_name,
            "session_configured": true,
            "session_id": hello.as_ref().map(|h| h.session_id.clone()),
            "features": hello.as_ref().map(|h| h.features.clone()).unwrap_or_default(),
            "failure": failure,
        }))
    }

    fn host_restart(&self) -> Result<Value, ProtocolError> {
        self.stop_actor();
        {
            let mut guard = self.bridge.lock().expect("bridge lock");
            guard.status = SidecarStatus {
                state: SidecarState::Restarting,
                attempt: 0,
                failure: None,
            };
            guard.link = None;
            guard.last_snapshot = None;
        }
        self.ready_notify.notify_waiters();
        let next_actor = spawn_actor(
            &self.runtime,
            clone_config(&self.config),
            Arc::clone(&self.bridge),
            Arc::clone(&self.ready_notify),
            Arc::clone(&self.event_sink),
        );
        *self.actor.lock().expect("actor lock") = Some(next_actor);
        let _ = self.wait_until_ready(RESTART_READY_WAIT);
        self.host_status()
    }

    fn logs_tail(&self, limit: u32) -> Result<Value, ProtocolError> {
        let sender = self
            .actor
            .lock()
            .expect("actor lock")
            .as_ref()
            .map(|handle| handle.commands.clone());
        let Some(sender) = sender else {
            return Ok(json!({ "lines": [], "truncated": false }));
        };
        let tail = self.runtime.block_on(async {
            let (tx, rx) = oneshot::channel();
            if sender.send(ActorCommand::StderrTail(tx)).is_err() {
                return String::new();
            }
            tokio::time::timeout(Duration::from_secs(2), rx)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default()
        });
        let cap = usize::try_from(limit)
            .unwrap_or(MAX_LOG_LINES)
            .min(MAX_LOG_LINES);
        let all_lines: Vec<&str> = tail.lines().collect();
        let truncated = all_lines.len() > cap;
        let start = all_lines.len().saturating_sub(cap);
        let lines: Vec<&str> = all_lines[start..].to_vec();
        Ok(json!({
            "lines": lines,
            "truncated": truncated,
        }))
    }

    fn resolve_evidence(&self, id: &str) -> Result<(PathBuf, PathBuf), ProtocolError> {
        let link = self.active_link()?;
        let mut params = Map::new();
        params.insert("kind".into(), Value::String("evidence".into()));
        params.insert("id".into(), Value::String(id.into()));
        let response = self.runtime.block_on(async {
            let cancel = CancellationToken::new();
            match tokio::time::timeout(
                REQUEST_TIMEOUT,
                link.request("detail.read", params, &cancel),
            )
            .await
            {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(error)) => Err(map_link_error(error)),
                Err(_) => {
                    cancel.cancel();
                    Err(ProtocolError::new(ErrorCode::Timeout))
                }
            }
        })?;
        let raw_path = extract_evidence_path(&response)
            .ok_or_else(|| ProtocolError::new(ErrorCode::NotFound))?;
        let relative = PathBuf::from(raw_path);
        if relative.is_absolute()
            || relative
                .components()
                .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
        {
            return Err(ProtocolError::new(ErrorCode::CapabilityDenied));
        }
        Ok((self.workspace.clone(), relative))
    }

    fn open_evidence(&self, path: &Path) -> Result<(), ProtocolError> {
        (self.evidence_opener)(path)
    }
}

fn spawn_actor(
    runtime: &Runtime,
    config: SidecarConfig,
    bridge: Arc<Mutex<BridgeSnapshot>>,
    ready_notify: Arc<Notify>,
    event_sink: Arc<Mutex<Option<EventSink>>>,
) -> ActorHandle {
    let cancel = CancellationToken::new();
    let actor_cancel = cancel.clone();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let task = runtime.spawn(run_actor(
        config,
        bridge,
        ready_notify,
        event_sink,
        actor_cancel,
        cmd_rx,
    ));
    ActorHandle {
        cancel,
        commands: cmd_tx,
        task,
    }
}

async fn run_actor(
    config: SidecarConfig,
    bridge: Arc<Mutex<BridgeSnapshot>>,
    ready_notify: Arc<Notify>,
    event_sink: Arc<Mutex<Option<EventSink>>>,
    cancel: CancellationToken,
    mut cmd_rx: mpsc::UnboundedReceiver<ActorCommand>,
) {
    let mut supervisor = SidecarSupervisor::start(config, &cancel);
    let mut active_reader: Option<(CancellationToken, JoinHandle<()>)> = None;
    let mut stop_reply: Option<oneshot::Sender<()>> = None;

    sync_bridge_state(
        supervisor.status(),
        supervisor.link(),
        &bridge,
        &ready_notify,
        &event_sink,
        &mut active_reader,
    );

    loop {
        tokio::select! {
            biased;
            command = cmd_rx.recv() => match command {
                Some(ActorCommand::StderrTail(reply)) => {
                    let _ = reply.send(supervisor.stderr_tail());
                }
                Some(ActorCommand::Stop(reply)) => {
                    stop_reply = Some(reply);
                    break;
                }
                None => break,
            },
            () = cancel.cancelled() => break,
            changed = supervisor.changed(&cancel) => match changed {
                Ok(status) => {
                    let link = supervisor.link();
                    let terminal = matches!(status.state, SidecarState::Failed | SidecarState::Stopped);
                    sync_bridge_state(
                        status,
                        link,
                        &bridge,
                        &ready_notify,
                        &event_sink,
                        &mut active_reader,
                    );
                    if terminal {
                        break;
                    }
                }
                Err(_) => break,
            },
        }
    }

    stop_reader(&mut active_reader).await;
    let stop_cancel = CancellationToken::new();
    let _ = tokio::time::timeout(SHUTDOWN_WAIT_TIMEOUT, supervisor.stop(&stop_cancel)).await;
    {
        let mut guard = bridge.lock().expect("bridge lock");
        guard.status = supervisor.status();
        guard.link = None;
    }
    ready_notify.notify_waiters();
    if let Some(reply) = stop_reply {
        let _ = reply.send(());
    }
}

fn sync_bridge_state(
    status: SidecarStatus,
    link: Option<HostLink>,
    bridge: &Arc<Mutex<BridgeSnapshot>>,
    ready_notify: &Arc<Notify>,
    event_sink: &Arc<Mutex<Option<EventSink>>>,
    active_reader: &mut Option<(CancellationToken, JoinHandle<()>)>,
) {
    let is_ready = status.state == SidecarState::Ready;
    {
        let mut guard = bridge.lock().expect("bridge lock");
        guard.status = status;
        guard.link = link.clone();
        if !is_ready {
            guard.last_snapshot = None;
        }
    }
    ready_notify.notify_waiters();

    if let Some((reader_cancel, _)) = active_reader.take() {
        reader_cancel.cancel();
    }
    if is_ready && let Some(link) = link {
        let reader_cancel = CancellationToken::new();
        let task_cancel = reader_cancel.clone();
        let bridge_clone = Arc::clone(bridge);
        let sink_clone = Arc::clone(event_sink);
        let handle = tokio::spawn(async move {
            pump_link_events(link, bridge_clone, sink_clone, task_cancel).await;
        });
        *active_reader = Some((reader_cancel, handle));
    }
}

async fn stop_reader(active_reader: &mut Option<(CancellationToken, JoinHandle<()>)>) {
    if let Some((cancel, handle)) = active_reader.take() {
        cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
    }
}

async fn pump_link_events(
    link: HostLink,
    bridge: Arc<Mutex<BridgeSnapshot>>,
    event_sink: Arc<Mutex<Option<EventSink>>>,
    cancel: CancellationToken,
) {
    if let Ok(snapshot) = link.foreground_snapshot(&cancel).await {
        let frame = snapshot_event_frame(&snapshot);
        bridge.lock().expect("bridge lock").last_snapshot = Some(frame.clone());
        emit_event(&event_sink, frame);
    }
    while let Ok(event) = link.next_event(&cancel).await {
        if let Ok(frame) = serde_json::to_value(&event) {
            if event.event_type == "foreground.snapshot" {
                bridge.lock().expect("bridge lock").last_snapshot = Some(frame.clone());
            }
            emit_event(&event_sink, frame);
        }
    }
}

fn snapshot_event_frame(snapshot: &ForegroundSnapshot) -> Value {
    json!({
        "v": TRANSPORT_VERSION,
        "schema_version": snapshot.schema_version,
        "kind": "event",
        "type": "foreground.snapshot",
        "work_uid": "",
        "seq": snapshot.watermark_seq,
        "watermark": snapshot.watermark_seq,
        "payload": snapshot,
    })
}

fn emit_event(sink_slot: &Arc<Mutex<Option<EventSink>>>, frame: Value) {
    let sink = sink_slot.lock().expect("event sink lock").clone();
    if let Some(sink) = sink {
        sink(frame);
    }
}

async fn wait_ready(
    bridge: &Arc<Mutex<BridgeSnapshot>>,
    ready_notify: &Arc<Notify>,
    timeout: Duration,
) -> Result<SidecarStatus, ProtocolError> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let notified = ready_notify.notified();
        {
            let guard = bridge.lock().expect("bridge lock");
            match guard.status.state {
                SidecarState::Ready if guard.link.is_some() => return Ok(guard.status.clone()),
                SidecarState::Failed | SidecarState::Stopped => {
                    return Err(map_status_error(&guard.status));
                }
                _ => {}
            }
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(ProtocolError::new(ErrorCode::NotInitialized));
        }
        if tokio::time::timeout(remaining, notified).await.is_err() {
            return Err(ProtocolError::new(ErrorCode::NotInitialized));
        }
    }
}

fn clone_config(config: &SidecarConfig) -> SidecarConfig {
    SidecarConfig {
        binary: config.binary.clone(),
        session: config.session.clone(),
        locale: config.locale.clone(),
        startup_timeout: config.startup_timeout,
        shutdown_grace: config.shutdown_grace,
        restart_backoff: config.restart_backoff,
        diagnostic_secrets: config.diagnostic_secrets.clone(),
    }
}

fn state_label(state: SidecarState) -> &'static str {
    match state {
        SidecarState::Starting => "starting",
        SidecarState::Ready => "ready",
        SidecarState::Degraded => "degraded",
        SidecarState::Restarting => "restarting",
        SidecarState::Failed => "failed",
        SidecarState::Stopped => "stopped",
    }
}

fn map_status_error(status: &SidecarStatus) -> ProtocolError {
    match &status.failure {
        Some(SidecarFailure::SessionBusy) => ProtocolError::new(ErrorCode::SessionBusy),
        Some(SidecarFailure::StartupTimeout) => ProtocolError::new(ErrorCode::Timeout),
        Some(SidecarFailure::Link(link)) => map_link_error(link.clone()),
        _ => ProtocolError::new(ErrorCode::NotInitialized),
    }
}

fn map_link_error(error: HostLinkError) -> ProtocolError {
    match error {
        HostLinkError::TokenInvalid => ProtocolError::new(ErrorCode::TokenInvalid),
        HostLinkError::ProtocolVersion => ProtocolError::new(ErrorCode::ProtocolVersion),
        HostLinkError::AlreadyInitialized => ProtocolError::new(ErrorCode::AlreadyInitialized),
        HostLinkError::LineTooLong => ProtocolError::new(ErrorCode::LineTooLong),
        HostLinkError::InvalidFrame => ProtocolError::new(ErrorCode::InvalidParams),
        HostLinkError::Protocol(error) => *error,
        HostLinkError::Closed | HostLinkError::Io | HostLinkError::Cancelled => {
            ProtocolError::new(ErrorCode::NotInitialized)
        }
    }
}

fn extract_evidence_path(response: &Value) -> Option<&str> {
    for pointer in [
        "/relative_path",
        "/path",
        "/file_path",
        "/evidence/relative_path",
        "/evidence/path",
        "/preview/path",
        "/artifact/path",
    ] {
        if let Some(value) = response.pointer(pointer).and_then(Value::as_str)
            && !value.trim().is_empty()
        {
            return Some(value);
        }
    }
    None
}

fn open_path_with_os(path: &Path) -> Result<(), ProtocolError> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut cmd = Command::new("open");
        cmd.arg("--").arg(path);
        cmd
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", ""]).arg(path);
        cmd
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut cmd = Command::new("xdg-open");
        cmd.arg(path);
        cmd
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|_| ProtocolError::new(ErrorCode::Invalid))
}
