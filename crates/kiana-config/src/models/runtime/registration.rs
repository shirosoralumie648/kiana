//! 启动期间先同步登记扩展渠道和虚拟模型，再等待一次禁网刷新，最后由调用方绑定临时凭据。
//!
//! 目录发布按刷新代次判断新旧。若每个扩展单独启动后台刷新，较晚启动的刷新可能使
//! 凭据绑定的结果过期，用户会在首轮请求前看到渠道缺失。运行中单独登记仍要主动触发刷新。
use std::sync::Arc;

use kiana_ai::models::{ModelsRefreshOptions, ModelsRefreshResult, Provider};

use super::{
    AiError, ModelRuntime, ModelRuntimeError, ProviderConfigInput, VirtualModelDefinition,
};

/// 启动批次内，后续登记立即可见之前成功的条目。单项失败由调用方决定是否继续，不回滚已登记项。
pub struct ExtensionRegistrations<'a>(&'a ModelRuntime);

impl ExtensionRegistrations<'_> {
    /// 登记原生 provider。如果校验失败，调用方可以记录诊断并继续处理下一项。
    pub fn register_native_provider(
        &self,
        provider: Arc<dyn Provider>,
    ) -> Result<(), ModelRuntimeError> {
        self.0.apply_native_provider(provider)
    }

    /// 登记扩展 provider。如果校验失败，调用方可以记录诊断并继续处理下一项。
    pub fn register_provider(
        &self,
        provider_id: &str,
        config: ProviderConfigInput,
    ) -> Result<(), ModelRuntimeError> {
        self.0.apply_provider(provider_id, config)
    }

    /// 登记虚拟模型。如果校验失败，调用方可以记录诊断并继续处理下一项。
    pub fn register_virtual_model(
        &self,
        definition: VirtualModelDefinition,
    ) -> Result<(), ModelRuntimeError> {
        self.0.apply_virtual_model(definition)
    }
}

impl ModelRuntime {
    /// 结束本批次并等待本地目录就绪。即使没有扩展，也要恢复已缓存的模型供启动阶段使用。
    pub async fn register_extensions(
        &self,
        register: impl FnOnce(&ExtensionRegistrations<'_>),
    ) -> Result<ModelsRefreshResult, AiError> {
        register(&ExtensionRegistrations(self));
        self.refresh(ModelsRefreshOptions {
            allow_network: Some(false),
            ..Default::default()
        })
        .await
    }

    /// `registerNativeProvider(provider)`。
    ///
    /// - id `trim()` 后为空 → `Message` 错误，状态不变；
    /// - 同 id 的扩展注册配置会被移除（该 id 之后只保留原生实例 + models.json 覆盖）；
    /// - 登记后立即重组、更新快照，并按 provider 声明的 auth 能力（有 oauth 且无 api_key
    ///   记为 OAuth，否则 ApiKey）做临时配置标记；
    /// - 最后触发一次后台禁网刷新（返回值被丢弃）。
    pub fn register_native_provider(
        &self,
        provider: Arc<dyn Provider>,
    ) -> Result<(), ModelRuntimeError> {
        self.apply_native_provider(provider)?;
        self.spawn_background_refresh();
        Ok(())
    }

    /// `registerProvider(providerId, config)`：**先**校验，失败时不改动已存配置。
    ///
    /// 校验用 `validate_extension_provider`（以内置 provider 与 models.json 配置为参考）。
    /// 成功后：
    /// - 移除同 id 的原生 provider，使该 id 的 base 回退到内置实现（若存在）再叠加扩展配置；
    /// - 新旧配置按“已定义键覆盖”合并（见 `merge_provider_config`）；`images`/`classifiers`
    ///   显式空表也视为已定义，可用来清除旧实现；
    /// - 重组、更新快照、临时配置标记，再触发后台禁网刷新。
    pub fn register_provider(
        &self,
        provider_id: &str,
        config: ProviderConfigInput,
    ) -> Result<(), ModelRuntimeError> {
        self.apply_provider(provider_id, config)?;
        self.spawn_background_refresh();
        Ok(())
    }

    /// `registerVirtualModel(definition)`。
    ///
    /// 校验：
    /// - provider id 与 model id `trim()` 后都非空；
    /// - 同 id 已存在且是**物理**模型 → 冲突错误（同名虚拟模型允许覆盖重注册）。
    ///
    /// 成功后用 `create_virtual_model` 生成目录条目，连同路由回调存入注册表；若该 provider
    /// 重组后没有可用的物理/合成 provider（`recompose_provider` 返回 `None`）且快照未视为
    /// 已配置，则立即标记为已配置（`source: "virtual"`，纯虚拟 provider 不需要凭证）；最后
    /// 更新快照并触发后台禁网刷新。注册本身不会调用路由回调。
    pub fn register_virtual_model(
        &self,
        definition: VirtualModelDefinition,
    ) -> Result<(), ModelRuntimeError> {
        self.apply_virtual_model(definition)?;
        self.spawn_background_refresh();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::runtime::{CreateModelRuntimeOptions, ModelsPathOption};
    use kiana_ai::auth::credential_store::InMemoryCredentialStore;
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn startup_registration_finishes_before_the_inline_key_is_bound() {
        let runtime = ModelRuntime::create(CreateModelRuntimeOptions {
            credentials: Some(Arc::new(InMemoryCredentialStore::new())),
            models_path: ModelsPathOption::Disabled,
            refresh_on_create: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        let provider = runtime.get_provider("openai").unwrap();
        let refreshes = &runtime.inner.availability_refresh_seq;
        let initial = refreshes.load(Ordering::SeqCst);
        runtime
            .register_extensions(|batch| {
                batch
                    .register_native_provider(Arc::clone(&provider))
                    .unwrap();
                batch.register_native_provider(provider).unwrap();
            })
            .await
            .unwrap();
        tokio::task::yield_now().await;
        assert_eq!(refreshes.load(Ordering::SeqCst), initial + 1);
        runtime
            .set_runtime_api_key("anthropic", "temporary-fixture", Default::default())
            .await
            .unwrap();
        assert!(runtime.has_configured_auth("anthropic"));
        assert_eq!(refreshes.load(Ordering::SeqCst), initial + 2);
    }
}
