//! 将父会话的沙箱约束映射到执行者工作区，处理根目录变更与不可读路径。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, AgentToolUpdateCallback,
    BoxFuture,
};
use kiana_policy::{
    PermissionMode, PermissionPolicy, PermissionRequest, PermissionRule, RuleDecision,
};
use kiana_sandbox::{
    ExecutionPolicy, SandboxBackend, SandboxLaunchConfig, SandboxManager, SandboxPolicy, ToolInput,
    default_protected_subpaths,
};
use kiana_tools::apply_patch::{ApplyPatchToolOptions, create_apply_patch_tool};
use kiana_tools::definition::{OutputBudgetOptions, wrap_agent_tool_with_output_budget};
use kiana_tools::find::PathFilter;
use kiana_tools::index::{
    ToolsOptions, create_bash_tool, create_edit_tool, create_find_tool, create_grep_tool,
    create_ls_tool, create_notebook_edit_tool, create_power_shell_tool, create_read_tool,
    create_write_tool,
};
use kiana_tools::path_utils::resolve_read_path;
use kiana_tools::read::ReadStateRegistry;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::workspace_confinement::{SPACE_PATH_DENIAL, WorkspaceConfinement};

use super::{SubagentError, SubagentParentContext, SubagentPermissionContext, ToolPool};

pub(crate) fn bind_permission_root(policy: &mut PermissionPolicy, source: &Path, root: &Path) {
    bind_permission_roots(policy, &[source], root);
}

pub(crate) fn bind_permission_roots(policy: &mut PermissionPolicy, sources: &[&Path], root: &Path) {
    policy.workspace_roots = vec![root.into()];
    if sources == [root] {
        return;
    }
    let canonical_source = sources
        .first()
        .and_then(|source| source.canonicalize().ok());
    let rules = policy
        .rules
        .iter()
        .filter_map(|rule| {
            let PermissionRule::PathPrefix {
                prefix,
                actions,
                decision,
                reason,
            } = rule
            else {
                return None;
            };
            if *decision == RuleDecision::Allow {
                return None;
            }
            let relative = sources
                .iter()
                .copied()
                .chain(canonical_source.as_deref())
                .find_map(|base| {
                    prefix
                        .strip_prefix(base)
                        .ok()
                        .or_else(|| base.starts_with(prefix).then_some(Path::new("")))
                })?;
            Some(PermissionRule::PathPrefix {
                prefix: root.join(relative),
                actions: actions.clone(),
                decision: *decision,
                reason: reason.clone(),
            })
        })
        .collect::<Vec<_>>();
    policy.rules.extend(rules);
}

pub(crate) fn remap_unreadable_path(
    path: &Path,
    cwd: &Path,
    source: &Path,
    canonical_source: Option<&Path>,
    root: &Path,
) -> Vec<PathBuf> {
    if source == root {
        return Vec::new();
    }
    let mut remapped = Vec::new();
    let absolute = cwd.join(path);
    let canonical_path = std::fs::canonicalize(&absolute).ok();
    for candidate in [Some(&absolute), canonical_path.as_ref()]
        .into_iter()
        .flatten()
    {
        for base in [Some(source), canonical_source].into_iter().flatten() {
            if let Ok(relative) = candidate.strip_prefix(base) {
                remapped.push(root.join(relative));
            } else if base.starts_with(candidate) {
                remapped.push(root.to_path_buf());
            }
        }
    }
    remapped
}

#[derive(Clone)]
pub(crate) struct SandboxSnapshot {
    pub(crate) execution: ExecutionPolicy,
    pub(crate) launch: SandboxLaunchConfig,
    pub(crate) shell_blocked: bool,
    pub(crate) parent_source_cwd: PathBuf,
    pub(crate) tools: ToolsOptions,
    pub(crate) apply_patch: ApplyPatchToolOptions,
    pub(crate) output_budget: Option<OutputBudgetOptions>,
    pub(crate) background_manager: Option<Arc<crate::background::BackgroundTaskManager>>,
}

impl SubagentParentContext {
    pub(super) fn validate_confinement(&self) -> Result<(), SubagentError> {
        if self
            .confinement
            .as_ref()
            .is_some_and(|bound| !bound.contains(&self.cwd))
        {
            return Err(SubagentError::Agent {
                message: SPACE_PATH_DENIAL.to_owned(),
            });
        }
        Ok(())
    }
}

impl SandboxSnapshot {
    fn child_policy(
        &self,
        root: &Path,
        parent_mode: PermissionMode,
        effective_mode: PermissionMode,
        remapped: bool,
    ) -> SandboxPolicy {
        self.child_policy_from(
            &self.parent_source_cwd,
            root,
            parent_mode,
            effective_mode,
            remapped,
        )
    }

    fn child_policy_from(
        &self,
        source: &Path,
        root: &Path,
        parent_mode: PermissionMode,
        effective_mode: PermissionMode,
        remapped: bool,
    ) -> SandboxPolicy {
        let parent_policy = self.execution.policy();
        let canonical_source = source.canonicalize().ok();
        let remap = |path: &Path| {
            remap_unreadable_path(path, source, source, canonical_source.as_deref(), root)
        };
        let parent_full_access = parent_policy.label() == "danger-full-access";
        let child = if effective_mode == PermissionMode::ReadOnly
            || parent_policy.label() == "read-only"
            || (parent_full_access && self.shell_blocked)
        {
            SandboxPolicy::read_only()
        } else if parent_full_access && effective_mode == parent_mode {
            return parent_policy
                .clone()
                .with_inherited_unreadable_paths(parent_policy, remap);
        } else if remapped || parent_full_access {
            let mut protected = default_protected_subpaths(root);
            protected.extend(parent_policy.read_only_subpaths().iter().flat_map(|path| {
                let absolute = source.join(path);
                let mapped = remap(&absolute);
                // Paths outside the child writable root are already read-only.
                absolute
                    .starts_with(root)
                    .then_some(absolute)
                    .into_iter()
                    .chain(mapped)
            }));
            protected.sort_unstable();
            protected.dedup();
            SandboxPolicy::workspace_write_with_roots(vec![root.into()])
                .with_read_only_subpaths(protected)
        } else {
            return parent_policy.clone();
        };
        let child = if effective_mode == PermissionMode::ReadOnly {
            child
        } else {
            let child = child.with_network_policy(parent_policy.network_policy());
            match parent_policy.managed_proxy() {
                Some(proxy) => child.with_managed_proxy(proxy.clone()),
                None => child,
            }
        };
        child
            .with_readable_paths(parent_policy.readable_paths().to_vec())
            .with_inherited_unreadable_paths(parent_policy, remap)
    }

    fn bind(
        &self,
        parent: &SubagentParentContext,
        effective_mode: PermissionMode,
        remapped: bool,
    ) -> (Arc<ExecutionPolicy>, Arc<SandboxManager>) {
        let policy = self.child_policy(
            &parent.cwd,
            parent.permission_mode,
            effective_mode,
            remapped,
        );
        let execution = Arc::new(self.execution.rebind(policy.clone(), &parent.cwd));
        let mut launch = self.launch.clone();
        if self.shell_blocked {
            launch.requested_backend = SandboxBackend::None;
        }
        let manager = Arc::new(SandboxManager::from_config(
            policy,
            parent.cwd.clone(),
            launch,
        ));
        (execution, manager)
    }

    /// 为合并后检查构造绑定到临时合并树的沙箱管理器，沿用父会话的沙箱策略与启动配置。
    ///
    /// `source_root` 是父会话里的仓库根，`root` 是临时合并树里对应的根；只读子路径和
    /// 不可读路径都按同一映射换算，避免检查写到原项目。
    pub(crate) fn bind_workspace_root(
        &self,
        source_root: &Path,
        root: &Path,
        parent_mode: PermissionMode,
        effective_mode: PermissionMode,
    ) -> Arc<SandboxManager> {
        let policy = self.child_policy_from(source_root, root, parent_mode, effective_mode, true);
        let mut launch = self.launch.clone();
        if self.shell_blocked {
            launch.requested_backend = SandboxBackend::None;
        }
        Arc::new(SandboxManager::from_config(
            policy,
            root.to_path_buf(),
            launch,
        ))
    }

    pub(super) fn rebuild_tools(
        &self,
        parent: &SubagentParentContext,
        pool: ToolPool,
        permissions: &SubagentPermissionContext,
        confinement: Option<WorkspaceConfinement>,
        remapped: bool,
    ) -> (ToolPool, Arc<ExecutionPolicy>, Arc<ReadStateRegistry>) {
        let (execution, sandbox) = self.bind(parent, permissions.mode(), remapped);
        let cwd = parent.cwd.to_string_lossy();
        let state = Arc::new(ReadStateRegistry::new());
        let search_filter: PathFilter = {
            let execution = execution.clone();
            let permissions = permissions.snapshot();
            let cwd = parent.cwd.clone();
            Arc::new(move |path| {
                if confinement
                    .as_ref()
                    .is_some_and(|bound| !bound.contains(path))
                    || !read_allowed(&execution, path)
                {
                    return false;
                }
                let mut request = PermissionRequest::from_tool_call("read", &Value::Null, &cwd);
                request.paths.push(path.to_owned());
                !permissions.read_path_denied(&request)
            })
        };
        let tools = ToolPool::new(pool.all().into_iter().map(|mut tool| {
            if parent.custom_tools.contains(&tool.name) {
                return tool;
            }
            let rebuilt = match tool.name.as_str() {
                "read" => {
                    let mut options = self.tools.read.clone().unwrap_or_default();
                    options.read_state = Some(state.clone());
                    let mut read = create_read_tool(cwd.as_ref(), Some(options));
                    read.execute = Arc::new(ScopedRead {
                        inner: read.execute,
                        policy: execution.clone(),
                    });
                    read
                }
                "write" => {
                    let mut options = self.tools.write.clone().unwrap_or_default();
                    options.execution_policy = Some(execution.clone());
                    options.read_state = Some(state.clone());
                    options.diff_presenter = None;
                    options.diagnostics_on_edit = None;
                    create_write_tool(cwd.as_ref(), Some(options))
                }
                "edit" => {
                    let mut options = self.tools.edit.clone().unwrap_or_default();
                    options.execution_policy = Some(execution.clone());
                    options.read_state = Some(state.clone());
                    options.diff_presenter = None;
                    options.diagnostics_on_edit = None;
                    create_edit_tool(cwd.as_ref(), Some(options))
                }
                "apply_patch" => {
                    let mut options = self.apply_patch.clone();
                    options.execution_policy = Some(execution.clone());
                    options.read_state = Some(state.clone());
                    options.diagnostics_on_edit = None;
                    create_apply_patch_tool(cwd.as_ref(), Some(options))
                }
                "notebook_edit" => {
                    let mut options = self.tools.notebook_edit.clone().unwrap_or_default();
                    options.execution_policy = Some(execution.clone());
                    options.read_state = Some(state.clone());
                    create_notebook_edit_tool(cwd.as_ref(), Some(options))
                }
                "bash" => {
                    let mut options = self.tools.bash.clone().unwrap_or_default();
                    options.operations = None;
                    options.sandbox = Some(sandbox.clone());
                    options.shell_cwd = None;
                    options.workspace_roots = vec![parent.cwd.clone()];
                    create_bash_tool(cwd.as_ref(), Some(options))
                }
                "powershell" => {
                    let mut options = self.tools.powershell.clone().unwrap_or_default();
                    options.operations = None;
                    options.sandbox = Some(sandbox.clone());
                    create_power_shell_tool(cwd.as_ref(), Some(options))
                }
                "grep" => {
                    let mut options = self.tools.grep.clone().unwrap_or_default();
                    options.path_filter = Some(search_filter.clone());
                    create_grep_tool(cwd.as_ref(), Some(options))
                }
                "find" => {
                    let mut options = self.tools.find.clone().unwrap_or_default();
                    options.path_filter = Some(search_filter.clone());
                    create_find_tool(cwd.as_ref(), Some(options))
                }
                "ls" => {
                    let mut options = self.tools.ls.clone().unwrap_or_default();
                    options.path_filter = Some(search_filter.clone());
                    create_ls_tool(cwd.as_ref(), Some(options))
                }
                _ => return tool,
            };
            tool.execute = rebuilt.execute;
            let tool = apply_output_budget(tool, self.output_budget.as_ref());
            if tool.name == "bash" {
                crate::background::wrap_bash_background(
                    tool,
                    self.background_manager.clone(),
                    parent.parent_session_id.clone(),
                )
            } else {
                tool
            }
        }));
        (tools, execution, state)
    }
}

/// Shared workers inherit the parent's tool instances but have their own read scope.
/// Rebound workers must use the same registry and policy as their rebuilt edit tool.
#[derive(Clone)]
pub(super) struct WorkerEditCheck {
    pub(super) policy: Arc<ExecutionPolicy>,
    pub(super) registry: Arc<ReadStateRegistry>,
    pub(super) scope_id: String,
    pub(super) allow_read: PathFilter,
}

pub(super) fn bind_tools(
    parent: &SubagentParentContext,
    pool: ToolPool,
    permissions: &SubagentPermissionContext,
    confinement: Option<WorkspaceConfinement>,
    remapped: bool,
    scope_id: &str,
) -> (ToolPool, Option<WorkerEditCheck>) {
    let Some(snapshot) = &parent.sandbox_snapshot else {
        return (pool, None);
    };
    let mode = permissions.mode();
    let (pool, policy, registry) =
        if remapped || mode == PermissionMode::ReadOnly || mode != parent.permission_mode {
            snapshot.rebuild_tools(parent, pool, permissions, confinement.clone(), remapped)
        } else {
            let Some(options) = &snapshot.tools.edit else {
                return (pool, None);
            };
            let (Some(policy), Some(state)) = (&options.execution_policy, &options.read_state)
            else {
                return (pool, None);
            };
            (pool, policy.clone(), state.clone())
        };
    let permissions = permissions.snapshot();
    let cwd = parent.cwd.clone();
    let allow_read: PathFilter = Arc::new(move |path| {
        let mut request = PermissionRequest::from_tool_call("read", &Value::Null, &cwd);
        request.paths.push(path.to_owned());
        confinement
            .as_ref()
            .is_none_or(|bound| bound.contains(path))
            && !permissions.read_path_denied(&request)
    });
    (
        pool,
        Some(WorkerEditCheck {
            policy,
            registry,
            scope_id: scope_id.to_owned(),
            allow_read,
        }),
    )
}

fn apply_output_budget(tool: AgentTool, budget: Option<&OutputBudgetOptions>) -> AgentTool {
    if tool.name == "read" {
        return tool;
    }
    match budget {
        Some(options) => wrap_agent_tool_with_output_budget(tool, options.clone()),
        None => tool,
    }
}

fn read_allowed(policy: &ExecutionPolicy, path: &Path) -> bool {
    policy
        .resolve(
            "read",
            &ToolInput::FileRead {
                paths: &[path.into()],
            },
        )
        .is_allowed()
}

struct ScopedRead {
    inner: Arc<dyn AgentToolExecute>,
    policy: Arc<ExecutionPolicy>,
}

impl AgentToolExecute for ScopedRead {
    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        args: Value,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            if let Some(path) = args["path"].as_str()
                && !read_allowed(
                    &self.policy,
                    &resolve_read_path(path, &self.policy.cwd().to_string_lossy()),
                )
            {
                return Err(AgentToolError {
                    message: "Permission denied by the subagent sandbox read policy".to_owned(),
                    name: None,
                    stack: None,
                });
            }
            self.inner
                .execute(tool_call_id, args, signal, on_update)
                .await
        })
    }
}

#[cfg(test)]
mod tests;
