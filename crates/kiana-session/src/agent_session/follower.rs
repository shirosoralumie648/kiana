//! 只读跟随与写者接手：查询当前会话是否被占用、刷新外部写入、升级为写者及协作降级。

mod takeover_model;

use super::AgentSession;
use crate::agent_session::AgentSessionError;
use kiana_session_core::session_manager::SessionManager;

impl AgentSession {
    /// 当前是否以只读跟随方式打开（不持有 writer lease，不能发送或审批）。
    pub fn is_read_only(&self) -> bool {
        self.core.with_session(SessionManager::is_read_only)
    }

    /// 只读打开时是否发现旧版本会话文件，接手后需要迁移重写。
    pub fn session_needs_migration(&self) -> bool {
        self.core.with_session(SessionManager::needs_migration)
    }

    /// 当前执行拒绝是否由另一个窗口占用会话文件引起。
    ///
    /// 其它拒绝（执行 claim 冲突、尝试次数耗尽等）返回 `false`，调用方据此给出不同提示。
    pub fn is_busy_elsewhere(&self) -> bool {
        self.is_read_only()
            || self
                .execution_refusal()
                .is_some_and(|refusal| refusal.contains("Session file is busy"))
    }

    /// 占用当前会话文件的持有者元数据（只读跟随或被占用时）。
    pub fn busy_owner(
        &self,
    ) -> Option<kiana_session_core::session_writer_lease::SessionLeaseOwner> {
        if !self.is_busy_elsewhere() {
            return None;
        }
        self.session_file().and_then(|path| {
            kiana_session_core::session_writer_lease::is_busy_with_owner(std::path::Path::new(
                &path,
            ))
        })
    }

    /// 采纳外部更新。运行或压缩中推迟到下次轮询。
    /// 此同步路径只读写受锁保护的会话数据，不访问线程本地资源。
    pub fn adopt_external_entries(&self) -> Result<bool, AgentSessionError> {
        self.core.adopt_follower_entries()
    }

    /// 在绑定的会话线程上刷新；宿主停止驱动会话线程时返回错误。
    pub async fn adopt_external_entries_on_session_thread(
        &self,
    ) -> Result<bool, AgentSessionError> {
        let core = self.core.clone();
        self.core
            .follower
            .bridge
            .dispatch(None, move || async move { core.adopt_follower_entries() })
            .await
            .map_err(|error| AgentSessionError::other(error.to_string()))?
    }

    /// 导航期间推迟采纳外部会话更新，保留用户选择的分支。
    pub async fn navigate_tree(
        &self,
        target_id: String,
        options: super::NavigateTreeOptions,
    ) -> Result<super::TreeNavigationResult, AgentSessionError> {
        let _activity = self.core.follower_activity();
        self.navigate_tree_inner(target_id, options).await
    }

    /// 同步绑定接手；只接受已确认的认证快照，等待期间会阻塞调用线程。
    /// 若写者需在同线程轮询，请使用异步 `upgrade_to_writer_checked`。
    pub fn upgrade_to_writer(&self, timeout: std::time::Duration) -> Result<(), AgentSessionError> {
        if self
            .core
            .follower
            .takeover_pending
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_err()
        {
            return Err(AgentSessionError::other(
                "接手模型检查需要等待当前操作结束。",
            ));
        }
        let _pending = takeover_model::PendingTakeover(self.core.clone());
        self.upgrade_with_model_check(timeout, None)
            .map_err(|error| {
                if error.to_string().contains("接手结果不确定") {
                    AgentSessionError::other(format!("{error} 同线程写者请使用异步接手。"))
                } else {
                    error
                }
            })
    }

    /// 是否有旧版租约接手请求；绑定接手应由 `poll_takeover_request` 处理。
    pub fn takeover_requested(&self) -> bool {
        self.core.with_session(SessionManager::takeover_requested)
    }

    /// 旧持有者协作降级：空闲时刷盘并释放 lease；活动中保留写权。
    /// 此接口不返回状态，调用方应通过 `is_read_only` 确认是否已降级。
    pub fn downgrade_to_reader(&self) {
        self.core.release_writer_when_idle();
    }

    /// 轮询接手请求；有请求时协作降级并返回 `true`。
    pub fn poll_takeover_request(&self) -> bool {
        if self.is_read_only() {
            return false;
        }
        match self.core.release_bound_writer_when_idle() {
            Ok(Some(released)) => return released,
            Ok(None) => {}
            Err(error) => {
                kiana_core::tracing::warn!(target: "kiana::takeover", "bound takeover decision failed: {error}");
                return false;
            }
        }
        self.takeover_requested() && self.core.release_writer_when_idle()
    }
}

/// Prevent a follower refresh from replacing a context while an operation is active.
pub(super) struct FollowerActivity<'a>(&'a std::sync::Mutex<usize>);

impl Drop for FollowerActivity<'_> {
    fn drop(&mut self) {
        *super::lock(self.0) -= 1;
    }
}

impl super::Core {
    fn release_bound_writer_when_idle(&self) -> Result<Option<bool>, AgentSessionError> {
        let activity = super::lock(&self.follower.activity);
        if *activity != 0
            || self.is_streaming_active()
            || self.agent.is_streaming()
            || self.is_compacting()
            || self
                .is_emitting_agent_settled
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Ok(None);
        }
        self.with_session_mut(|manager| manager.poll_bound_takeover_request())
            .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    fn release_writer_when_idle(&self) -> bool {
        let activity = super::lock(&self.follower.activity);
        if *activity != 0
            || self.is_streaming_active()
            || self.agent.is_streaming()
            || self.is_compacting()
            || self
                .is_emitting_agent_settled
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return false;
        }
        self.with_session_mut(|manager| manager.release_writer_lease());
        true
    }

    fn adopt_follower_entries(&self) -> Result<bool, AgentSessionError> {
        let activity = super::lock(&self.follower.activity);
        if *activity != 0
            || self.is_streaming_active()
            || self.agent.is_streaming()
            || self.is_compacting()
            || self
                .is_emitting_agent_settled
                .load(std::sync::atomic::Ordering::SeqCst)
            || !self.with_session(SessionManager::is_read_only)
        {
            return Ok(false);
        }
        let changed = self
            .with_session_mut(|manager| manager.adopt_external_entries())
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
        if changed {
            self.refresh_finalized_context();
        }
        Ok(changed)
    }

    pub(super) fn follower_activity(&self) -> FollowerActivity<'_> {
        *super::lock(&self.follower.activity) += 1;
        FollowerActivity(&self.follower.activity)
    }
}

/// State shared by follower refresh and context-changing operations.
pub(super) struct FollowerControl {
    activity: std::sync::Mutex<usize>,
    bridge: super::SessionThreadBridge,
    startup_model_explicit: std::sync::atomic::AtomicBool,
    startup_thinking_explicit: std::sync::atomic::AtomicBool,
    model_explicit: std::sync::atomic::AtomicBool,
    thinking_explicit: std::sync::atomic::AtomicBool,
    pending_tools: std::sync::atomic::AtomicU8,
    takeover_pending: std::sync::atomic::AtomicBool,
}

impl FollowerControl {
    pub(super) fn new() -> Self {
        Self {
            activity: std::sync::Mutex::new(0),
            bridge: super::SessionThreadBridge::bind(),
            startup_model_explicit: std::sync::atomic::AtomicBool::new(true),
            startup_thinking_explicit: std::sync::atomic::AtomicBool::new(true),
            model_explicit: std::sync::atomic::AtomicBool::new(false),
            thinking_explicit: std::sync::atomic::AtomicBool::new(false),
            pending_tools: std::sync::atomic::AtomicU8::new(0),
            takeover_pending: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl super::Core {
    pub(super) async fn run_auto_compaction_for(
        &self,
        reason: super::CompactionReason,
        will_retry: bool,
        target: Option<&super::Model>,
    ) -> bool {
        let _activity = self.follower_activity();
        self.run_auto_compaction_for_inner(reason, will_retry, target)
            .await
    }

    pub(super) async fn compact(
        &self,
        custom_instructions: Option<String>,
        condensation_config: Option<super::CondensationConfig>,
    ) -> Result<super::CompactionResult, AgentSessionError> {
        let _activity = self.follower_activity();
        self.compact_inner(custom_instructions, condensation_config)
            .await
    }
}

impl super::Core {
    pub(super) fn set_initial_takeover_overrides(&self, model: bool, thinking: bool) {
        self.follower
            .startup_model_explicit
            .store(model, std::sync::atomic::Ordering::SeqCst);
        self.follower
            .startup_thinking_explicit
            .store(thinking, std::sync::atomic::Ordering::SeqCst);
    }
}

impl super::Core {
    pub(super) fn mark_model_override(&self) {
        self.follower
            .model_explicit
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub(super) fn mark_thinking_override(&self) {
        self.follower
            .thinking_explicit
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Prevent a follower refresh from replacing a context while an operation is active.
pub(super) struct FollowerActivity<'a>(&'a std::sync::Mutex<usize>);

impl Drop for FollowerActivity<'_> {
    fn drop(&mut self) {
        *super::lock(self.0) -= 1;
    }
}

impl super::Core {
    fn adopt_follower_entries(&self) -> Result<bool, AgentSessionError> {
        let activity = super::lock(&self.follower.activity);
        if *activity != 0
            || self.is_streaming_active()
            || self.agent.is_streaming()
            || self.is_compacting()
            || self
                .is_emitting_agent_settled
                .load(std::sync::atomic::Ordering::SeqCst)
            || !self.with_session(SessionManager::is_read_only)
        {
            return Ok(false);
        }
        let changed = self
            .with_session_mut(|manager| manager.adopt_external_entries())
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
        if changed {
            self.refresh_finalized_context();
        }
        Ok(changed)
    }

    pub(super) fn follower_activity(&self) -> FollowerActivity<'_> {
        *super::lock(&self.follower.activity) += 1;
        FollowerActivity(&self.follower.activity)
    }
}

/// State shared by follower refresh and context-changing operations.
pub(super) struct FollowerControl {
    activity: std::sync::Mutex<usize>,
    bridge: super::SessionThreadBridge,
}

impl FollowerControl {
    pub(super) fn new() -> Self {
        Self {
            activity: std::sync::Mutex::new(0),
            bridge: super::SessionThreadBridge::bind(),
        }
    }
}

impl super::Core {
    pub(super) async fn run_auto_compaction_for(
        &self,
        reason: super::CompactionReason,
        will_retry: bool,
        target: Option<&super::Model>,
    ) -> bool {
        let _activity = self.follower_activity();
        self.run_auto_compaction_for_inner(reason, will_retry, target)
            .await
    }

    pub(super) async fn compact(
        &self,
        custom_instructions: Option<String>,
        condensation_config: Option<super::CondensationConfig>,
    ) -> Result<super::CompactionResult, AgentSessionError> {
        let _activity = self.follower_activity();
        self.compact_inner(custom_instructions, condensation_config)
            .await
    }
}
