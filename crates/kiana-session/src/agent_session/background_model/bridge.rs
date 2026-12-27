//! 记忆抽取/整理走后台小模型的桥。

use super::*;
use crate::memory_wiring::MemoryModelBridge;
use kiana_ext_api::BoxFuture;

/// 记忆抽取/整理统一走后台小模型入口。
pub(crate) struct ProviderMemoryModel {
    background: Arc<BackgroundModelService>,
    cancel: CancellationToken,
}

impl ProviderMemoryModel {
    pub(crate) fn new(background: Arc<BackgroundModelService>, cancel: CancellationToken) -> Self {
        Self { background, cancel }
    }
}

impl std::fmt::Debug for ProviderMemoryModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProviderMemoryModel")
            .finish_non_exhaustive()
    }
}

impl MemoryModelBridge for ProviderMemoryModel {
    fn complete<'a>(
        &'a self,
        operation: &'static str,
        system: &'a str,
        user: &'a str,
        max_tokens: u64,
        cancel: Option<CancellationToken>,
    ) -> BoxFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let token = cancel.unwrap_or_else(|| self.cancel.clone());
            self.background
                .complete_text(operation, Some(system), user, max_tokens, Some(&token))
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn available(&self) -> bool {
        self.background.is_available()
    }
}
