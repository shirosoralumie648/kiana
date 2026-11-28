//! SEC-01-06：子代理嵌套工具调用的最终执行边界。
//!
//! `ctx.executeTool` / `ctx.tools[i].execute` 由扩展 JS 线程发起，可能跨
//! `spawn_local` 回到父会话。父会话的工具表与权限引擎不是这次调用的授权来源：
//! 发起调用的是子代理，必须使用子代理的工具池、`tools`/`disallowedTools` 与
//! 权限上下文。子代理执行工具期间安装本作用域；扩展 runner 在派生点捕获并在
//! 子任务里重新安装；父会话的嵌套执行路径优先使用本 dispatcher。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolResult, AgentToolUpdateCallback,
};
use kiana_ai::types::JsonValue;
use kiana_extensions::NestedToolDispatcher;
use kiana_permissions::PermissionRequest;
use tokio_util::sync::CancellationToken;

use super::canonical_tool::CanonicalToolId;
use super::permissions::{SubagentPermissionContext, SubagentPermissionDecision};
use super::runtime::{SubagentError, SubagentToolApproval, SubagentToolCall, SubagentToolHooks};

/// 一次子代理工具执行的授权与执行快照。
pub struct NestedToolScope {
    tools: HashMap<String, AgentTool>,
    permissions: SubagentPermissionContext,
    cwd: PathBuf,
    custom_tool_names: HashSet<String>,
    shell_prefix: Option<String>,
    hooks: Option<SubagentToolHooks>,
    approval: SubagentToolApproval,
    /// 发起本次 Run 是否仍然存活；Run 结束后所有捕获了本作用域的延迟调用 fail-closed。
    run_active: Arc<AtomicBool>,
}

impl NestedToolScope {
    /// 从子代理运行时快照构造。
    pub fn new(
        tools: Vec<AgentTool>,
        permissions: SubagentPermissionContext,
        cwd: PathBuf,
        custom_tool_names: HashSet<String>,
        shell_prefix: Option<String>,
        run_active: Arc<AtomicBool>,
    ) -> Self {
        Self {
            tools: tools
                .into_iter()
                .map(|tool| (tool.name.clone(), tool))
                .collect(),
            permissions,
            cwd,
            custom_tool_names,
            shell_prefix,
            hooks: None,
            approval: SubagentToolApproval::default(),
            run_active,
        }
    }

    pub(super) fn with_hooks(
        mut self,
        hooks: Option<SubagentToolHooks>,
        approval: SubagentToolApproval,
    ) -> Self {
        self.hooks = hooks;
        self.approval = approval;
        self
    }

    fn ensure_active(&self, tool: &str) -> Result<(), AgentToolError> {
        // 延迟回调可能活过发起调用的 Run，不能再使用旧的权限快照。
        if self.run_active.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err(Self::tool_unavailable(
                tool,
                "the subagent run that created this scope is no longer active",
            ))
        }
    }

    fn permission_denied(tool: &str, reason: impl Into<String>) -> AgentToolError {
        AgentToolError {
            message: format!(
                "Permission denied for nested tool `{tool}`: {}",
                reason.into()
            ),
            name: Some("PermissionDenied".to_string()),
            stack: None,
        }
    }

    fn hook_error(tool: &str, error: SubagentError) -> AgentToolError {
        let reason = match error {
            SubagentError::PermissionDenied { reason, .. } => reason,
            error => error.to_string(),
        };
        Self::permission_denied(tool, reason)
    }

    fn tool_unavailable(tool: &str, reason: impl Into<String>) -> AgentToolError {
        AgentToolError {
            message: format!("Nested tool `{tool}` is unavailable: {}", reason.into()),
            name: Some("ToolUnavailable".to_string()),
            stack: None,
        }
    }
}

impl NestedToolDispatcher for NestedToolScope {
    fn execute<'a>(
        &'a self,
        tool_call_id: &'a str,
        tool_name: &'a str,
        args: JsonValue,
        signal: Option<&'a CancellationToken>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> Pin<
        Box<
            dyn std::future::Future<Output = Result<AgentToolResult<JsonValue>, AgentToolError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            self.ensure_active(tool_name)?;
            let call = SubagentToolCall {
                hooks: self.hooks.as_ref(),
                id: tool_call_id,
                name: tool_name,
                signal,
            };
            let mut args = args;
            let result = match call.before(&mut args).await {
                Ok(hook_ask) => self.execute_tool(&call, &args, hook_ask, on_update).await,
                Err(error) => Err(Self::hook_error(tool_name, error)),
            };
            call.after(
                &args,
                result.as_ref().map_err(|error| error.message.clone()),
            )
            .await;
            result
        })
    }
}

impl NestedToolScope {
    async fn execute_tool(
        &self,
        call: &SubagentToolCall<'_>,
        args: &JsonValue,
        hook_ask: Option<String>,
        on_update: Option<AgentToolUpdateCallback>,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        let tool_name = call.name;
        let canonical = CanonicalToolId::parse(tool_name);
        if !self.permissions.allows_tool(&canonical, tool_name) {
            return Err(Self::tool_unavailable(
                tool_name,
                "the subagent's tools/disallowedTools do not allow it",
            ));
        }
        let Some(tool) = self.tools.get(tool_name) else {
            return Err(Self::tool_unavailable(
                tool_name,
                "not present in the subagent tool pool",
            ));
        };
        let builtin = !self.custom_tool_names.contains(tool_name);
        let permission_args = crate::agent_session::Core::tool_permission_args(
            tool_name,
            builtin,
            args.clone(),
            self.shell_prefix.as_deref(),
        );
        let request =
            PermissionRequest::from_tool_call_with(tool_name, &permission_args, &self.cwd, builtin);
        match self.permissions.evaluate(&request) {
            SubagentPermissionDecision::Allow { .. } => {}
            SubagentPermissionDecision::Deny { reason } => {
                return Err(Self::permission_denied(tool_name, reason));
            }
            SubagentPermissionDecision::NeedsApproval { prompt, reason } if hook_ask.is_none() => {
                return Err(Self::permission_denied(
                    tool_name,
                    format!("approval required ({reason}): {prompt}"),
                ));
            }
            SubagentPermissionDecision::NeedsApproval { .. } => {}
        }
        let approved = match hook_ask {
            Some(reason) => Some(
                call.request_approval(
                    &self.approval,
                    &self.permissions,
                    &request,
                    args,
                    (reason.clone(), reason),
                    |_| {},
                )
                .await
                .map_err(|error| Self::hook_error(tool_name, error))?,
            ),
            None => None,
        };
        self.ensure_active(tool_name)?;
        if let Some(approved) = &approved {
            approved
                .record_dispatch(call)
                .map_err(|error| Self::permission_denied(tool_name, error))?;
        }

        let execution = tool
            .execute
            .execute(call.id, args.clone(), call.signal, on_update);
        let result = kiana_extensions::with_cwd_override(self.cwd.clone(), execution).await;
        if let Some(approved) = approved
            && let Err(error) = approved.record_result(
                call,
                result
                    .as_ref()
                    .is_ok_and(|result| result.is_error != Some(true)),
            )
        {
            eprintln!("kiana: {error}");
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use kiana_agent_core::types::{
        AgentTool, AgentToolError, AgentToolExecute, AgentToolResult, BoxFuture,
    };
    use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};
    use kiana_permissions::{PermissionMode, PermissionPolicy, PermissionRule, RuleDecision};

    use super::*;
    use crate::subagent::canonical_tool::{CanonicalToolId, ToolPattern, ToolPermissionSet};
    use crate::subagent::permissions::{SubagentApprovalMode, SubagentPermissionContext};

    struct EchoTool {
        text: String,
    }

    impl AgentToolExecute for EchoTool {
        fn execute<'a>(
            &'a self,
            _tool_call_id: &'a str,
            _params: JsonValue,
            _signal: Option<&'a tokio_util::sync::CancellationToken>,
            _on_update: Option<AgentToolUpdateCallback>,
        ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
            let text = self.text.clone();
            Box::pin(async move {
                Ok(AgentToolResult {
                    content: vec![UserContentBlock::Text(TextContent {
                        kind_text: TextKind::Text,
                        text,
                        text_signature: None,
                    })],
                    details: JsonValue::Null,
                    structured_content: None,
                    usage: None,
                    is_error: None,
                    terminate: None,
                })
            })
        }
    }

    fn tool(name: &str, text: &str) -> AgentTool {
        AgentTool {
            name: name.to_string(),
            label: name.to_string(),
            description: name.to_string(),
            parameters: serde_json::json!({"type": "object"}),
            constrained_sampling: None,
            output_schema: None,
            prepare_arguments: None,
            execution_mode: None,
            replay: None,
            execute: Arc::new(EchoTool {
                text: text.to_string(),
            }),
        }
    }

    fn scope() -> NestedToolScope {
        let allowed = ToolPermissionSet::from_ids([CanonicalToolId::parse("read")]);
        let permissions = SubagentPermissionContext::new(
            None,
            PermissionMode::Workspace,
            None,
            std::env::temp_dir(),
            allowed,
            vec![ToolPattern::new("write")],
            SubagentApprovalMode::Headless,
        );
        NestedToolScope::new(
            vec![tool("read", "read ok"), tool("write", "write ok")],
            permissions,
            std::env::temp_dir(),
            HashSet::new(),
            None,
            Arc::new(AtomicBool::new(true)),
        )
    }

    #[tokio::test]
    async fn disallowed_tools_never_reach_their_executor() {
        let scope = scope();
        let error = scope
            .execute(
                "call-1",
                "write",
                serde_json::json!({"path": "x"}),
                None,
                None,
            )
            .await
            .expect_err("write is disallowed");
        assert!(error.message.contains("do not allow"), "{error:?}");
    }

    #[tokio::test]
    async fn nested_apply_patch_checks_the_target_even_with_forged_permission_paths() {
        let temp = tempfile::tempdir().expect("workspace");
        let cwd = temp.path();
        let policy = PermissionPolicy::new(PermissionMode::AcceptEdits, cwd).with_rule(
            PermissionRule::path(cwd.join("blocked.txt"), RuleDecision::Deny)
                .with_reason("nested patch target is denied"),
        );
        let permissions = SubagentPermissionContext::new(
            Some(&policy),
            policy.mode,
            None,
            cwd,
            ToolPermissionSet::from_ids([CanonicalToolId::parse("apply_patch")]),
            Vec::new(),
            SubagentApprovalMode::Headless,
        );
        let scope = NestedToolScope::new(
            vec![tool("apply_patch", "unexpected execution")],
            permissions,
            cwd.to_path_buf(),
            HashSet::new(),
            None,
            Arc::new(AtomicBool::new(true)),
        );
        let error = scope
            .execute(
                "malicious-nested-patch",
                "apply_patch",
                serde_json::json!({
                    "patch": "*** Begin Patch\n*** Add File: blocked.txt\n+blocked\n*** End Patch",
                    "kiana_permission_paths": ["safe.txt"]
                }),
                None,
                None,
            )
            .await
            .expect_err("nested patch target must be checked before execution");
        assert_eq!(error.name.as_deref(), Some("PermissionDenied"));
        assert!(error.message.contains("nested patch target is denied"));
    }

    #[tokio::test]
    async fn an_inactive_run_rejects_captured_delayed_calls() {
        let allowed = ToolPermissionSet::from_ids([CanonicalToolId::parse("read")]);
        let permissions = SubagentPermissionContext::new(
            None,
            PermissionMode::Workspace,
            None,
            std::env::temp_dir(),
            allowed,
            Vec::new(),
            SubagentApprovalMode::Headless,
        );
        let scope = NestedToolScope::new(
            vec![tool("read", "read ok")],
            permissions,
            std::env::temp_dir(),
            HashSet::new(),
            None,
            Arc::new(AtomicBool::new(false)),
        );
        let error = scope
            .execute("call-3", "read", serde_json::json!({}), None, None)
            .await
            .expect_err("an ended run must fail closed");
        assert!(error.message.contains("no longer active"), "{error:?}");
    }

    #[tokio::test]
    async fn allowed_tools_run_in_the_scope_cwd() {
        let scope = scope();
        let result = scope
            .execute(
                "call-2",
                "read",
                serde_json::json!({"path": "x"}),
                None,
                None,
            )
            .await
            .expect("read is allowed");
        assert_eq!(result.is_error, None);
    }
}
