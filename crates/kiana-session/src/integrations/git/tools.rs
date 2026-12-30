//! 通过宿主扩展注册只读 Git 工具。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use super::{
    DEFAULT_GIT_DIFF_MAX_BYTES, GitDiffScope, GitError, GitRunner, SystemGitRunner,
    collect_git_diff, collect_git_status_snapshot, detect_repository_identity,
    format_git_status_prompt,
};
use kiana_agent_core::types::{
    AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::types::{TextContent, TextKind, UserContentBlock};
use kiana_config::settings::{GitSettings, GitStatusContextSettings};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::{ExtensionFactory, ExtensionToolContextApi, InlineExtension};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// 使用会话的 Git 设置和系统 runner 注册工具。
pub fn git_tools_extension_for_cwd(cwd: PathBuf, settings: &GitSettings) -> InlineExtension {
    register_git_tools(
        cwd,
        Runner::System(SystemGitRunner::default()),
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
    register_git_tools(
        cwd,
        Runner::Custom(runner),
        status_max_chars,
        diff_max_bytes,
    )
}

fn register_git_tools(
    cwd: PathBuf,
    runner: Runner,
    status_max_chars: usize,
    diff_max_bytes: usize,
) -> InlineExtension {
    let runner = Arc::new(runner);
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
                        "scope": {
                            "type": "string",
                            "enum": ["working", "staged", "all"],
                            "default": "working",
                            "description": "Which changes to include: working (unstaged tracked changes), staged (index changes), or all (working plus staged). Defaults to working."
                        },
                        "path": {"type": "string", "minLength": 1, "description": "Optional relative path"},
                        "maxBytes": {
                            "type": "integer",
                            "minimum": 0,
                            "description": "Optional output size limit in bytes; values above the configured maximum are clamped to it. Omit to use the configured maximum."
                        },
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
    let execute = Arc::new(execute);
    if matches!(&*execute.runner, Runner::System(_))
        && let Ok(mut registered) = NATIVE_GIT_EXECUTORS.lock()
    {
        registered.retain(|tool| tool.strong_count() != 0);
        registered.push(Arc::downgrade(&execute));
    }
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
        execute,
        #[cfg(feature = "tui")]
        render_shell: None,
        prepare_arguments: None,
        #[cfg(feature = "tui")]
        render_call: None,
        #[cfg(feature = "tui")]
        render_result: None,
    }
}

enum GitQuery {
    Status(GitStatusContextSettings),
    Diff { diff_max_bytes: usize },
}

enum Runner {
    System(SystemGitRunner),
    Custom(Arc<dyn GitRunner>),
}

impl Runner {
    fn git(&self) -> &dyn GitRunner {
        match self {
            Self::System(runner) => runner,
            Self::Custom(runner) => runner.as_ref(),
        }
    }
}

struct GitTool {
    cwd: PathBuf,
    runner: Arc<Runner>,
    query: GitQuery,
}

// The native factory records actual executors. A weak reference binds identity to their
// allocation without extending the lifetime of a tool or changing the extension API.
static NATIVE_GIT_EXECUTORS: Mutex<Vec<Weak<GitTool>>> = Mutex::new(Vec::new());

pub(crate) fn native_git_tool_cwd(definition: &ToolDefinition) -> Option<PathBuf> {
    let registered = NATIVE_GIT_EXECUTORS.lock().ok()?;
    for tool in registered.iter().filter_map(Weak::upgrade) {
        let execute: Arc<dyn ToolDefinitionExecute> = tool.clone();
        if Arc::ptr_eq(&definition.execute, &execute)
            && matches!(
                (definition.name.as_str(), &tool.query),
                ("git_status", GitQuery::Status(_)) | ("git_diff", GitQuery::Diff { .. })
            )
        {
            return Some(tool.cwd());
        }
    }
    None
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
    fn cwd(&self) -> PathBuf {
        kiana_extensions::current_cwd_override().unwrap_or_else(|| self.cwd.clone())
    }

    async fn query(
        &self,
        params: Value,
        cancel: &CancellationToken,
    ) -> Result<(String, Value), String> {
        // 嵌套子代理可能把工具工作目录收窄到工作区的某个子目录；Git 输出必须跟着
        // 这个有效目录走，不能继续使用扩展创建时的父目录。
        let cwd = self.cwd();
        match &self.query {
            GitQuery::Status(settings) => {
                let snapshot =
                    collect_git_status_snapshot(self.runner.git(), &cwd, settings, cancel)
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
                let path = params
                    .get("path")
                    .map(|value| diff_path(value, &cwd))
                    .transpose()?;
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
                    self.runner.git(),
                    &cwd,
                    scope,
                    path.as_deref(),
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

fn diff_path(value: &Value, cwd: &Path) -> Result<String, String> {
    let raw = value
        .as_str()
        .ok_or_else(|| "path must be a non-empty literal relative Git path".to_owned())?;
    // 权限层按 `resolve_permission_path` 解析参数里的 `path`（展开 `~`/`$HOME`、去掉
    // 前导 `@`、归一化 unicode 空格），并把 Git pathspec 元字符当普通字符。这里必须
    // 复用同一套解析并拒绝通配/转义，否则权限规则检查的文件和 Git 实际 diff 的文件
    // 可能不是同一个。
    let base = kiana_policy::resolve_permission_path(cwd, ".");
    let resolved = kiana_policy::resolve_literal_relative_path(cwd, raw).ok_or_else(|| {
        "path must be a non-empty literal relative Git path inside the working directory".to_owned()
    })?;
    let relative = resolved
        .strip_prefix(&base)
        .map_err(|_| "path must be a relative Git path inside the working directory".to_owned())?;
    let relative = relative.to_string_lossy();
    if relative.is_empty() {
        return Ok(".".to_owned());
    }
    Ok(relative.replace('\\', "/"))
}
