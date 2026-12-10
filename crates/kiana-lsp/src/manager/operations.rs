//! Routes operations to matching language servers and collects independent results.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::normalize::SymbolInformation;
use crate::{
    DiagnosticReport, LspClient, LspError, LspOperation, LspResponse, LspServerConfig, discovery,
};

use super::{Launch, LspServerManager, Phase, ServerId, ServerStatus, Startup, wait_for_start};

/// A failure is kept alongside the corresponding server, even when other servers succeed.
pub type ServerResult<T> = (ServerId, Result<T, LspError>);

impl LspServerManager {
    /// Lists known instances individually so progress from different project roots stays distinct.
    pub async fn all_statuses(&self) -> Vec<(ServerId, ServerStatus)> {
        let mut servers = self.servers.lock().await;
        servers
            .iter_mut()
            .map(|(id, server)| {
                server.refresh(self.policy.failure_cooldown);
                (id.clone(), server.status())
            })
            .collect()
    }

    /// Starts all matching configured and discovered servers in parallel.
    pub async fn clients_for_file(
        &self,
        path: &Path,
        cancellation: &CancellationToken,
    ) -> Vec<ServerResult<Arc<LspClient>>> {
        self.for_file_all(path, cancellation, None, true, |client| async move {
            Ok(client)
        })
        .await
    }

    /// Sends a document request to every matching server and preserves each server's outcome.
    pub async fn request_all(
        &self,
        path: &Path,
        method: &str,
        params: Value,
        cancellation: &CancellationToken,
    ) -> Vec<ServerResult<Value>> {
        let (path_for_request, method, token) =
            (path.to_owned(), method.to_owned(), cancellation.clone());
        self.for_file_all(path, cancellation, None, true, move |client| {
            let (path, method, params, token) = (
                path_for_request.clone(),
                method.clone(),
                params.clone(),
                token.clone(),
            );
            async move {
                client
                    .request_for_file(&path, &method, params, &token)
                    .await
            }
        })
        .await
    }

    /// Synchronizes a saved file to matching servers and waits for their diagnostics.
    /// The per-server timeout covers startup, synchronization and diagnostic collection.
    pub async fn notify_file_saved_and_diagnose(
        &self,
        path: &Path,
        quiet_window: Duration,
        timeout: Duration,
        cancellation: &CancellationToken,
    ) -> Vec<ServerResult<DiagnosticReport>> {
        let (saved_path, token) = (path.to_owned(), cancellation.clone());
        let run = move |client: Arc<LspClient>| {
            let (path, token) = (saved_path.clone(), token.clone());
            async move {
                client
                    .notify_file_saved_and_diagnose(&path, quiet_window, timeout, &token)
                    .await
            }
        };
        let discover_unconfigured = self
            .config
            .servers
            .values()
            .all(|server| server.command.trim().is_empty());
        self.for_file_all(
            path,
            cancellation,
            Some(timeout),
            discover_unconfigured,
            run,
        )
        .await
    }

    fn configured_servers_for_file(&self, path: &Path) -> Vec<(String, Launch)> {
        self.config
            .servers_for_file(path)
            .map(|(name, config)| (name.to_owned(), Launch::configured(config.clone())))
            .collect()
    }

    async fn for_file_all<
        T: Send + 'static,
        F: Future<Output = Result<T, LspError>> + Send + 'static,
    >(
        &self,
        path: &Path,
        cancellation: &CancellationToken,
        timeout: Option<Duration>,
        discover_unconfigured: bool,
        run: impl Fn(Arc<LspClient>) -> F + Send + Sync + Clone + 'static,
    ) -> Vec<ServerResult<T>> {
        let mut configs = self.configured_servers_for_file(path);
        let discovered = discovery::discover_all_for_file(
            path,
            &self.workspace_root,
            self.discovery_policy,
            &self.config,
            |name| {
                (!discover_unconfigured && !self.config.servers.contains_key(name))
                    || self
                        .config
                        .servers
                        .values()
                        .any(|server| discovery::command_matches_name(&server.command, name))
            },
        )
        .await;
        configs.extend(discovered.into_iter().map(|(name, config)| {
            (
                name.to_owned(),
                Launch::discovered(
                    config,
                    name,
                    path,
                    self.discovery_policy,
                    Arc::clone(&self.config),
                ),
            )
        }));
        self.run_for_file(path, configs, cancellation, timeout, run)
            .await
    }

    async fn run_for_file<
        T: Send + 'static,
        F: Future<Output = Result<T, LspError>> + Send + 'static,
    >(
        &self,
        path: &Path,
        configs: Vec<(String, Launch)>,
        cancellation: &CancellationToken,
        timeout: Option<Duration>,
        run: impl Fn(Arc<LspClient>) -> F + Send + Sync + Clone + 'static,
    ) -> Vec<ServerResult<T>> {
        let mut tasks = Vec::new();
        for (name, launch) in configs {
            let id = ServerId {
                name,
                project_root: launch
                    .config
                    .resolve_project_root(path, &self.workspace_root)
                    .await,
            };
            let (manager, key, token, run) =
                (self.clone(), id.clone(), cancellation.clone(), run.clone());
            let task = async move {
                let operation = async {
                    let client = manager.ensure_server(key, launch).await?;
                    run(client).await
                };
                tokio::select! {
                    biased;
                    () = token.cancelled() => Err(LspError::Cancelled),
                    result = async {
                        if let Some(timeout) = timeout {
                            tokio::time::timeout(timeout, operation).await.map_err(|_| {
                                LspError::timeout("collect saved file diagnostics", timeout)
                            })?
                        } else {
                            operation.await
                        }
                    } => result,
                }
            };
            tasks.push((id, task));
        }
        run_parallel(tasks).await
    }

    /// Searches configured servers and discovered project roots that have already been routed.
    pub async fn workspace_symbols_all(
        &self,
        query: &str,
        cancellation: &CancellationToken,
    ) -> Vec<ServerResult<Vec<SymbolInformation>>> {
        let mut configs: Vec<_> = self
            .servers
            .lock()
            .await
            .iter()
            .map(|(id, active)| (id.clone(), active.launch.clone()))
            .collect();
        for (name, config) in &self.config.servers {
            if !config.disabled
                && !config.command.trim().is_empty()
                && !configs.iter().any(|(id, _)| &id.name == name)
            {
                configs.push((
                    ServerId {
                        name: name.clone(),
                        project_root: self.workspace_root.clone(),
                    },
                    Launch::configured(config.clone()),
                ));
            }
        }
        run_parallel(configs.into_iter().map(|(id, launch)| {
            let (manager, key, token, query) = (self.clone(), id.clone(), cancellation.clone(), query.to_owned());
            let task = async move {
                tokio::select! {
                    biased;
                    () = token.cancelled() => Err(LspError::Cancelled),
                    result = async {
                        let client = manager.ensure_server(key, launch).await?;
                        let method = LspOperation::WorkspaceSymbol.method();
                        let capability = &client.server_capabilities()["workspaceSymbolProvider"];
                        if (capability.is_null() || capability == false) && client.dynamic_registrations(method).is_empty() {
                            return Ok(Vec::new());
                        }
                        let value = client.request(method, json!({"query": query}), &token).await?;
                        match LspOperation::WorkspaceSymbol.normalize(value, "")? {
                            LspResponse::WorkspaceSymbols(symbols) => Ok(symbols),
                            _ => unreachable!("workspace/symbol normalizes to workspace symbols"),
                        }
                    } => result,
                }
            };
            (id, task)
        })).await
    }

    /// Restarts exactly one project instance and reopens its previously tracked documents.
    pub async fn restart_server(&self, id: &ServerId) -> Result<bool, LspError> {
        let result = {
            let _lifecycle = self.lifecycle.read().await;
            let mut servers = self.servers.lock().await;
            let Some(active) = servers.get_mut(id) else {
                return Ok(false);
            };
            active.refresh(self.policy.failure_cooldown);
            let previous = active.stop();
            let startup = Startup::spawn(
                active.launch.clone(),
                id.project_root.clone(),
                self.workspace_root.clone(),
                None,
                None,
                Some(previous),
            );
            let result = startup.result.clone();
            active.phase = Phase::Starting(startup);
            result
        };
        wait_for_start(result).await.map(|_| true)
    }

    /// Refreshes running projects and clears failure backoff so changed installations can be retried.
    pub async fn reload_workspace(&self) -> Result<(), LspError> {
        let running = {
            let _lifecycle = self.lifecycle.read().await;
            let mut servers = self.servers.lock().await;
            let mut running = Vec::new();
            for (id, server) in servers.iter_mut() {
                server.refresh(self.policy.failure_cooldown);
                match &server.phase {
                    Phase::Running { client, .. } => {
                        running.push((id.clone(), Arc::clone(client), server.launch.config.clone()))
                    }
                    Phase::Failed { .. } | Phase::Backoff { .. } => {
                        server.stop();
                    }
                    _ => {}
                }
            }
            running
        };
        let results = run_parallel(
            running
                .into_iter()
                .map(|(id, client, config)| (id, reload(client, config))),
        )
        .await;
        results.into_iter().try_for_each(|(_, result)| result)
    }

    /// Reaps unleased instances that have had no requests or notifications during the configured idle interval.
    pub async fn reap_idle_servers(&self) -> Result<Vec<ServerId>, LspError> {
        if self.policy.idle_timeout.is_zero() {
            return Ok(Vec::new());
        }
        let lifecycle = Arc::clone(&self.lifecycle).write_owned().await;
        let mut phases = Vec::new();
        for (id, server) in self.servers.lock().await.iter_mut() {
            server.refresh(self.policy.failure_cooldown);
            if let Phase::Running { client, .. } = &server.phase
                && Arc::strong_count(client) == 1
                && client.is_idle(self.policy.idle_timeout)
            {
                phases.push((id.clone(), server.stop()));
            }
        }
        let servers = Arc::clone(&self.servers);
        tokio::spawn(async move {
            let _lifecycle = lifecycle;
            let results =
                run_parallel(phases.into_iter().map(|(id, phase)| (id, phase.shutdown()))).await;
            let mut ids = Vec::new();
            let mut first_error = None;
            for (id, result) in results {
                if let Err(error) = result {
                    servers.lock().await[&id].shutdown_error = Some(error.clone());
                    first_error.get_or_insert(error);
                } else {
                    ids.push(id);
                }
            }
            first_error.map_or(Ok(ids), Err)
        })
        .await
        .map_err(|error| LspError::io("reap idle servers", std::io::Error::other(error)))?
    }
}

async fn reload(client: Arc<LspClient>, config: LspServerConfig) -> Result<(), LspError> {
    let cancellation = CancellationToken::new();
    if discovery::command_matches_name(&config.command, "rust-analyzer") {
        match client
            .request("rust-analyzer/reloadWorkspace", Value::Null, &cancellation)
            .await
        {
            Ok(_) => return Ok(()),
            Err(LspError::Rpc { code: -32601, .. }) => {}
            Err(error) => return Err(error),
        }
    }
    client.refresh_configuration()?;
    let mut result = Ok(());
    for path in client.open_document_paths() {
        result = result.and(client.open_document(&path, &cancellation).await.map(|_| ()));
    }
    result
}

async fn run_parallel<T: Send + 'static>(
    tasks: impl IntoIterator<
        Item = (
            ServerId,
            impl Future<Output = Result<T, LspError>> + Send + 'static,
        ),
    >,
) -> Vec<ServerResult<T>> {
    let mut set = JoinSet::new();
    let mut indexes = HashMap::new();
    let mut results = Vec::new();
    for (id, task) in tasks {
        indexes.insert(set.spawn(task).id(), results.len());
        results.push((id, None));
    }
    while let Some(result) = set.join_next_with_id().await {
        let (id, result) = match result {
            Ok((id, result)) => (id, result),
            Err(error) => (
                error.id(),
                Err(LspError::io(
                    "run server task",
                    std::io::Error::other(error),
                )),
            ),
        };
        results[indexes[&id]].1 = Some(result);
    }
    results
        .into_iter()
        .map(|(id, result)| (id, result.expect("each server task finished")))
        .collect()
}
