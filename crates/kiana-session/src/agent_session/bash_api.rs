//! 提供 Bash 执行、取消和执行结果记录。
//! 会话前端与扩展通过这些方法执行命令并记录结果。

use super::*;
use kiana_tools::bash_executor::execute_bash_with_operations;
use nested_host::BashChunkCallback;
use tool_bridge::BashAbortRegistration;

impl AgentSession {
    // -- bash ---------------------------------------------------------------

    /// `executeBash(command, onChunk?, options?)`。
    ///
    /// 与模型发起的 `bash` 工具一样经过权限引擎与 `KIANA_SANDBOX_POLICY` 沙箱：
    /// `read-only` 等模式会拒绝，`Ask` 在交互式会话里弹确认、无 UI 时 fail-closed。
    /// RPC/交互式 `user_bash` 的权限检查入口。
    ///
    /// 扩展 `user_bash` 返回 `Result` 时命令由扩展自行执行，但用户输入不能绕过
    /// 凭据安全地板与权限引擎。返回拒绝原因时调用方必须不执行命令。
    pub async fn bash_permission_refusal(&self, command: &str) -> Option<String> {
        self.bash_permission_refusal_for(command, false).await
    }

    /// 用户亲手输入的 bash（`!cmd` / `userInitiated` RPC）的权限检查入口。
    ///
    /// 与 [`Self::bash_permission_refusal`] 共用安全地板、沙箱与显式 `Deny`；
    /// 用户主动输入的 `Ask` 直接放行，不再要求审批。
    pub async fn user_bash_permission_refusal(&self, command: &str) -> Option<String> {
        self.bash_permission_refusal_for(command, true).await
    }

    async fn bash_permission_refusal_for(
        &self,
        command: &str,
        user_initiated: bool,
    ) -> Option<String> {
        // 检查与 `execute_bash` 相同的实际执行文本：`shellCommandPrefix` 里的命令
        // 同样会被运行，扩展自行执行 `user_bash` 的分支也不能绕过它。
        let prefix = self.core.settings_manager.get_shell_command_prefix();
        let resolved = match prefix {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}\n{command}"),
            _ => command.to_string(),
        };
        let cwd = self.core.bash_cwd_for_spawn();
        if user_initiated {
            self.core.bash_user_refusal(&resolved, &cwd).await
        } else {
            self.core.bash_refusal(&resolved, &cwd).await
        }
    }

    /// Local repository fingerprints cannot attest remote commands, or a
    /// shell prefix which can redirect control flow or override the program.
    pub(crate) fn can_attest_workflow_shell(&self) -> bool {
        self.core.remote_tools.is_none()
            && self
                .settings_manager()
                .get_shell_command_prefix()
                .is_none_or(|value| value.is_empty())
    }

    pub async fn execute_bash(
        &self,
        command: String,
        on_chunk: Option<BashChunkCallback>,
        options: Option<ExecuteBashOptions>,
    ) -> Result<BashResult, AgentSessionError> {
        self.execute_bash_with_cancel_mode(
            command,
            on_chunk,
            options,
            CancellationToken::new(),
            false,
        )
        .await
    }

    /// 执行用户亲手输入的 bash（`!cmd` / `userInitiated` RPC）。
    ///
    /// 与 [`Self::execute_bash`] 的沙箱、取消与记录行为一致，权限层按用户主动
    /// 输入处理：`Ask` 不再要求审批，显式 `Deny` 与安全地板仍然拒绝。
    pub async fn execute_user_bash(
        &self,
        command: String,
        on_chunk: Option<BashChunkCallback>,
        options: Option<ExecuteBashOptions>,
    ) -> Result<BashResult, AgentSessionError> {
        self.execute_bash_with_cancel_mode(
            command,
            on_chunk,
            options,
            CancellationToken::new(),
            true,
        )
        .await
    }

    pub(crate) async fn execute_bash_with_cancel(
        &self,
        command: String,
        on_chunk: Option<BashChunkCallback>,
        options: Option<ExecuteBashOptions>,
        token: CancellationToken,
    ) -> Result<BashResult, AgentSessionError> {
        self.execute_bash_with_cancel_mode(command, on_chunk, options, token, false)
            .await
    }

    async fn execute_bash_with_cancel_mode(
        &self,
        command: String,
        on_chunk: Option<BashChunkCallback>,
        options: Option<ExecuteBashOptions>,
        token: CancellationToken,
        user_initiated: bool,
    ) -> Result<BashResult, AgentSessionError> {
        let bash_id = self.core.next_bash_id.fetch_add(1, Ordering::SeqCst);
        lock(&self.core.bash_abort).push((bash_id, token.clone()));
        // 任何返回路径（包括 future 被丢弃）都由 Drop 注销。
        let _registration = BashAbortRegistration {
            core: Arc::clone(&self.core),
            bash_id,
        };
        let prefix = self.core.settings_manager.get_shell_command_prefix();
        let shell_path = self.core.settings_manager.get_shell_path();
        let resolved_command = match prefix {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}\n{command}"),
            _ => command.clone(),
        };
        // 权限层对这条「直接执行」的路径同样生效（read-only 等模式下必须拒绝），
        // 与模型发起的 bash 工具调用共用同一套规则与会话批准。检查的是**实际执行**的
        // 文本：`shellCommandPrefix` 里的内容同样会被运行。
        let cwd = self.core.bash_cwd_for_spawn();
        let refusal = if user_initiated {
            self.core.bash_user_refusal(&resolved_command, &cwd).await
        } else {
            self.core.bash_refusal(&resolved_command, &cwd).await
        };
        if let Some(refusal) = refusal {
            return Err(AgentSessionError::other(refusal));
        }
        let options = options.unwrap_or_default();
        let operations = match self
            .core
            .remote_bash_operations()
            .or_else(|| options.operations.clone())
        {
            Some(operations) => operations,
            None => {
                // 与工具表里的 bash 使用同一份沙箱策略：这条路径供交互式 `!cmd` 与 RPC
                // 直接执行，不能因为不走工具调用就失去隔离。会话级策略已经合并了
                // 权限模式（read-only/bypass）与 addDirs，不能在这里重新读
                // `KIANA_SANDBOX_POLICY`，否则同一个会话会出现两套结论。
                //
                // `SandboxManager::new` 可能触发 bubblewrap 探针（同步、最多 500ms），
                // 放到 blocking 线程，避免卡住 current-thread 运行时。
                // Space 里的命令先用 Space 自己的沙箱；其他命令才看按网站放行的授权。
                let sandbox = self
                    .core
                    .space_direct_shell_sandbox(&resolved_command, &cwd)
                    .unwrap_or_else(|| {
                        crate::agent_session::network_approval::session_grant_manager(
                            &self.core,
                            &resolved_command,
                            &cwd,
                        )
                        .map(Arc::new)
                        .or_else(|| self.core.sandbox_manager())
                    });
                let shell_path = shell_path.clone();
                let operations = tokio::task::spawn_blocking(move || match sandbox {
                    Some(sandbox) => kiana_tools::bash::create_local_shell_operations_with_sandbox(
                        "bash",
                        Arc::new(move || {
                            kiana_core::shell::get_shell_config(shell_path.as_deref())
                        }),
                        Some(sandbox),
                    ),
                    None => kiana_tools::bash::create_local_bash_operations(shell_path.as_deref()),
                })
                .await;
                match operations {
                    Ok(operations) => operations,
                    Err(error) => {
                        // 条目由 `_registration` 的 Drop 注销。
                        return Err(AgentSessionError::other(error.to_string()));
                    }
                }
            }
        };
        let core = Arc::downgrade(&self.core);
        let id = options.id.clone();
        let on_chunk = on_chunk;
        let executor_on_chunk: kiana_tools::bash_executor::BashChunkCallback =
            Arc::new(move |delta: &str| {
                if let Some(on_chunk) = &on_chunk {
                    on_chunk(delta);
                }
                if let Some(core) = core.upgrade() {
                    core.emit(AgentSessionEvent::BashExecutionUpdate {
                        id: id.clone(),
                        delta: delta.to_string(),
                    });
                }
            });
        let result = execute_bash_with_operations(
            &resolved_command,
            &cwd.to_string_lossy(),
            &*operations,
            Some(kiana_tools::bash_executor::BashExecutorOptions {
                on_chunk: Some(executor_on_chunk),
                signal: Some(token.clone()),
            }),
        )
        .await;
        match result {
            Ok(result) => {
                self.core
                    .record_bash_result(command, &result, options.exclude_from_context)?;
                Ok(result)
            }
            Err(error) => Err(AgentSessionError::other(error.to_string())),
        }
    }

    /// `recordBashResult(command, result, options?)`。
    pub fn record_bash_result(
        &self,
        command: String,
        result: &BashResult,
        exclude_from_context: Option<bool>,
    ) {
        // TS 的同步方法写文件失败会抛异常；这个公开签名返回 ()，错误不可见（见 deviations）。
        let _ = self
            .core
            .record_bash_result(command, result, exclude_from_context);
    }

    /// `abortBash()`。
    pub fn abort_bash(&self) {
        for (_id, token) in lock(&self.core.bash_abort).iter() {
            token.cancel();
        }
    }

    /// `get isBashRunning()`。
    pub fn is_bash_running(&self) -> bool {
        !lock(&self.core.bash_abort).is_empty()
    }

    /// `get hasPendingBashMessages()`。
    pub fn has_pending_bash_messages(&self) -> bool {
        !lock(&self.core.pending_bash_messages).is_empty()
    }
}

impl Core {
    /// `_runDefaultCompaction` 之外的 bash 记录。
    pub(super) fn record_bash_result(
        &self,
        command: String,
        result: &BashResult,
        exclude_from_context: Option<bool>,
    ) -> Result<(), AgentSessionError> {
        let _activity = self.follower_activity();
        let message = BashExecutionMessage {
            role: kiana_session_core::messages::BashExecutionRole::BashExecution,
            command,
            output: result.output.clone(),
            exit_code: result.exit_code.map(|code| code as f64),
            cancelled: result.cancelled,
            truncated: result.truncated,
            full_output_path: result.full_output_path.clone(),
            timestamp: now_ms() as f64,
            exclude_from_context,
        };
        if self.is_agent_run_active.load(Ordering::SeqCst) {
            lock(&self.pending_bash_messages).push(message);
        } else {
            self.with_session_mut(|manager| manager.append_message(message.to_agent_message()))
                .map_err(|error| AgentSessionError::other(error.to_string()))?;
            self.refresh_finalized_context();
        }
        Ok(())
    }
}
