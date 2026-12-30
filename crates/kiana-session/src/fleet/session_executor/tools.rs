//! Enforce the fleet write scope where resolved tool arguments reach the native tool.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
    BoxFuture, ConcurrencySafety,
};
use kiana_policy::{
    PermissionDecision, PermissionEngine, PermissionMode, PermissionRequest, sensitive_path_reason,
};
use kiana_sandbox::{
    ExecutionPolicy, SandboxManager, SandboxPolicy, ToolInput, default_protected_subpaths,
};
use kiana_tools::apply_patch::{ApplyPatchToolOptions, create_apply_patch_tool, preview_patch};
use kiana_tools::bash::{BashToolOptions, create_bash_tool};
use kiana_tools::edit::{EditToolOptions, create_edit_tool};
use kiana_tools::find::{FindToolOptions, PathFilter, create_find_tool};
use kiana_tools::grep::{GrepToolOptions, create_grep_tool};
use kiana_tools::index::streaming_parser::{Hunk, ParseMode};
use kiana_tools::ls::{LsToolOptions, create_ls_tool};
use kiana_tools::path_utils::{resolve_read_path, resolve_to_cwd};
use kiana_tools::read::{ReadStateRegistry, ReadToolOptions, create_read_tool};
use kiana_tools::write::{WriteToolOptions, create_write_tool};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::fleet::batch_read::BatchReadOperations;
use crate::fleet::batch_read::{ReadEvidence, with_call_id};
use crate::fleet::{AgentConfiguration, scope};
use crate::subagent::runtime::remap_unreadable_path;
use crate::subagent::{SubagentParentContext, ToolPool};

pub(super) fn is_read_tool(name: &str) -> bool {
    matches!(name, "read" | "grep" | "find" | "ls")
}

pub(super) async fn scoped_pool(
    parent: &SubagentParentContext,
    source: &Path,
    root: &Path,
    parent_policy: &ExecutionPolicy,
    configuration: &AgentConfiguration,
    batch: Option<Arc<ReadEvidence>>,
    workflow_read_only: bool,
) -> ToolPool {
    let policy = scoped_policy(parent_policy, source, root, vec![root.into()]);
    let writable = !workflow_read_only
        && configuration.permission_mode != PermissionMode::ReadOnly
        && parent.permission_mode != PermissionMode::ReadOnly
        && !policy.writable_roots().is_empty()
        && !configuration.write_scope.is_empty();
    let boundary = Arc::new(FileBoundary {
        policy: Arc::new(ExecutionPolicy::new(policy, &parent.cwd)),
        root: root.into(),
        scope: configuration.write_scope.clone(),
    });
    let read_state = Arc::new(ReadStateRegistry::new());
    let path_filter = scoped_read_path_filter(parent, &boundary, root, configuration, false);
    let shell_filter = scoped_read_path_filter(parent, &boundary, root, configuration, true);

    let mut tools = Vec::new();
    for tool in parent.tools.iter() {
        if parent.custom_tools.contains(&tool.name)
            || !configuration.tools.contains(&tool.name)
            || (batch.is_some() && tool.name != "read")
        {
            continue;
        }
        let scoped = match tool.name.as_str() {
            "grep" | "find" | "ls" => Some(scoped_search_tool(&tool.name, &boundary, &path_filter)),
            "read" => Some(scoped_file_tool(
                &tool.name,
                &boundary,
                &read_state,
                Some(&path_filter),
                batch.clone(),
            )),
            "write" | "edit" | "apply_patch" if writable => Some(scoped_file_tool(
                &tool.name,
                &boundary,
                &read_state,
                None,
                None,
            )),
            "bash" if writable => {
                scoped_shell(
                    parent,
                    source,
                    root,
                    parent_policy,
                    configuration,
                    &read_state,
                    &shell_filter,
                )
                .await
            }
            _ => None,
        };
        tools.extend(scoped);
    }
    ToolPool::new(tools)
}

fn scoped_read_path_filter(
    parent: &SubagentParentContext,
    boundary: &Arc<FileBoundary>,
    root: &Path,
    configuration: &AgentConfiguration,
    require_allow: bool,
) -> PathFilter {
    let policy = Arc::clone(&boundary.policy);
    let workspace_roots = parent
        .permission_policy
        .as_ref()
        .map(|policy| policy.workspace_roots.clone())
        .filter(|roots| !roots.is_empty())
        .unwrap_or_else(|| vec![root.to_path_buf()]);
    let effective_mode = if parent.permission_mode == PermissionMode::ReadOnly
        || configuration.permission_mode == PermissionMode::ReadOnly
    {
        PermissionMode::ReadOnly
    } else if configuration.permission_mode.is_bypass() {
        parent.permission_mode
    } else {
        configuration.permission_mode
    };
    let engine = parent
        .permission_policy
        .clone()
        .map(|mut permission_policy| {
            permission_policy.mode = effective_mode;
            Arc::new(PermissionEngine::new(permission_policy))
        });
    let allow_bypass = effective_mode.is_bypass();
    let cwd = parent.cwd.clone();
    Arc::new(move |path: &Path| {
        if !policy
            .resolve(
                "read",
                &ToolInput::FileRead {
                    paths: &[path.to_path_buf()],
                },
            )
            .is_allowed()
        {
            return false;
        }
        if !allow_bypass && sensitive_path_reason(path, &workspace_roots).is_some() {
            return false;
        }
        let Some(engine) = &engine else {
            return !require_allow;
        };
        let mut request = PermissionRequest::from_tool_call("read", &Value::Null, &cwd);
        request.paths.push(path.to_owned());
        match engine.evaluate(&request) {
            PermissionDecision::Allow { .. } => true,
            PermissionDecision::Ask { .. } => !require_allow,
            PermissionDecision::Deny { .. } => false,
        }
    })
}

fn scoped_search_tool(
    name: &str,
    boundary: &Arc<FileBoundary>,
    path_filter: &PathFilter,
) -> AgentTool {
    let cwd = boundary.policy.cwd().to_string_lossy();
    let path_filter = Some(Arc::clone(path_filter));
    match name {
        "grep" => create_grep_tool(
            cwd,
            Some(GrepToolOptions {
                path_filter,
                ..Default::default()
            }),
        ),
        "find" => create_find_tool(
            cwd,
            Some(FindToolOptions {
                path_filter,
                ..Default::default()
            }),
        ),
        "ls" => create_ls_tool(
            cwd,
            Some(LsToolOptions {
                path_filter,
                ..Default::default()
            }),
        ),
        _ => unreachable!("only search tools are constructed here"),
    }
}

fn scoped_file_tool(
    name: &str,
    boundary: &Arc<FileBoundary>,
    state: &Arc<ReadStateRegistry>,
    path_filter: Option<&PathFilter>,
    batch: Option<Arc<ReadEvidence>>,
) -> AgentTool {
    let cwd = boundary.policy.cwd().to_string_lossy();
    let read_state = Some(state.clone());
    let execution_policy = Some(boundary.policy.clone());
    let mut tool = match name {
        "read" => create_read_tool(
            cwd,
            Some(ReadToolOptions {
                read_state,
                path_filter: path_filter.cloned(),
                operations: batch.as_ref().map(|evidence| {
                    Arc::new(BatchReadOperations {
                        evidence: evidence.clone(),
                    }) as Arc<dyn kiana_tools::read::ReadOperations>
                }),
                ..Default::default()
            }),
        ),
        "write" => create_write_tool(
            cwd,
            Some(WriteToolOptions {
                execution_policy,
                read_state,
                ..Default::default()
            }),
        ),
        "edit" => create_edit_tool(
            cwd,
            Some(EditToolOptions {
                execution_policy,
                read_state,
                ..Default::default()
            }),
        ),
        "apply_patch" => create_apply_patch_tool(
            cwd,
            Some(ApplyPatchToolOptions {
                execution_policy,
                read_state,
                require_read: Some(true),
                ..Default::default()
            }),
        ),
        _ => unreachable!("only file tools are constructed here"),
    };
    tool.execute = Arc::new(ScopedFile {
        name: tool.name.clone(),
        boundary: boundary.clone(),
        execute: tool.execute.clone(),
        batch,
    });
    tool
}

async fn scoped_shell(
    parent: &SubagentParentContext,
    source: &Path,
    root: &Path,
    policy: &ExecutionPolicy,
    configuration: &AgentConfiguration,
    read_state: &Arc<ReadStateRegistry>,
    read_filter: &PathFilter,
) -> Option<AgentTool> {
    let roots = configuration
        .write_scope
        .iter()
        .map(|scope| {
            if scope == "**" {
                return Some(root.to_owned());
            }
            let directory = scope.strip_suffix("/**")?;
            let target = std::fs::canonicalize(root.join(directory)).ok()?;
            (relative_name(root, &target).as_deref() == Some(directory) && target.is_dir())
                .then_some(target)
        })
        .collect::<Option<Vec<_>>>()?;
    let policy = scoped_policy(policy, source, root, roots);
    let cwd = parent.cwd.clone();
    let sandbox = tokio::task::spawn_blocking(move || SandboxManager::new(policy, cwd))
        .await
        .inspect_err(|error| {
            kiana_config::logging::log(
                kiana_config::logging::LogLevel::Warn,
                "fleet",
                &format!("Cannot probe the fleet shell sandbox: {error}"),
            );
        })
        .ok()?;
    if !sandbox.sandbox_type().enforces_read_only_subpaths() {
        return None;
    }
    Some(create_bash_tool(
        parent.cwd.to_string_lossy(),
        Some(BashToolOptions {
            read_changes: Some((Arc::clone(read_state), Arc::clone(read_filter))),
            command_prefix: parent.shell_command_prefix.clone(),
            expose_session_environment: false,
            sandbox: Some(Arc::new(sandbox)),
            ..Default::default()
        }),
    ))
}

fn scoped_policy(
    policy: &ExecutionPolicy,
    source: &Path,
    root: &Path,
    writable: Vec<PathBuf>,
) -> SandboxPolicy {
    let parent_policy = policy.policy();
    let canonical_source = (source != root)
        .then(|| std::fs::canonicalize(source).ok())
        .flatten();
    let inherit_unreadable = |scoped: SandboxPolicy| {
        scoped
            .with_readable_paths(parent_policy.readable_paths().to_vec())
            .with_inherited_unreadable_paths(parent_policy, |path| {
                remap_unreadable_path(
                    path,
                    policy.cwd(),
                    source,
                    canonical_source.as_deref(),
                    root,
                )
            })
    };
    let writable = match parent_policy.label() {
        "workspace-write" => {
            intersect_writable_roots(parent_policy.writable_roots(), &writable, source, root)
        }
        "danger-full-access"
            if policy
                .resolve("read", &ToolInput::FileRead { paths: &[] })
                .is_allowed() =>
        {
            writable
        }
        _ => Vec::new(),
    };
    if writable.is_empty() {
        return inherit_unreadable(SandboxPolicy::read_only());
    }
    let mut protected = default_protected_subpaths(root);
    protected.extend(
        policy
            .policy()
            .read_only_subpaths()
            .iter()
            .filter(|path| !root.starts_with(path))
            .cloned(),
    );
    protected.extend(
        policy
            .policy()
            .read_only_subpaths()
            .iter()
            .filter_map(|path| {
                path.strip_prefix(source)
                    .ok()
                    .map(|relative| root.join(relative))
            }),
    );
    for root in &writable {
        protected.extend(default_protected_subpaths(root));
    }
    // Read-only mounts and unreadable paths are mandatory for fleet shells.
    inherit_unreadable(
        SandboxPolicy::workspace_write_with_roots(writable).with_read_only_subpaths(protected),
    )
}

fn intersect_writable_roots(
    parent: &[PathBuf],
    requested: &[PathBuf],
    source: &Path,
    root: &Path,
) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for allowed in parent {
        let mapped = if let Ok(relative) = allowed.strip_prefix(source) {
            root.join(relative)
        } else if source.starts_with(allowed) {
            root.to_owned()
        } else {
            continue;
        };
        for candidate in requested {
            let intersection = if candidate.starts_with(&mapped) {
                candidate
            } else if mapped.starts_with(candidate) {
                &mapped
            } else {
                continue;
            };
            if !result.contains(intersection) {
                result.push(intersection.clone());
            }
        }
    }
    result
}

struct FileBoundary {
    policy: Arc<ExecutionPolicy>,
    root: PathBuf,
    scope: Vec<String>,
}

impl FileBoundary {
    fn check(&self, name: &str, path: &str) -> Result<(), AgentToolError> {
        let cwd = self.policy.cwd();
        let resolved = resolve_to_cwd(path, &cwd.to_string_lossy());
        let real = self
            .policy
            .resolve_write_target(name, &resolved)
            .map_err(|error| denial(error.message()))?;
        let logical = relative_name(&self.root, &resolved).ok_or_else(|| outside(path))?;
        let physical = relative_name(&self.root, &real).ok_or_else(|| outside(path))?;
        if !scope::within(&[logical, physical], &self.scope) {
            return Err(outside(path));
        }
        Ok(())
    }

    fn check_tool(&self, name: &str, args: &Value) -> Result<(), AgentToolError> {
        if name == "apply_patch" {
            let patch = args
                .get("patch")
                .and_then(Value::as_str)
                .ok_or_else(|| denial("missing patch"))?;
            for hunk in preview_patch(patch, ParseMode::Lenient)
                .map_err(|error| denial(error.to_string()))?
            {
                self.check(name, hunk.target_path())?;
                if let Hunk::UpdateFile {
                    path,
                    move_path: Some(_),
                    ..
                } = hunk
                {
                    self.check(name, &path)?;
                }
            }
            return Ok(());
        }
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| denial("missing file path"))?;
        if name == "read" {
            let path = resolve_read_path(path, &self.policy.cwd().to_string_lossy());
            return self
                .policy
                .resolve(name, &ToolInput::FileRead { paths: &[path] })
                .denial()
                .map_or(Ok(()), |error| Err(denial(error.message())));
        }
        self.check(name, path)
    }
}

struct ScopedFile {
    name: String,
    boundary: Arc<FileBoundary>,
    execute: Arc<dyn AgentToolExecute>,
    batch: Option<Arc<ReadEvidence>>,
}

impl AgentToolExecute for ScopedFile {
    fn concurrency_safety(&self, params: &Value) -> Option<ConcurrencySafety> {
        self.execute.concurrency_safety(params)
    }

    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult, AgentToolError>> {
        Box::pin(async move {
            self.boundary.check_tool(&self.name, &params)?;
            if let Some(evidence) = &self.batch {
                let path = params
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| denial("missing file path"))?;
                let resolved =
                    resolve_read_path(path, &self.boundary.policy.cwd().to_string_lossy());
                if !evidence.allows(&resolved) {
                    return Err(denial("batch read is limited to its source"));
                }
                let result = with_call_id(
                    tool_call_id.to_owned(),
                    self.execute
                        .execute(tool_call_id, params, signal, on_update),
                )
                .await;
                match &result {
                    Ok(value) => evidence.tool_output(
                        tool_call_id,
                        value.content.clone(),
                        value.is_error == Some(true),
                    ),
                    Err(_) => evidence.tool_output(tool_call_id, Vec::new(), true),
                }
                result
            } else {
                self.execute
                    .execute(tool_call_id, params, signal, on_update)
                    .await
            }
        })
    }
}

fn relative_name(cwd: &Path, path: &Path) -> Option<String> {
    let path: PathBuf = path.strip_prefix(cwd).ok()?.into();
    let components = path
        .components()
        .map(|component| match component {
            std::path::Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    (!components.is_empty()).then(|| components.join("/"))
}

fn outside(path: &str) -> AgentToolError {
    denial(format!("{path:?} is outside the fleet write scope"))
}

fn denial(message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        message: message.into(),
        name: Some("FleetWriteScope".into()),
        stack: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_policy_remaps_unreadable_paths_to_worktree_root() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let worktree = temp.path().join("worktree");
        std::fs::create_dir_all(source.join("secrets")).unwrap();
        std::fs::create_dir_all(worktree.join("secrets")).unwrap();
        let source = std::fs::canonicalize(&source).unwrap();
        let worktree = std::fs::canonicalize(&worktree).unwrap();

        let parent_sandbox = SandboxPolicy::workspace_write(&source)
            .with_unreadable_paths(vec![source.join("secrets")]);
        let parent_policy = ExecutionPolicy::new(parent_sandbox, &source);

        let mapped = scoped_policy(&parent_policy, &source, &worktree, vec![worktree.clone()]);
        let unreadable = mapped.unreadable_paths();
        assert!(unreadable.contains(&source.join("secrets")));
        assert!(unreadable.contains(&worktree.join("secrets")));

        let worker_policy = ExecutionPolicy::new(mapped, &worktree);
        assert!(
            !worker_policy
                .resolve(
                    "read",
                    &ToolInput::FileRead {
                        paths: &[worktree.join("secrets/key.txt")],
                    },
                )
                .is_allowed()
        );
        assert!(
            worker_policy
                .resolve(
                    "read",
                    &ToolInput::FileRead {
                        paths: &[worktree.join("README.md")],
                    },
                )
                .is_allowed()
        );
    }
}
