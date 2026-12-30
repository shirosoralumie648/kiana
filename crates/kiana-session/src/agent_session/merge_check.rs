//! 合并后检查走会话的权限、审批与沙箱执行路径。
//!
//! 验收标准来自模型给出的 `tests_passed:` 条件，只当作数据：检查命令和普通 bash
//! 工具调用一样经过权限规则、审批、安全地板和沙箱，并且只在临时合并树里执行。

use super::*;
use crate::subagent::isolation::handoff::{
    CHECK_TIMEOUT, CheckOutcome, MergeCheckRequest, tail_text,
};
use crate::subagent::runtime::{SandboxSnapshot, bind_permission_root};
use kiana_agent_core::types::ToolArguments;
use kiana_tools::bash_executor::{BashExecutorOptions, execute_bash_with_operations};

impl AgentSession {
    /// 在临时合并树里执行一条合并后检查，返回通过、失败、取消或被权限/沙箱拦下。
    pub(crate) async fn run_merge_check_command(
        &self,
        request: MergeCheckRequest,
        cancel: Option<CancellationToken>,
    ) -> CheckOutcome {
        if cancel.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return CheckOutcome::Cancelled;
        }
        if self.core.side_active() {
            return CheckOutcome::Blocked(super::side::SIDE_TOOLS_DENIED.to_string());
        }
        let Some(snapshot) = self.core.subagent_sandbox_snapshot() else {
            return CheckOutcome::Blocked(
                "当前会话使用远程工具，合并后检查只能在本地工作区执行，未运行检查。".to_string(),
            );
        };
        let mode = lock(&self.core.permissions)
            .as_ref()
            .map(|engine| engine.mode())
            .unwrap_or(PermissionMode::Default);
        let operations = match self.merge_check_operations(snapshot, &request, mode).await {
            Ok(operations) => operations,
            Err(outcome) => return outcome,
        };
        let args = match self
            .authorize_merge_check_in_tree(&request, cancel.as_ref())
            .await
        {
            Ok(args) => args,
            Err(outcome) => return outcome,
        };
        if cancel.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return CheckOutcome::Cancelled;
        }
        let final_args = args.get();
        let Some(command) = final_args
            .get("command")
            .and_then(JsonValue::as_str)
            .filter(|command| !command.trim().is_empty())
            .map(str::to_string)
        else {
            return CheckOutcome::Blocked("合并后检查命令无效，未运行检查。".to_string());
        };
        let prefix = self.core.settings_manager.get_shell_command_prefix();
        let resolved_command = match prefix {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}\n{command}"),
            _ => command,
        };
        let child_token = CancellationToken::new();
        let cwd_text = request.cwd.to_string_lossy().into_owned();
        let mut execution = Box::pin(execute_bash_with_operations(
            &resolved_command,
            &cwd_text,
            &*operations,
            Some(BashExecutorOptions {
                on_chunk: None,
                signal: Some(child_token.clone()),
            }),
        ));
        let cancel_for_wait = cancel.clone();
        let cancellation = async move {
            match cancel_for_wait {
                Some(token) => token.cancelled().await,
                None => std::future::pending::<()>().await,
            }
        };
        let wait = {
            let mut timed_out = false;
            let outcome = tokio::select! {
                biased;
                () = cancellation => None,
                result = execution.as_mut() => Some(result),
                () = tokio::time::sleep(CHECK_TIMEOUT) => {
                    timed_out = true;
                    None
                }
            };
            (outcome, timed_out)
        };
        let (outcome, timed_out) = wait;
        let outcome = match outcome {
            Some(result) => result,
            None => {
                child_token.cancel();
                let _ = execution.as_mut().await;
                if timed_out {
                    return CheckOutcome::Failed("检查超时。".to_string());
                }
                return CheckOutcome::Cancelled;
            }
        };
        if cancel.as_ref().is_some_and(CancellationToken::is_cancelled) {
            return CheckOutcome::Cancelled;
        }
        match outcome {
            Ok(result) if result.cancelled => CheckOutcome::Cancelled,
            Ok(result) if result.exit_code == Some(0) => CheckOutcome::Passed,
            Ok(result) => CheckOutcome::Failed(format!(
                "退出码 {:?}。{}",
                result.exit_code,
                tail_text(&result.output, 4000)
            )),
            Err(error) => CheckOutcome::Blocked(format!("无法执行合并后检查：{error}")),
        }
    }

    async fn merge_check_operations(
        &self,
        snapshot: SandboxSnapshot,
        request: &MergeCheckRequest,
        mode: PermissionMode,
    ) -> Result<Arc<dyn BashOperations>, CheckOutcome> {
        let shell_path = self.core.settings_manager.get_shell_path();
        let sandbox_shell_path = shell_path.clone();
        let source_root = request.source_root.clone();
        let merged_root = request.merged_root.clone();
        // `SandboxManager::from_config` 可能同步探测 bubblewrap，放到 blocking 线程。
        let operations =
            tokio::task::spawn_blocking(move || -> Result<Arc<dyn BashOperations>, String> {
                let sandbox = snapshot.bind_workspace_root(&source_root, &merged_root, mode, mode);
                let requires_sandbox = sandbox.policy().requires_sandbox();
                if requires_sandbox {
                    if super::setup::shell_sandbox_is_disabled(&sandbox) {
                        return Err(super::setup::SHELL_SANDBOX_DISABLED.to_string());
                    }
                    if !sandbox.is_available() {
                        return Err(
                            "合并后检查需要沙箱，但当前环境没有可用的沙箱后端，未运行检查。"
                                .to_string(),
                        );
                    }
                }
                Ok(if requires_sandbox {
                    kiana_tools::bash::create_local_shell_operations_with_sandbox(
                        "bash",
                        Arc::new(move || {
                            kiana_core::shell::get_shell_config(sandbox_shell_path.as_deref())
                        }),
                        Some(sandbox),
                    )
                } else {
                    kiana_tools::bash::create_local_bash_operations(shell_path.as_deref())
                })
            })
            .await;
        match operations {
            Ok(Ok(operations)) => Ok(operations),
            Ok(Err(reason)) => Err(CheckOutcome::Blocked(reason)),
            Err(error) => Err(CheckOutcome::Blocked(format!(
                "无法准备合并后检查的执行环境：{error}"
            ))),
        }
    }

    async fn authorize_merge_check_in_tree(
        &self,
        request: &MergeCheckRequest,
        cancel: Option<&CancellationToken>,
    ) -> Result<ToolArguments, CheckOutcome> {
        let confinement_root = self
            .core
            .merge_check_confinement_root(&request.source_root, &request.merged_root);
        let workspace_root = confinement_root.clone().unwrap_or_else(|| {
            std::fs::canonicalize(&request.merged_root)
                .unwrap_or_else(|_| request.merged_root.clone())
        });
        let authorized = kiana_extensions::with_cwd_override(
            request.cwd.clone(),
            self.authorize_merge_check(request, cancel),
        );
        match confinement_root {
            Some(root) => {
                crate::workspace_confinement::with_tool_root_override(
                    root.clone(),
                    crate::workspace_confinement::with_workspace_root_override(root, authorized),
                )
                .await
            }
            None => {
                crate::workspace_confinement::with_workspace_root_override(
                    workspace_root,
                    authorized,
                )
                .await
            }
        }
    }

    async fn authorize_merge_check(
        &self,
        request: &MergeCheckRequest,
        cancel: Option<&CancellationToken>,
    ) -> Result<ToolArguments, CheckOutcome> {
        let args = ToolArguments::new(serde_json::json!({
            "command": request.command.clone(),
        }));
        let permission_request = self
            .core
            .merge_check_permission_request(&request.command, &request.cwd);
        self.core.record_touched_paths(&permission_request);
        if let Some(reason) = self
            .core
            .outer_tool_confinement_refusal(&permission_request)
        {
            return Err(CheckOutcome::Blocked(reason));
        }
        if let Some(reason) = self.core.safety_floor_refusal(&permission_request).await {
            return Err(CheckOutcome::Blocked(reason));
        }
        let Some(engine) = lock(&self.core.permissions).clone() else {
            return Ok(args);
        };
        let mut policy = engine.policy();
        bind_permission_root(&mut policy, &request.source_root, &request.merged_root);
        let engine = engine.with_policy_snapshot(policy);
        let tool_use_id = format!("merge-check-{}", uuid::Uuid::new_v4());
        let refusal = self
            .core
            .refusal_for(
                &engine,
                &permission_request,
                false,
                Some((tool_use_id.as_str(), &args)),
                cancel,
            )
            .await;
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(CheckOutcome::Cancelled);
        }
        match refusal {
            Some(reason) => Err(CheckOutcome::Blocked(reason)),
            None => Ok(args),
        }
    }
}
