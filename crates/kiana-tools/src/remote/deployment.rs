//! Lifecycle for hosts that run an execution environment.

use std::sync::Arc;

use crate::remote::env::BoxError;
use async_trait::async_trait;
use tokio::sync::Mutex;

use crate::remote::connection::Connection;
use crate::remote::ssh::{SshConnectOptions, connect_ssh};

/// The infrastructure on which a deployment runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeploymentKind {
    Local,
    Ssh,
    Docker,
    MicroVm,
}

/// Starts and stops the infrastructure behind an execution environment.
#[allow(
    clippy::double_must_use,
    reason = "async_trait adds an attribute to future-returning methods"
)]
#[async_trait]
pub trait Deployment: Send + Sync {
    /// Ensures the backend is ready to accept requests.
    async fn start(&self) -> Result<(), BoxError>;

    /// Stops the running backend and releases its owned resources.
    async fn stop(&self) -> Result<(), BoxError>;

    /// Observes backend health without starting a deployment.
    async fn is_alive(&self) -> bool;

    fn kind(&self) -> DeploymentKind;
}

/// Observable phases of a deployment transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeploymentLifecycleEvent {
    Starting,
    Started,
    Stopping,
    Stopped,
}

/// Receives lifecycle notifications in registration order.
pub trait DeploymentLifecycleHook: Send + Sync {
    /// Runs synchronously during a transition. Implementations should return promptly.
    fn on_event(&self, kind: DeploymentKind, event: DeploymentLifecycleEvent);
}

/// Deploys and owns a ready Kiana daemon reached over SSH.
pub struct SshDeployment {
    options: SshConnectOptions,
    connection: Mutex<Option<Arc<Connection>>>,
    hooks: Vec<Arc<dyn DeploymentLifecycleHook>>,
}

impl SshDeployment {
    pub fn new(options: SshConnectOptions) -> Self {
        Self {
            options,
            connection: Mutex::new(None),
            hooks: Vec::new(),
        }
    }

    /// Registers a hook before the deployment is shared.
    #[must_use]
    pub fn with_hook(mut self, hook: Arc<dyn DeploymentLifecycleHook>) -> Self {
        self.hooks.push(hook);
        self
    }

    /// Returns the current ready connection for filesystem and command operations.
    /// A connection obtained here is also closed when the deployment stops.
    pub async fn connection(&self) -> Option<Arc<Connection>> {
        self.connection
            .lock()
            .await
            .as_ref()
            .filter(|connection| connection.is_alive())
            .cloned()
    }

    fn notify(&self, event: DeploymentLifecycleEvent) {
        for hook in &self.hooks {
            hook.on_event(self.kind(), event);
        }
    }
}

#[async_trait]
impl Deployment for SshDeployment {
    async fn start(&self) -> Result<(), BoxError> {
        let mut current = self.connection.lock().await;
        if let Some(connection) = current.as_ref() {
            if connection.is_alive() {
                return Ok(());
            }
            connection.close_and_wait().await;
            *current = None;
        }

        self.notify(DeploymentLifecycleEvent::Starting);
        let connected = connect_ssh(self.options.clone()).await?;
        connected.connection.info().await?;
        *current = Some(connected.connection);
        self.notify(DeploymentLifecycleEvent::Started);
        Ok(())
    }

    async fn stop(&self) -> Result<(), BoxError> {
        let mut current = self.connection.lock().await;
        if let Some(connection) = current.as_ref() {
            self.notify(DeploymentLifecycleEvent::Stopping);
            connection.close_and_wait().await;
            *current = None;
            self.notify(DeploymentLifecycleEvent::Stopped);
        }
        Ok(())
    }

    async fn is_alive(&self) -> bool {
        self.connection().await.is_some()
    }

    fn kind(&self) -> DeploymentKind {
        DeploymentKind::Ssh
    }
}

impl Drop for SshDeployment {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.get_mut().take() {
            connection.close();
        }
    }
}
