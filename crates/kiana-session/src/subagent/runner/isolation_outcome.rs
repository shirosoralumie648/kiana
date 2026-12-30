//! 在运行前记录隔离工作区基线，结束时根据执行结果和工作区变化进行收尾。

use std::sync::Arc;

use super::SubagentIsolationOutcome;
use crate::subagent::isolation::handoff::{
    HandoffSidecar, SIDECAR_VERSION, remove_handoff_sidecar,
    save_handoff_sidecar_preserving_baseline,
};
use crate::subagent::isolation::{
    IsolatedWorkspace, WorkspaceBaseline, WorkspaceDelta, WorkspaceDeltaSummary, capture_delta,
    workspace_has_changes,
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

fn persist_delta_provenance(
    runtime: &Arc<SubagentRuntime>,
    workspace: &IsolatedWorkspace,
    baseline: &WorkspaceBaseline,
    delta: &WorkspaceDelta,
) {
    let link = runtime.transcript_link();
    let ownership = workspace.ownership();
    let context = crate::provenance::ProvenanceContext {
        session_id: Some(link.parent_session_id.clone()),
        run_id: Some(link.child_session_id.clone()),
        agent_id: Some(format!("subagent:{}:{}", link.agent, link.child_session_id)),
        worktree_id: Some(ownership.id.clone()),
        ..Default::default()
    };
    let storage_path = (runtime.session_file().is_some() && !crate::provenance::is_ephemeral_env())
        .then(|| {
            let base_dir = runtime
                .parent()
                .receipt_agent_dir
                .as_deref()
                .map(|agent_dir| agent_dir.join("continuity"))
                .unwrap_or_else(|| ownership.state_dir.clone());
            crate::provenance::FileProvenanceLedger::default_storage_path(
                &base_dir,
                &ownership.original_root,
            )
        });
    let _ = delta.persist_provenance(
        baseline,
        &ownership.original_root,
        storage_path.as_deref(),
        &context,
    );
}

pub(super) async fn finish(
    runtime: &Arc<SubagentRuntime>,
    baseline: Option<Result<WorkspaceBaseline, String>>,
) -> Option<SubagentIsolationOutcome> {
    let baseline = baseline?;
    let workspace = runtime.isolated_workspace()?;
    let capture_workspace = workspace.clone();
    let capture_runtime = Arc::clone(runtime);
    let (delta, retention, sidecar_result) = tokio::task::spawn_blocking(move || {
        let sidecar_baseline = baseline.clone().ok();
        let delta = baseline.and_then(|baseline| {
            capture_delta(
                capture_workspace.repo_root(),
                &baseline,
                capture_runtime.isolation_options(),
            )
            .map(|delta| {
                let file_deltas = delta.extract_file_deltas();
                if !file_deltas.is_empty() {
                    persist_delta_provenance(
                        &capture_runtime,
                        &capture_workspace,
                        &baseline,
                        &delta,
                    );
                }
                WorkspaceDeltaSummary {
                    base_head: baseline.repo.head,
                    changed_files: delta.changed_files,
                    file_deltas,
                }
            })
            .map_err(|error| error.to_string())
        });
        // Keep the checkout if capture failed. Git's status check also preserves ignored files
        // and commits that have no net file changes.
        let needs_retention = delta.as_ref().map_or(true, |summary| {
            !summary.changed_files.is_empty() || workspace_has_changes(&capture_workspace)
        });
        let retention = needs_retention.then(|| capture_runtime.retain_isolation());
        let sidecar_result = match &retention {
            Some(Ok(())) => sidecar_baseline
                .ok_or_else(|| "baseline capture failed".to_string())
                .and_then(|baseline| {
                    let ownership = capture_workspace.ownership();
                    save_handoff_sidecar_preserving_baseline(&HandoffSidecar {
                        version: SIDECAR_VERSION,
                        id: ownership.id.clone(),
                        state_dir: ownership.state_dir.clone(),
                        baseline,
                        acceptance_criteria: capture_runtime.acceptance_criteria().to_vec(),
                        agent: capture_runtime.transcript_link().agent.clone(),
                        task_description: String::new(),
                    })
                    .map_err(|error| error.to_string())
                }),
            // 保留失败时不覆盖可能仍然有效的旧交接记录。
            Some(Err(_)) => Ok(()),
            None => {
                let ownership = capture_workspace.ownership();
                let _ = remove_handoff_sidecar(&ownership.state_dir, &ownership.id);
                Ok(())
            }
        };
        (delta, retention, sidecar_result)
    })
    .await
    .unwrap_or_else(|error| {
        (
            Err(error.to_string()),
            Some(runtime.retain_isolation()),
            Ok(()),
        )
    });

    let retained = matches!(&retention, Some(Ok(())));
    let mut retain_error = retention
        .and_then(Result::err)
        .map(|error| error.to_string());
    if retained && let Err(error) = sidecar_result {
        retain_error = Some(format!(
            "隔离副本交接记录写入失败（没有旧记录时合并将按 HEAD 估算基线）：{error}"
        ));
    }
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
