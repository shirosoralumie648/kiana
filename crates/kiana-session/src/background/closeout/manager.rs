//! `BackgroundTaskManager` 的收尾策略入口：策略保存、启动拦截、摘要与停止。

use std::collections::HashMap;
use std::sync::Arc;

use super::{
    CloseoutChoice, CloseoutPolicy, CloseoutScope, CloseoutSummary, SessionCloseout,
    build_closeout_summary, closeout_blocks_launch, infer_record_charge_source, now_millis,
};
use crate::background::{BackgroundTaskError, BackgroundTaskManager, ChargeSource};

impl BackgroundTaskManager {
    /// 检查当前会话的收尾策略是否允许启动该扣费来源的后台任务。
    ///
    /// `LocalOnly` 永不拦截；没有收尾记录时按正常对话放行。
    pub fn admit_launch(
        &self,
        parent_session_id: &str,
        source: ChargeSource,
        now_ms: u64,
    ) -> Result<(), BackgroundTaskError> {
        let closeout = self
            .inner
            .closeout
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(parent_session_id)
            .cloned();
        if let Some(reason) = closeout_blocks_launch(closeout.as_ref(), source, now_ms) {
            return Err(BackgroundTaskError::CloseoutBlocked { reason });
        }
        Ok(())
    }

    /// 查询某个后台任务的扣费来源。
    pub fn charge_source_for_task(&self, task_id: &str) -> Option<ChargeSource> {
        self.inner
            .charge_sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(task_id)
            .copied()
    }

    /// 主轮正常结束后进入收尾待选择状态：不取消已有任务，但拦住新的付费调用。
    pub async fn begin_closeout(
        self: &Arc<Self>,
        scope: CloseoutScope,
    ) -> Result<CloseoutSummary, BackgroundTaskError> {
        let session_id = scope.parent_session_id().to_string();
        self.inner
            .closeout
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(session_id, SessionCloseout::awaiting_choice(now_millis()));
        self.closeout_summary(scope).await
    }

    /// 应用用户选择的收尾策略。
    ///
    /// `Stop` 只取消可能产生费用的运行中任务；普通本地预览服务保留到显式取消。
    pub async fn apply_closeout(
        self: &Arc<Self>,
        parent_session_id: &str,
        choice: CloseoutChoice,
    ) -> Result<CloseoutSummary, BackgroundTaskError> {
        let now = now_millis();
        let policy = choice.policy;
        self.inner
            .closeout
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                parent_session_id.to_string(),
                SessionCloseout::from_choice(choice, now),
            );
        if policy == CloseoutPolicy::Stop {
            let records = self.list(parent_session_id).await?;
            for record in records {
                if record.status.is_terminal() {
                    continue;
                }
                let source = self
                    .charge_source_for_task(&record.task_id)
                    .unwrap_or_else(|| infer_record_charge_source(&record));
                if source.may_incur_charges() {
                    let _ = self.cancel(&record.task_id).await;
                }
            }
        }
        self.closeout_summary(CloseoutScope::Session {
            parent_session_id: parent_session_id.to_string(),
        })
        .await
    }

    /// 只读生成当前收尾摘要（不改变策略）。
    pub async fn closeout_summary(
        &self,
        scope: CloseoutScope,
    ) -> Result<CloseoutSummary, BackgroundTaskError> {
        let records = self.list(scope.parent_session_id()).await?;
        let charge_sources = self
            .inner
            .charge_sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let closeout = self
            .inner
            .closeout
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(scope.parent_session_id())
            .cloned();
        let estimated_costs = HashMap::new();
        Ok(build_closeout_summary(
            &scope,
            &records,
            &charge_sources,
            closeout.as_ref(),
            &estimated_costs,
            now_millis(),
        ))
    }

    /// 新一轮开始或用户继续对话时清除收尾策略，恢复允许新的付费调用。
    pub fn clear_closeout(&self, parent_session_id: &str) {
        self.inner
            .closeout
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(parent_session_id);
    }
}
