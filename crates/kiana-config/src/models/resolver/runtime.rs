//! Read local configuration separately from the authenticated availability list.
use super::{
    AuthError, AuthOperationOptions, Model, ModelResolverRuntime, ModelRuntime, async_trait,
};

#[async_trait]
impl ModelResolverRuntime for ModelRuntime {
    fn configured_model_ids(&self) -> Vec<(String, String)> {
        use crate::models::remote_catalog::ModelCatalogSource;
        let mut ids = Vec::new();
        for provider in self.model_config_provider_ids() {
            let Some(config) = self.model_provider_config(&provider) else {
                continue;
            };
            for model in config.models.iter().flatten() {
                if self.model_catalog_source(&provider, &model.id) != ModelCatalogSource::Discovered
                {
                    ids.push((provider.clone(), model.id.clone()));
                }
            }
        }
        ids
    }

    fn configured_endpoint(&self, model: &Model) -> bool {
        self.model_provider_config(&model.provider)
            .is_some_and(|config| {
                config.base_url.as_deref().is_some_and(|url| {
                    !url.is_empty()
                        && url.trim_end_matches('/') == model.base_url.trim_end_matches('/')
                })
            })
    }

    fn has_account_catalog(&self, provider: &str) -> bool {
        ModelRuntime::has_account_catalog(self, provider)
    }
    fn get_models(&self) -> Vec<Model> {
        ModelRuntime::get_models(self, None)
    }

    fn get_model(&self, provider: &str, model_id: &str) -> Option<Model> {
        ModelRuntime::get_model(self, provider, model_id)
    }

    fn has_configured_auth(&self, provider: &str) -> bool {
        ModelRuntime::has_configured_auth(self, provider)
    }

    fn get_available_snapshot(&self) -> Vec<Model> {
        ModelRuntime::get_available_snapshot(self)
    }

    async fn get_available(
        &self,
        provider: Option<&str>,
        options: AuthOperationOptions,
    ) -> Result<Vec<Model>, AuthError> {
        ModelRuntime::get_available(self, provider, options).await
    }
}

/// Adapt legacy single-provider runtimes that do not expose a config file.
pub(super) fn local_registration(
    runtime: &(impl ModelResolverRuntime + ?Sized),
) -> Vec<(String, String)> {
    let models = runtime.get_models();
    if let [model] = models.as_slice()
        && !runtime.has_account_catalog(&model.provider)
        && !kiana_ai::providers::all::get_builtin_providers().contains(&model.provider)
        && runtime.has_configured_auth(&model.provider)
        && runtime.get_model(&model.provider, &model.id).is_some()
    {
        return vec![(model.provider.clone(), model.id.clone())];
    }
    Vec::new()
}
