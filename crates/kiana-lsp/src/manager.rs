//! Lazy lifecycle management for stdio language servers.

mod compatibility;
mod operations;
mod startup;
pub use operations::ServerResult;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::Value;
use tokio::sync::RwLock;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{
    DiscoveryPolicy, LspClient, LspConfig, LspError, LspOperation, LspResponse, LspServerConfig,
    ProcessDiagnostics, WorkDoneProgress, discovery,
};
use startup::{Launch, StartReceiver, StartResult, Startup, wait_for_start};

const FIRST_RESTART_DELAY: Duration = Duration::from_millis(100);
const MAX_RESTART_DELAY: Duration = Duration::from_secs(2);
const STABLE_SERVER_UPTIME: Duration = Duration::from_secs(60);

/// Observable lifecycle state of a managed language server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerState {
    /// 服务器未启动。
    Stopped,
    /// 正在启动并等待初始化握手。
    Starting,
    /// 服务器正在索引工作区。
    Indexing,
    /// 服务器就绪，可以处理请求。
    Running,
    /// 上次失败后正在冷却，等待下次重启。
    Backoff,
    /// 重试次数用尽，服务器不可用。
    Failed,
}

/// Current lifecycle, retry state, progress, and last error for a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStatus {
    /// 服务器当前的生命周期状态。
    pub state: ServerState,
    /// 这个服务器已经重启过的次数。
    pub restart_count: u8,
    /// The last failure while starting, stopping or querying this server.
    pub last_error: Option<LspError>,
    /// Active LSP work-done operations, including indexing when the server reports it.
    pub progress: Vec<WorkDoneProgress>,
    /// The next allowed startup after a failure or a restart delay.
    pub retry_at: Option<Instant>,
}

impl ServerStatus {
    /// Extracts subprocess diagnostics from the last recorded server error, when available.
    pub fn process_diagnostics(&self) -> Option<ProcessDiagnostics> {
        self.last_error.as_ref()?.process_diagnostics()
    }

    /// Returns a stable wire status label for IDE and diagnostics surfaces.
    pub fn status_label(&self) -> &'static str {
        match self.state {
            ServerState::Running => "ready",
            ServerState::Indexing => "indexing",
            ServerState::Starting => "starting",
            ServerState::Stopped => "stopped",
            ServerState::Backoff => "backoff",
            ServerState::Failed => match self.last_error {
                Some(LspError::ServerNotFound { .. } | LspError::ServerDisabled { .. }) => {
                    "unavailable"
                }
                _ => "failed",
            },
        }
    }
}

/// Timing controls for restart backoff and retirement of idle servers.
#[derive(Debug, Clone, Copy)]
pub struct ServerLifecyclePolicy {
    /// 失败后到下次重试之间的冷却时长。
    pub failure_cooldown: Duration,
    /// Zero disables idle reclamation.
    pub idle_timeout: Duration,
}

impl Default for ServerLifecyclePolicy {
    fn default() -> Self {
        Self {
            failure_cooldown: Duration::from_secs(30),
            idle_timeout: Duration::from_secs(15 * 60),
        }
    }
}

/// Finds, starts, and reuses language servers for documents in a workspace.
#[derive(Clone)]
pub struct LspServerManager {
    config: Arc<LspConfig>,
    workspace_root: PathBuf,
    discovery_policy: DiscoveryPolicy,
    project_env: IndexMap<String, String>,
    removed_env: Vec<String>,
    policy: ServerLifecyclePolicy,
    servers: Arc<Mutex<IndexMap<ServerId, ActiveServer>>>,
    lifecycle: Arc<RwLock<()>>,
}

impl LspServerManager {
    /// Creates a workspace-scoped manager with the supplied server configurations.
    pub fn new(config: LspConfig, workspace_root: impl Into<PathBuf>) -> Self {
        let workspace_root = workspace_root.into();
        Self {
            config: Arc::new(config),
            workspace_root: std::path::absolute(&workspace_root).unwrap_or(workspace_root),
            discovery_policy: DiscoveryPolicy::SystemOnly,
            project_env: IndexMap::new(),
            removed_env: Vec::new(),
            policy: ServerLifecyclePolicy::default(),
            servers: Arc::new(Mutex::new(IndexMap::new())),
            lifecycle: Arc::new(RwLock::new(())),
        }
    }

    /// Installs a lifecycle policy before sharing the manager with callers.
    pub fn with_lifecycle_policy(mut self, policy: ServerLifecyclePolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Controls whether lazy discovery may consider approved workspace-local directories.
    pub fn with_discovery_policy(mut self, policy: DiscoveryPolicy) -> Self {
        self.discovery_policy = policy;
        self
    }

    /// Returns the workspace root bound to this language-server manager.
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// Returns the static server configuration attached to this manager.
    pub fn config(&self) -> &LspConfig {
        &self.config
    }

    /// Returns a synchronous snapshot of all active server instances without spawning any server.
    pub fn all_statuses_snapshot(&self) -> Vec<(ServerId, ServerStatus)> {
        let mut servers = crate::lock_unpoisoned(&self.servers);
        servers
            .iter_mut()
            .map(|(id, server)| {
                server.refresh(self.policy.failure_cooldown);
                (id.clone(), server.status())
            })
            .collect()
    }

    /// Returns a synchronous map of language/server labels to status strings
    /// (`ready`, `indexing`, `starting`, `stopped`, `backoff`, `failed`, `unavailable`)
    /// without starting or probing any servers.
    pub fn status_labels_snapshot(&self) -> BTreeMap<String, &'static str> {
        let mut merged: BTreeMap<String, ServerStatus> = BTreeMap::new();
        let mut disabled_labels: Vec<String> = Vec::new();
        for (name, config) in &self.config.servers {
            let label = server_display_label(name, config);
            if config.disabled {
                disabled_labels.push(label);
            } else {
                merged
                    .entry(label)
                    .and_modify(|existing| {
                        *existing = existing.clone().merge(ServerStatus::stopped());
                    })
                    .or_insert_with(ServerStatus::stopped);
            }
        }
        {
            let mut servers = crate::lock_unpoisoned(&self.servers);
            for (id, server) in servers.iter_mut() {
                server.refresh(self.policy.failure_cooldown);
                let label = server_display_label(&id.name, &server.launch.config);
                let next = server.status();
                merged
                    .entry(label)
                    .and_modify(|existing| {
                        *existing = existing.clone().merge(next.clone());
                    })
                    .or_insert(next);
            }
        }
        let mut labels: BTreeMap<String, &'static str> = merged
            .into_iter()
            .map(|(label, status)| (label, status.status_label()))
            .collect();
        for label in disabled_labels {
            labels.entry(label).or_insert("unavailable");
        }
        labels
    }

    /// Reports the most available state and largest restart count across this server's roots.
    pub async fn status(&self, name: &str) -> Result<Option<ServerStatus>, LspError> {
        let mut status: Option<ServerStatus> = None;
        for (key, server) in crate::lock_unpoisoned(&self.servers).iter_mut() {
            if key.name == name {
                server.refresh(self.policy.failure_cooldown);
                let next = server.status();
                status = Some(match status {
                    Some(current) => current.merge(next),
                    None => next,
                });
            }
        }
        Ok(status.or_else(|| {
            self.config
                .servers
                .contains_key(name)
                .then(ServerStatus::stopped)
        }))
    }

    /// Returns a shareable client, starting one lazily for the selected server and project root.
    pub async fn client_for_file_shared(
        &self,
        path: &Path,
        cancellation: &CancellationToken,
    ) -> Result<Arc<LspClient>, LspError> {
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(LspError::Cancelled),
            result = self.ensure_started(path) => result,
        }
    }

    /// Finds a server for the document and forwards the supplied JSON-RPC method and parameters.
    pub async fn request(
        &self,
        path: &Path,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.client_for_file_shared(path, cancellation)
            .await?
            .request_for_file(path, method, params, cancellation)
            .await
    }

    /// Finds a server for the document and returns a normalized response for the typed operation.
    pub async fn request_operation(
        &self,
        path: &Path,
        operation: LspOperation,
        params: Value,
        cancellation: &CancellationToken,
    ) -> Result<LspResponse, LspError> {
        self.client_for_file_shared(path, cancellation)
            .await?
            .request_operation(path, operation, params, cancellation)
            .await
    }

    /// Interrupts pending startups and stops all running servers concurrently.
    pub async fn shutdown_all(&self) -> Result<(), LspError> {
        let lifecycle = Arc::clone(&self.lifecycle).write_owned().await;
        let servers = Arc::clone(&self.servers);
        let phases: Vec<_> = crate::lock_unpoisoned(&servers)
            .iter_mut()
            .map(|(key, server)| (key.clone(), server.stop()))
            .collect();

        // Keep cleanup and the startup exclusion alive if the caller drops this future.
        tokio::spawn(async move {
            let _lifecycle = lifecycle;
            let tasks: Vec<_> = phases
                .into_iter()
                .map(|(key, phase)| (key, tokio::spawn(phase.shutdown())))
                .collect();
            let mut result = Ok(());
            for (key, task) in tasks {
                let shutdown = task.await.unwrap_or_else(|error| {
                    Err(LspError::io(
                        "stop server task",
                        std::io::Error::other(error),
                    ))
                });
                if let Err(error) = &shutdown {
                    crate::lock_unpoisoned(&servers)[&key].shutdown_error = Some(error.clone());
                }
                result = result.and(shutdown);
            }
            result
        })
        .await
        .map_err(|error| LspError::io("stop servers task", std::io::Error::other(error)))?
    }

    async fn ensure_started(&self, path: &Path) -> StartResult {
        let (name, config) = self
            .route(path)
            .await
            .ok_or_else(|| LspError::NoServerForFile {
                path: path.to_owned(),
            })?;
        let key = ServerId {
            name: name.to_owned(),
            project_root: config
                .resolve_project_root(path, &self.workspace_root)
                .await,
        };
        let launch = match config {
            Cow::Borrowed(config) => self.configured_launch(config.clone()),
            Cow::Owned(config) => self.discovered_launch(config, name, path),
        };
        self.ensure_server(key, launch).await
    }

    async fn ensure_server(&self, key: ServerId, launch: Launch) -> StartResult {
        let result = {
            let _lifecycle = self.lifecycle.read().await;
            let mut servers = crate::lock_unpoisoned(&self.servers);
            let active = servers
                .entry(key.clone())
                .or_insert_with(|| ActiveServer::new(launch.clone()));
            active.refresh(self.policy.failure_cooldown);
            let executable_changed = active.launch.config.command != launch.config.command;
            if executable_changed
                && matches!(&active.phase, Phase::Failed { .. } | Phase::Backoff { .. })
            {
                active.stop();
            }
            match &active.phase {
                Phase::Stopped | Phase::Backoff { .. } => {
                    active.launch = launch;
                    active.start(key.project_root, &self.workspace_root)
                }
                Phase::Starting(startup) => startup.result.clone(),
                Phase::Running { client, .. } => {
                    client.touch();
                    return Ok(Arc::clone(client));
                }
                Phase::Failed { retry_at, .. } if *retry_at <= Instant::now() => {
                    active.stop();
                    active.launch = launch;
                    active.start(key.project_root, &self.workspace_root)
                }
                Phase::Failed { error, .. } => return Err(error.clone()),
            }
        };
        wait_for_start(result).await
    }

    async fn route(&self, path: &Path) -> Option<(&str, Cow<'_, LspServerConfig>)> {
        if let Some((name, config)) = self.config.server_for_file(path) {
            return Some((name, Cow::Borrowed(config)));
        }
        discovery::discover_all_for_file_on_path(
            path,
            &self.workspace_root,
            self.discovery_policy,
            &self.config,
            |name| {
                self.config.servers.values().any(|server| {
                    server.disabled && discovery::command_matches_name(&server.command, name)
                })
            },
            self.project_search_path(),
        )
        .await
        .into_iter()
        .next()
        .map(|(name, config)| (name, Cow::Owned(config)))
    }
}

impl ServerStatus {
    fn stopped() -> Self {
        Self {
            state: ServerState::Stopped,
            restart_count: 0,
            last_error: None,
            progress: Vec::new(),
            retry_at: None,
        }
    }

    fn merge(mut self, mut other: Self) -> Self {
        let rank = |state| match state {
            ServerState::Running => 5,
            ServerState::Indexing => 4,
            ServerState::Starting => 3,
            ServerState::Backoff => 2,
            ServerState::Stopped => 1,
            ServerState::Failed => 0,
        };
        if rank(other.state) > rank(self.state) {
            std::mem::swap(&mut self, &mut other);
        }
        self.last_error = if other.restart_count > self.restart_count {
            other.last_error.or(self.last_error)
        } else {
            self.last_error.or(other.last_error)
        };
        self.restart_count = self.restart_count.max(other.restart_count);
        self.progress.extend(other.progress);
        self
    }
}

mod label;
use label::server_display_label;

/// Identity of a configured language server instance within a project root.
#[derive(Debug, Clone, Eq, Hash, PartialEq)]
pub struct ServerId {
    /// 配置里给这个服务器起的名字。
    pub name: String,
    /// 这个服务器实例所属的项目根目录。
    pub project_root: PathBuf,
}

struct ActiveServer {
    launch: Launch,
    phase: Phase,
    restart_count: u8,
    shutdown_error: Option<LspError>,
}

impl ActiveServer {
    fn new(launch: Launch) -> Self {
        Self {
            launch,
            phase: Phase::Stopped,
            restart_count: 0,
            shutdown_error: None,
        }
    }

    fn status(&self) -> ServerStatus {
        let mut status = ServerStatus::stopped();
        status.restart_count = self.restart_count;
        match &self.phase {
            Phase::Stopped => status.last_error = self.shutdown_error.clone(),
            Phase::Starting(startup) => {
                status.retry_at = startup.retry_at.filter(|at| *at > Instant::now());
                status.state = if status.retry_at.is_some() {
                    ServerState::Backoff
                } else {
                    ServerState::Starting
                };
                status.last_error = startup.previous_error.clone();
                status.progress = startup.progress.snapshot();
            }
            Phase::Backoff { error, retry_at } | Phase::Failed { error, retry_at } => {
                status.state = if matches!(self.phase, Phase::Backoff { .. }) {
                    ServerState::Backoff
                } else {
                    ServerState::Failed
                };
                status.last_error = Some(error.clone());
                status.retry_at = Some(*retry_at);
            }
            Phase::Running { client, .. } => {
                status.progress = client.work_done_progress();
                status.state = if status.progress.is_empty() {
                    ServerState::Running
                } else {
                    ServerState::Indexing
                };
                status.last_error = client.last_request_timeout();
            }
        }
        status
    }

    fn start(&mut self, project_root: PathBuf, document_root: &Path) -> StartReceiver {
        self.shutdown_error = None;
        let (retry_at, previous_error) = if let Phase::Backoff { retry_at, error } = &self.phase {
            self.restart_count += 1;
            (Some(*retry_at), Some(error.clone()))
        } else {
            (None, None)
        };
        let startup = Startup::spawn(
            self.launch.clone(),
            project_root,
            document_root.to_owned(),
            retry_at,
            previous_error,
            None,
        );
        let result = startup.result.clone();
        self.phase = Phase::Starting(startup);
        result
    }

    fn refresh(&mut self, cooldown: Duration) {
        if let Phase::Starting(startup) = &self.phase
            && let Some(outcome) = startup.outcome()
        {
            match outcome.result {
                Ok(client) => {
                    self.phase = Phase::Running {
                        client,
                        since: outcome.at,
                    }
                }
                Err(error) if error.should_retry_startup() => {
                    self.record_failure(outcome.at, error, cooldown)
                }
                Err(error) => {
                    self.phase = Phase::Failed {
                        error,
                        retry_at: outcome.at + cooldown,
                    }
                }
            }
        }
        if let Phase::Running { client, since } = &self.phase {
            if let Some((error, at)) = client.disconnect_failure() {
                self.record_failure(at, error, cooldown);
            } else if since.elapsed() >= STABLE_SERVER_UPTIME {
                self.restart_count = 0;
            }
        }
    }

    fn record_failure(&mut self, at: Instant, error: LspError, cooldown: Duration) {
        self.phase = if self.restart_count < self.launch.config.max_restarts {
            let multiplier = 1 << self.restart_count.min(5);
            let delay = (FIRST_RESTART_DELAY * multiplier).min(MAX_RESTART_DELAY);
            Phase::Backoff {
                retry_at: at + delay,
                error,
            }
        } else {
            Phase::Failed {
                error: LspError::ServerFailed {
                    command: self.launch.config.command.clone(),
                    attempts: self.restart_count,
                    last_error: Box::new(error),
                },
                retry_at: at + cooldown,
            }
        };
    }

    fn stop(&mut self) -> Phase {
        let phase = std::mem::replace(&mut self.phase, Phase::Stopped);
        self.restart_count = 0;
        self.shutdown_error = None;
        if let Phase::Starting(startup) = &phase {
            startup.cancellation.cancel();
        }
        phase
    }
}

enum Phase {
    Stopped,
    Starting(Startup),
    Running {
        client: Arc<LspClient>,
        since: Instant,
    },
    Backoff {
        retry_at: Instant,
        error: LspError,
    },
    Failed {
        retry_at: Instant,
        error: LspError,
    },
}

impl Phase {
    async fn shutdown(self) -> Result<(), LspError> {
        let client = match self {
            Self::Starting(startup) => wait_for_start(startup.result.clone()).await.ok(),
            Self::Running { client, .. } => Some(client),
            _ => None,
        };
        match client {
            Some(client) => client.shutdown().await,
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_and_manager_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}

        assert_send_sync::<LspClient>();
        assert_send_sync::<LspServerManager>();
    }
}
