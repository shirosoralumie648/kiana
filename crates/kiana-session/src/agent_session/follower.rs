//! 只读跟随与写者接手：查询当前会话是否被占用、刷新外部写入、升级为写者及协作降级。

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

    /// 只读跟随刷新：文件有变化时重新装载条目并重建索引。
    pub fn adopt_external_entries(&self) -> Result<bool, AgentSessionError> {
        self.with_session_manager_mut(|manager| manager.adopt_external_entries())
            .map_err(|error| AgentSessionError::other(error.to_string()))
    }

    /// 接手成为唯一写者；成功后本会话可发送、审批与持久化。
    pub fn upgrade_to_writer(&self, timeout: std::time::Duration) -> Result<(), AgentSessionError> {
        self.with_session_manager_mut(|manager| manager.upgrade_to_writer(timeout))
            .map_err(|error| AgentSessionError::other(error.to_string()))?;
        self.with_session_manager_mut(|manager| manager.acknowledge_takeover());
        Ok(())
    }

    /// 当前是否有另一个窗口请求接手。
    pub fn takeover_requested(&self) -> bool {
        self.core.with_session(SessionManager::takeover_requested)
    }

    /// 旧持有者协作降级：刷盘后释放 lease 并切换为只读跟随。
    pub fn downgrade_to_reader(&self) {
        self.with_session_manager_mut(|manager| manager.release_writer_lease());
    }

    /// 轮询接手请求；有请求时协作降级并返回 `true`。
    pub fn poll_takeover_request(&self) -> bool {
        if self.is_read_only() || !self.takeover_requested() {
            return false;
        }
        self.downgrade_to_reader();
        true
    }
}
