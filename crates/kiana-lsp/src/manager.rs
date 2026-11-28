//! Lazy, per-server lifecycle management for the current LocalSet.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use indexmap::IndexMap;
use serde_json::Value;
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::{LspClient, LspConfig, LspError, LspOperation, LspResponse, LspServerConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerState {
    Stopped,
    Running,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerStatus {
    pub state: ServerState,
    pub restart_count: u8,
}

pub struct LspServerManager {
    workspace_root: PathBuf,
    servers: IndexMap<String, Server>,
    lifecycle: RwLock<()>,
}

impl LspServerManager {
    pub fn new(config: LspConfig, workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            servers: config
                .servers
                .into_iter()
                .map(|(name, config)| (name, Server::new(config)))
                .collect(),
            lifecycle: RwLock::new(()),
        }
    }

    pub async fn status(&self, name: &str) -> Result<Option<ServerStatus>, LspError> {
        let Some(server) = self.servers.get(name) else {
            return Ok(None);
        };
        let mut active = server.active.lock().await;
        if matches!(&active.phase, Phase::Starting(startup) if startup.task.is_finished()) {
            let _ = active.finish_start(&server.config.command).await;
        }
        active.refresh(&server.config.command)?;
        let state = match active.phase {
            Phase::Stopped | Phase::Starting(_) | Phase::Crashed => ServerState::Stopped,
            Phase::Running(_) => ServerState::Running,
            Phase::Failed(_) => ServerState::Failed,
        };
        Ok(Some(ServerStatus {
            state,
            restart_count: active.restart_count,
        }))
    }

    pub async fn client_for_file(
        &self,
        path: &Path,
        cancellation: &CancellationToken,
    ) -> Result<Rc<LspClient>, LspError> {
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(LspError::Cancelled),
            result = self.ensure_started(path) => result,
        }
    }

    pub async fn request(
        &self,
        path: &Path,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
    ) -> Result<Value, LspError> {
        self.client_for_file(path, cancellation)
            .await?
            .request_for_file(path, method, params, cancellation)
            .await
    }

    pub async fn request_operation(
        &self,
        path: &Path,
        operation: LspOperation,
        params: Value,
        cancellation: &CancellationToken,
    ) -> Result<LspResponse, LspError> {
        self.client_for_file(path, cancellation)
            .await?
            .request_operation(path, operation, params, cancellation)
            .await
    }

    /// Stops all active servers, even if one fails to shut down gracefully.
    pub async fn shutdown_all(&self) -> Result<(), LspError> {
        let _lifecycle = self.lifecycle.write().await;
        let mut result = Ok(());
        for server in self.servers.values() {
            let mut active = server.active.lock().await;
            let _ = active.finish_start(&server.config.command).await;
            if let Err(error) = active.refresh(&server.config.command)
                && result.is_ok()
            {
                result = Err(error);
            }
            if let Phase::Running(client) = &active.phase {
                let shutdown = client.shutdown().await;
                if result.is_ok() {
                    result = shutdown;
                }
                active.phase = Phase::Stopped;
            }
        }
        result
    }

    async fn ensure_started(&self, path: &Path) -> Result<Rc<LspClient>, LspError> {
        let server = self
            .servers
            .values()
            .find(|server| server.config.supports_path(path))
            .ok_or_else(|| LspError::NoServerForFile {
                path: path.to_owned(),
            })?;

        let _lifecycle = self.lifecycle.read().await;
        let mut active = server.active.lock().await;
        active.refresh(&server.config.command)?;
        if matches!(active.phase, Phase::Stopped | Phase::Crashed) {
            if matches!(active.phase, Phase::Crashed) {
                active.restart_count += 1;
            }
            let config = server.config.clone();
            let root = self.workspace_root.clone();
            active.phase = Phase::Starting(Startup {
                task: tokio::task::spawn_local(
                    async move { LspClient::start(config, &root).await },
                ),
            });
        }
        active.finish_start(&server.config.command).await?;

        match &active.phase {
            Phase::Running(client) => Ok(Rc::clone(client)),
            Phase::Failed(error) => Err(error.clone()),
            _ => unreachable!("startup finishes in Running or returns an error"),
        }
    }
}

struct Server {
    config: LspServerConfig,
    active: Mutex<ActiveServer>,
}

impl Server {
    fn new(config: LspServerConfig) -> Self {
        Self {
            config,
            active: Mutex::new(ActiveServer {
                phase: Phase::Stopped,
                restart_count: 0,
            }),
        }
    }
}

struct ActiveServer {
    phase: Phase,
    restart_count: u8,
}

enum Phase {
    Stopped,
    // The server owns this task so a cancelled caller doesn't spend another start.
    Starting(Startup),
    Running(Rc<LspClient>),
    Crashed,
    Failed(LspError),
}

struct Startup {
    task: JoinHandle<Result<LspClient, LspError>>,
}

impl Drop for Startup {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl ActiveServer {
    fn refresh(&mut self, command: &str) -> Result<(), LspError> {
        if let Phase::Running(client) = &self.phase
            && client.disconnect_error()?.is_some()
        {
            self.record_crash(command);
        }
        Ok(())
    }

    async fn finish_start(&mut self, command: &str) -> Result<(), LspError> {
        let Phase::Starting(startup) = &mut self.phase else {
            return Ok(());
        };
        let result = (&mut startup.task).await.unwrap_or_else(|error| {
            Err(LspError::Io {
                operation: "start server task",
                message: error.to_string(),
            })
        });
        match result {
            Ok(client) => {
                self.phase = Phase::Running(Rc::new(client));
                Ok(())
            }
            Err(error) => {
                if matches!(error, LspError::ProcessExited { .. }) {
                    self.record_crash(command);
                } else {
                    self.phase = Phase::Failed(error.clone());
                }
                Err(error)
            }
        }
    }

    fn record_crash(&mut self, command: &str) {
        self.phase = if self.restart_count == 0 {
            Phase::Crashed
        } else {
            Phase::Failed(LspError::ServerFailed {
                command: command.to_owned(),
            })
        };
    }
}
