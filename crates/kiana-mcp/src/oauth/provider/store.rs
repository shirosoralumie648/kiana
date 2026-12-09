use std::sync::MutexGuard;

use async_trait::async_trait;

use crate::oauth::errors::OAuthFailure;

use super::state::reconcile_key_order;
use super::{McpOAuthProvider, McpOAuthState, McpOAuthStateStore, MemoryOAuthStateStore};

impl MemoryOAuthStateStore {
    /// 空存储。
    pub fn new() -> Self {
        MemoryOAuthStateStore::default()
    }

    fn lock(&self) -> MutexGuard<'_, Option<McpOAuthState>> {
        // 中毒只可能来自持锁期间 panic；这里唯一的字段是一个可整体替换的 Option，没有
        // 需要跨字段维护的不变量，所以直接取回内部值继续用（JS 的单线程存储没有"中毒"概念）。
        self.value
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[async_trait]
impl McpOAuthStateStore for MemoryOAuthStateStore {
    async fn load(&self) -> Result<Option<McpOAuthState>, OAuthFailure> {
        // `structuredClone(this.value)`（`Clone` 是深拷贝）。
        Ok(self.lock().clone())
    }

    async fn save(&self, state: McpOAuthState) -> Result<(), OAuthFailure> {
        // `this.value = structuredClone(state)`。
        *self.lock() = Some(state);
        Ok(())
    }
}

impl McpOAuthProvider {
    /// Read the latest state after any in-progress write completes.
    pub(super) async fn load(&self) -> Result<McpOAuthState, OAuthFailure> {
        let _guard = self.writes.lock().await;
        let state = self.store.load().await?;
        Ok(self.own(state))
    }

    /// Serialize read-modify-write operations. The next call reloads persisted state
    /// even if the previous store operation failed or was cancelled.
    pub(super) async fn update<F>(&self, update: F) -> Result<(), OAuthFailure>
    where
        F: FnOnce(McpOAuthState) -> McpOAuthState,
    {
        let _guard = self.writes.lock().await;
        let previous = self.own(self.store.load().await?);
        let mut next = update(previous.clone());
        reconcile_key_order(&previous, &mut next);
        self.store.save(next).await
    }

    /// 只保留 `serverUrl` 与自身逐字相等的状态，否则返回 `{serverUrl}`。
    ///
    /// provider 侧的凭据隔离防线：store 若返回别的服务器的状态（共享或串号的存储），读路径
    /// 表现为"没有凭据"；写路径保存的是本服务器的状态（单槽存储会覆盖掉别的服务器的记录，
    /// 按 URL 分键的存储则不会）。
    ///
    /// TS: `state?.serverUrl === this.serverUrl ? state : { serverUrl: this.serverUrl }`。
    fn own(&self, state: Option<McpOAuthState>) -> McpOAuthState {
        match state {
            Some(state) if state.server_url == self.server_url => state,
            _ => McpOAuthState::new(self.server_url.clone()),
        }
    }
}
