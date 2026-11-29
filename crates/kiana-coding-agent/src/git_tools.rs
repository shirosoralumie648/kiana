//! 通过宿主扩展注册只读 Git 工具。

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_config::settings::{GitSettings, GitStatusContextSettings};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::{ExtensionFactory, ExtensionToolContextApi, InlineExtension};
use kiana_session::integrations::git::{
    DEFAULT_GIT_DIFF_MAX_BYTES, GitDiffScope, GitError, GitRunner, SystemGitRunner,
    collect_git_diff, collect_git_status_snapshot, detect_repository_identity,
    format_git_status_prompt,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// 使用会话的 Git 设置和系统 runner 注册工具。
pub fn git_tools_extension_for_cwd(cwd: PathBuf, settings: &GitSettings) -> InlineExtension {
    git_tools_extension(
        cwd,
        Arc::new(SystemGitRunner::default()),
        settings.status_context.max_chars,
        DEFAULT_GIT_DIFF_MAX_BYTES,
    )
}

/// 注册 Git 差异工具，以及仅在仓库内可用的 Git 状态工具。
pub fn git_tools_extension(
    cwd: PathBuf,
    runner: Arc<dyn GitRunner>,
    status_max_chars: usize,
    diff_max_bytes: usize,
) -> InlineExtension {
    let factory: ExtensionFactory = Arc::new(move |api| {
        let cwd = cwd.clone();
        let runner = Arc::clone(&runner);
        Box::pin(async move {
            if detect_repository_identity(&cwd).ok().flatten().is_some() {
                api.register_tool(git_tool_definition(
                    "git_status",
                    "Git Status",
                    "Show the current Git branch, working tree status, and recent commits.",
                    json!({"type": "object", "properties": {}, "additionalProperties": false}),
                    GitTool {
                        cwd: cwd.clone(),
                        runner: Arc::clone(&runner),
                        query: GitQuery::Status(GitStatusContextSettings {
                            max_chars: status_max_chars,
                            max_dirty_files: usize::MAX,
                            ..Default::default()
                        }),
                    },
                ));
            }
            api.register_tool(git_tool_definition(
                "git_diff",
                "Git Diff",
                "Show a bounded unified diff of working, staged, or all tracked changes.",
                json!({
                    "type": "object",
                    "properties": {
                        "scope": {"type": "string", "enum": ["working", "staged", "all"], "default": "working"},
                        "path": {"type": "string", "minLength": 1, "description": "Optional relative path"},
                        "maxBytes": {"type": "integer", "minimum": 0},
                    },
                    "additionalProperties": false,
                }),
                GitTool {
                    cwd,
                    runner,
                    query: GitQuery::Diff { diff_max_bytes },
                },
            ));
        })
    });
    InlineExtension::Named {
        name: "git-tools".to_owned(),
        factory,
        hidden: Some(true),
        replaceable: None,
        builtin: None,
    }
}

fn git_tool_definition(
    name: &str,
    label: &str,
    description: &str,
    parameters: Value,
    execute: GitTool,
) -> ToolDefinition {
    ToolDefinition {
        name: name.to_owned(),
        label: label.to_owned(),
        description: description.to_owned(),
        parameters,
        prompt_snippet: None,
        prompt_guidelines: None,
        constrained_sampling: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: None,
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(execute),
        render_shell: None,
        prepare_arguments: None,
        render_call: None,
        render_result: None,
    }
}

enum GitQuery {
    Status(GitStatusContextSettings),
    Diff { diff_max_bytes: usize },
}

struct GitTool {
    cwd: PathBuf,
    runner: Arc<dyn GitRunner>,
    query: GitQuery,
}

impl ToolDefinitionExecute for GitTool {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: Value,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<Value>, AgentToolError>> {
        Box::pin(async move {
            let cancel = signal.cloned().unwrap_or_default();
            let result = if cancel.is_cancelled() {
                Err(GitError::Cancelled.to_string())
            } else {
                self.query(params, &cancel).await
            };
            let (text, details, is_error) = match result {
                Ok((text, details)) => (text, details, None),
                Err(message) => (message, Value::Null, Some(true)),
            };
            Ok(AgentToolResult {
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text,
                    text_signature: None,
                })],
                details,
                is_error,
                structured_content: None,
                usage: None,
                terminate: None,
            })
        })
    }
}

impl GitTool {
    async fn query(
        &self,
        params: Value,
        cancel: &CancellationToken,
    ) -> Result<(String, Value), String> {
        match &self.query {
            GitQuery::Status(settings) => {
                let snapshot =
                    collect_git_status_snapshot(&*self.runner, &self.cwd, settings, cancel)
                        .await
                        .and_then(|snapshot| snapshot.ok_or(GitError::NotARepository))
                        .map_err(|error| error.to_string())?;
                Ok((
                    format_git_status_prompt(&snapshot),
                    json!({
                        "branch": snapshot.current_branch,
                        "defaultBranch": snapshot.default_branch,
                        "status": snapshot.status,
                        "recentCommits": snapshot.recent_commits,
                        "truncated": snapshot.truncated,
                    }),
                ))
            }
            GitQuery::Diff { diff_max_bytes } => {
                let (scope, scope_name) = match params.get("scope") {
                    None => (GitDiffScope::Working, "working"),
                    Some(value) => match value.as_str() {
                        Some("working") => (GitDiffScope::Working, "working"),
                        Some("staged") => (GitDiffScope::Staged, "staged"),
                        Some("all") => (GitDiffScope::All, "all"),
                        _ => return Err("scope must be one of: working, staged, all".to_owned()),
                    },
                };
                let path = params.get("path").map(diff_path).transpose()?;
                let max_bytes = match params.get("maxBytes") {
                    None => *diff_max_bytes,
                    Some(value) => value
                        .as_u64()
                        .map(|value| {
                            usize::try_from(value)
                                .unwrap_or(usize::MAX)
                                .min(*diff_max_bytes)
                        })
                        .ok_or("maxBytes must be a non-negative integer")?,
                };
                let diff = collect_git_diff(
                    &*self.runner,
                    &self.cwd,
                    scope,
                    path,
                    Some(max_bytes),
                    cancel,
                )
                .await
                .map_err(|error| error.to_string())?;
                Ok((
                    diff.text,
                    json!({"truncated": diff.truncated, "scope": scope_name}),
                ))
            }
        }
    }
}

fn diff_path(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .filter(|path| {
            !path.is_empty()
                && !path.contains('\0')
                && !path.starts_with(':')
                && Path::new(path)
                    .components()
                    .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
        })
        .ok_or_else(|| "path must be a non-empty relative Git path without NUL bytes".to_owned())
}
