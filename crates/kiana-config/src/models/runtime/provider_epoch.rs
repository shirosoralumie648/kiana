//! Built-in provider identity and generation evidence.
use super::{ModelRuntime, Provider};
use std::sync::Arc;

impl ModelRuntime {
    /// `getProvider(providerId)`。
    ///
    /// 取合成后的 provider（虚拟条目已由 `with_virtual_models` 包装在内）；未注册时为
    /// `None`。
    pub fn get_provider(&self, provider_id: &str) -> Option<Arc<dyn Provider>> {
        self.inner.models.get_provider(provider_id)
    }

    /// Returns a generation only while the unwrapped built-in provider is active.
    pub fn builtin_provider_epoch(&self, provider_id: &str) -> Option<u64> {
        let builtin = self.inner.default_builtins.get(provider_id)?;
        let (active, epoch) = self.inner.models.provider_snapshot(provider_id)?;
        Arc::ptr_eq(builtin, &active).then_some(epoch)
    }
}
