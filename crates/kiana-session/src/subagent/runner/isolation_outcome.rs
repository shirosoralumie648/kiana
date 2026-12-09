use std::sync::Arc;

use super::SubagentIsolationOutcome;
use crate::subagent::isolation::{
    WorkspaceBaseline, WorkspaceDeltaSummary, capture_delta, workspace_has_changes,
};
use crate::subagent::runtime::SubagentRuntime;

pub(super) async fn capture_run_baseline(
    runtime: &Arc<SubagentRuntime>,
) -> Option<Result<WorkspaceBaseline, String>> {
    let workspace = runtime.isolated_workspace()?.clone();
    // Keep the runtime alive until Git finishes, even if the runner future is dropped.
    let runtime = Arc::clone(runtime);
    Some(
        tokio::task::spawn_blocking(move || {
            workspace
                .capture_baseline(runtime.isolation_options())
                .map_err(|error| error.to_string())
        })
        .await
        .unwrap_or_else(|error| Err(error.to_string())),
    )
}

pub(super) async fn finish(
    runtime: &Arc<SubagentRuntime>,
    baseline: Option<Result<WorkspaceBaseline, String>>,
) -> Option<SubagentIsolationOutcome> {
    let baseline = baseline?;
    let workspace = runtime.isolated_workspace()?;
    let capture_workspace = workspace.clone();
    let capture_runtime = Arc::clone(runtime);
    let (delta, retention) = tokio::task::spawn_blocking(move || {
        let delta = baseline.and_then(|baseline| {
            capture_delta(
                capture_workspace.repo_root(),
                &baseline,
                capture_runtime.isolation_options(),
            )
            .map(|delta| WorkspaceDeltaSummary {
                base_head: baseline.repo.head,
                changed_files: delta.changed_files,
            })
            .map_err(|error| error.to_string())
        });
        // Keep the checkout if capture failed. Git's status check also preserves ignored files
        // and commits that have no net file changes.
        let needs_retention = delta.as_ref().map_or(true, |summary| {
            !summary.changed_files.is_empty() || workspace_has_changes(&capture_workspace)
        });
        let retention = needs_retention.then(|| capture_runtime.retain_isolation());
        (delta, retention)
    })
    .await
    .unwrap_or_else(|error| (Err(error.to_string()), Some(runtime.retain_isolation())));

    let retained = matches!(&retention, Some(Ok(())));
    let retain_error = retention
        .and_then(Result::err)
        .map(|error| error.to_string());
    let (delta, delta_error) = match delta {
        Ok(delta) => (Some(delta), None),
        Err(error) => (None, Some(error)),
    };
    Some(SubagentIsolationOutcome {
        path: workspace.root().to_string_lossy().into_owned(),
        backend: workspace.backend(),
        retained,
        retain_error,
        delta,
        delta_error,
    })
}
