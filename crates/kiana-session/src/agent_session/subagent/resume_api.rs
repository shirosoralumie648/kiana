//! 在原 Work 下追加一次显式续跑。恢复前核对执行者定义与原请求的绑定，避免更换角色后误用历史。

use super::*;

impl AgentSession {
    /// 显式续跑一个可恢复的 Work。
    ///
    /// 不自动恢复：工具调用可能有副作用，必须由宿主确认。要求原记录
    /// `request.resumable == true` 且有 `sessionFile`，并且没有仍存活的执行者。
    /// 崩溃遗留的 Running 记录先以 CAS 落定为 `interrupted`（并发恢复的输家会在这里
    /// 失败），然后在同一 Work 上追加 Run（`attempts + 1`），复用原 transcript。
    pub async fn resume_work(
        &self,
        work_id: crate::subagent::WorkId,
        continuation_prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        self.resume_work_with_options(
            work_id,
            continuation_prompt,
            cancel,
            crate::subagent::WorkOptions::default(),
        )
        .await
    }

    /// 与 [`Self::resume_work`] 相同，但允许宿主提供事件接收器与时钟。
    ///
    /// 恢复**复用原 `WorkId`**，只追加新的 Run；没有 `event_sink` 时宿主收不到任何
    /// `WorkEvent`，因此需要事件流的宿主应使用本方法。请求快照、`timeoutSeconds`
    /// 与审批语义以原记录为准，`work_options` 的同名字段被忽略。
    pub async fn resume_work_with_options(
        &self,
        work_id: crate::subagent::WorkId,
        continuation_prompt: impl Into<String>,
        cancel: Option<tokio_util::sync::CancellationToken>,
        work_options: crate::subagent::WorkOptions,
    ) -> Result<crate::subagent::WorkRunOutcome, crate::subagent::SubagentError> {
        self.resume_work_for_run(work_id, None, continuation_prompt, cancel, work_options)
            .await
    }
    pub(super) fn validate_resume_binding(
        &self,
        original: &crate::subagent::WorkRecord,
        definition: &crate::agent_definition::AgentDefinition,
    ) -> Result<(), crate::subagent::SubagentError> {
        // ADR-006：profile 行为字段变化后不能把旧 transcript 当作同一位 Worker 续跑。
        // 旧记录没有 hash 时允许恢复（兼容已发出的 Work 账本）。
        if let Some(expected) = &original.request.profile_hash {
            let actual = crate::subagent::work::compute_profile_hash(definition);
            if &actual != expected {
                return Err(crate::subagent::SubagentError::Agent {
                    message: format!(
                        "work {} cannot be resumed: agent profile `{}` changed since the work was created",
                        original.work_id.0, original.request.profile
                    ),
                });
            }
        }

        if let Some(recorded) = original.recovery_binding.as_ref() {
            let current = self.work_resume_binding(definition);
            if &current != recorded {
                return Err(crate::subagent::SubagentError::Agent {
                    message: format!(
                        "work {} cannot be resumed with a changed tool schema or binary",
                        original.work_id.0
                    ),
                });
            }
        }
        Ok(())
    }

    pub(super) fn validate_continuation_transcript(
        original: &crate::subagent::WorkRecord,
        session_path: &std::path::Path,
    ) -> Result<(), crate::subagent::SubagentError> {
        use crate::subagent::{WorkState, WorkTerminal};

        // An interrupted attempt may have checkpointed the planned path before writing
        // its first message. Other terminal runs must have a transcript to continue.
        let interrupted = match &original.state {
            WorkState::Running { .. } => true,
            WorkState::Terminal { result, .. } => {
                matches!(&result.terminal, WorkTerminal::Failed { stop_reason, .. }
                    if matches!(stop_reason.as_deref(), Some("interrupted" | "interrupted_network")))
            }
        };
        if !interrupted && !session_path.is_file() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "work {} cannot continue without its transcript: {}",
                    original.work_id.0,
                    session_path.display()
                ),
            });
        }
        Ok(())
    }
    pub(in crate::agent_session) fn resume_subagent_at_workspace(
        &self,
        definition: crate::agent_definition::AgentDefinition,
        options: crate::subagent::SubagentRuntimeOptions,
        session_path: &std::path::Path,
        expected_workspace: Option<&std::path::Path>,
    ) -> Result<crate::subagent::SubagentRuntime, crate::subagent::SubagentError> {
        if definition.stages.is_some() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "agent `{}` declares stages; staged work is not resumable",
                    definition.name
                ),
            });
        }
        self.core
            .register_isolation_state_dir(options.isolation_options.state_dir.as_deref());
        crate::subagent::SubagentRuntime::resume_at_workspace(
            definition,
            self.subagent_parent_context(),
            options,
            session_path,
            expected_workspace,
        )
    }

    pub(super) fn retained_resume_workspace(
        original: &crate::subagent::WorkRecord,
    ) -> Result<Option<std::path::PathBuf>, crate::subagent::SubagentError> {
        let retained = original
            .terminal_result()
            .and_then(|result| result.isolation.as_ref())
            .filter(|isolation| isolation.retained || isolation.retain_error.is_some());
        let Some(isolation) = retained else {
            return Ok(None);
        };
        let path = std::path::PathBuf::from(&isolation.path);
        if !path.is_dir() {
            return Err(crate::subagent::SubagentError::Agent {
                message: format!(
                    "work {} retained workspace is missing: {}",
                    original.work_id.0,
                    path.display()
                ),
            });
        }
        Ok(Some(path))
    }

    pub(super) async fn resume_launch_prompt(
        &self,
        launch: &WorkLaunch,
        parent_session_id: &str,
        original: &crate::subagent::WorkRecord,
        continuation_prompt: &str,
    ) -> String {
        if !matches!(launch, WorkLaunch::Fresh { .. }) {
            return continuation_prompt.to_string();
        }
        const ORIGINAL_TASK_LABEL: &str = "## Original task";
        const CONTINUATION_LABEL: &str = "## Continuation request";
        let original_task = match self.durable_work_store() {
            Some(store) => match store
                .list_work_runs(parent_session_id, original.work_id)
                .await
            {
                Ok(runs) => runs
                    .into_iter()
                    .min_by_key(|run| (run.run_seq, run.attempts))
                    .map(|run| run.request.prompt)
                    .unwrap_or_else(|| original.request.prompt.clone()),
                Err(_) => original.request.prompt.clone(),
            },
            None => original.request.prompt.clone(),
        };
        format!(
            "{ORIGINAL_TASK_LABEL}\n{original_task}\n\n{CONTINUATION_LABEL}\n{continuation_prompt}"
        )
    }
}

/// 读取父会话当前的防死循环配置快照，供子助手新建独立 `LoopGuard`。
pub(super) fn parent_loop_guard_config(
    agent: &kiana_agent_core::agent::Agent,
) -> Option<kiana_agent_core::LoopGuardConfig> {
    let handle = agent.loop_guard()?;
    Some(super::super::lock(&handle).config().clone())
}
