//! Coordinates shared language-server startup and cancels waits for stale launches.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::client::ProgressTracker;
use crate::{DiscoveryPolicy, LspClient, LspConfig, LspError, LspServerConfig, discovery};

use super::Phase;

#[derive(Clone)]
pub(super) struct Launch {
    pub(super) config: LspServerConfig,
    discovery: Option<DiscoveryRoute>,
}

#[derive(Clone)]
struct DiscoveryRoute {
    name: String,
    path: PathBuf,
    policy: DiscoveryPolicy,
    overrides: Arc<LspConfig>,
}

impl Launch {
    pub(super) fn configured(config: LspServerConfig) -> Self {
        Self {
            config,
            discovery: None,
        }
    }

    pub(super) fn discovered(
        config: LspServerConfig,
        name: &str,
        path: &Path,
        policy: DiscoveryPolicy,
        overrides: Arc<LspConfig>,
    ) -> Self {
        Self {
            config,
            discovery: Some(DiscoveryRoute {
                name: name.to_owned(),
                path: path.to_owned(),
                policy,
                overrides,
            }),
        }
    }

    async fn resolve(
        self,
        project_root: &Path,
        workspace_root: &Path,
    ) -> Result<LspServerConfig, LspError> {
        let Some(DiscoveryRoute {
            name,
            path,
            policy,
            overrides,
        }) = self.discovery
        else {
            return Ok(self.config);
        };
        // Discovery precedes possible cooldown and shutdown waits. Recheck before launching.
        if let Some((_, config)) = discovery::discover_all_for_file(
            &path,
            workspace_root,
            policy,
            &overrides,
            |candidate| candidate != name,
        )
        .await
        .into_iter()
        .next()
            && config.resolve_project_root(&path, workspace_root).await == project_root
        {
            return Ok(config);
        }
        Err(LspError::NoServerForFile { path })
    }
}

pub(super) type StartResult = Result<Arc<LspClient>, LspError>;
pub(super) type StartReceiver = watch::Receiver<Option<StartOutcome>>;

#[derive(Clone)]
pub(super) struct StartOutcome {
    pub(super) result: StartResult,
    pub(super) at: Instant,
}

pub(super) struct Startup {
    pub(super) cancellation: CancellationToken,
    pub(super) result: StartReceiver,
    pub(super) previous_error: Option<LspError>,
    pub(super) retry_at: Option<Instant>,
    pub(super) progress: Arc<ProgressTracker>,
}

impl Startup {
    pub(super) fn spawn(
        launch: Launch,
        project_root: PathBuf,
        document_root: PathBuf,
        retry_at: Option<Instant>,
        previous_error: Option<LspError>,
        previous: Option<Phase>,
    ) -> Self {
        let cancellation = CancellationToken::new();
        let token = cancellation.clone();
        let (sender, result) = watch::channel(None);
        let progress = Arc::<ProgressTracker>::default();
        let tracker = Arc::clone(&progress);
        tokio::spawn(async move {
            let snapshots = if let Some(previous) = previous {
                let snapshots = match &previous {
                    Phase::Running { client, .. } => client.open_document_snapshots(),
                    _ => Vec::new(),
                };
                let _ = previous.shutdown().await;
                snapshots
            } else {
                Vec::new()
            };
            let result = start_client(
                launch,
                &project_root,
                &document_root,
                retry_at,
                &token,
                tracker,
            )
            .await;
            if let Ok(client) = &result {
                for (path, unsaved_text, editor_refs) in snapshots {
                    if token.is_cancelled() {
                        break;
                    }
                    if let Err(error) = client
                        .open_document_editor(&path, unsaved_text.as_deref(), editor_refs, &token)
                        .await
                    {
                        tracing::debug!(path = %path.display(), %error, "could not reopen LSP document");
                    }
                }
            }
            sender.send_replace(Some(StartOutcome {
                result,
                at: Instant::now(),
            }));
        });
        Self {
            cancellation,
            result,
            previous_error,
            retry_at,
            progress,
        }
    }

    pub(super) fn outcome(&self) -> Option<StartOutcome> {
        let closed = self.result.has_changed().is_err();
        self.result.borrow().clone().or_else(|| {
            closed.then(|| StartOutcome {
                result: Err(incomplete_start_error()),
                at: Instant::now(),
            })
        })
    }
}

impl Drop for Startup {
    fn drop(&mut self) {
        self.cancellation.cancel();
    }
}

async fn start_client(
    launch: Launch,
    project_root: &Path,
    document_root: &Path,
    retry_at: Option<Instant>,
    cancellation: &CancellationToken,
    progress: Arc<ProgressTracker>,
) -> StartResult {
    if let Some(retry_at) = retry_at {
        tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(LspError::Cancelled),
            () = tokio::time::sleep_until(retry_at) => {}
        }
    }
    let config = tokio::select! {
        biased;
        () = cancellation.cancelled() => return Err(LspError::Cancelled),
        result = launch.resolve(project_root, document_root) => result?,
    };
    LspClient::start_with_cancellation(config, project_root, document_root, cancellation, progress)
        .await
        .map(Arc::new)
}

pub(super) async fn wait_for_start(mut receiver: StartReceiver) -> StartResult {
    let outcome = receiver
        .wait_for(Option::is_some)
        .await
        .map_err(|_| incomplete_start_error())?;
    outcome
        .as_ref()
        .expect("waited for startup outcome")
        .result
        .clone()
}

fn incomplete_start_error() -> LspError {
    LspError::Io {
        operation: "start server task",
        message: "the startup task stopped before returning a result".to_owned(),
    }
}
