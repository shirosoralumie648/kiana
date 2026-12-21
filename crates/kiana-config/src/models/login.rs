//! First-party account credentials have a narrower scope than API keys.
//! Apply the same rule at presentation and provider composition, so a
//! later gateway edit cannot redirect an already stored account token.
use super::{
    config_file::{ModelsJsonAuth, ModelsJsonProvider},
    runtime::ModelRuntime,
};
use kiana_ai::auth::login::LoginMethod;

pub(super) fn inherit_login(
    id: &str,
    config: Option<&ModelsJsonProvider>,
    extension: bool,
) -> bool {
    let endpoints = kiana_ai::auth::login::account_endpoints(id);
    if endpoints.is_empty() {
        return true;
    }
    if extension {
        return false;
    }
    let Some(config) = config else {
        return true;
    };
    let trusted = |url: &Option<String>| {
        url.as_deref()
            .is_none_or(|u| endpoints.contains(&u.trim_end_matches('/')))
    };
    config.oauth.is_none()
        && trusted(&config.base_url)
        && config
            .models
            .iter()
            .flatten()
            .all(|model| trusted(&model.base_url))
        && config
            .model_overrides
            .iter()
            .flat_map(|m| m.values())
            .all(|model| trusted(&model.base_url))
}

impl ModelRuntime {
    /// The credential entry point offered in CLI, TUI and upstream presets.
    pub fn provider_login_method(&self, id: &str) -> LoginMethod {
        let config = self.model_provider_config(id);
        let extension = self
            .get_registered_provider_ids()
            .iter()
            .any(|name| name == id);
        if !extension
            && config
                .as_ref()
                .is_some_and(|p| p.auth == Some(ModelsJsonAuth::None))
        {
            return LoginMethod::Local;
        }
        let method = LoginMethod::for_provider(id);
        if method.interactive() && !inherit_login(id, config.as_deref(), extension) {
            return LoginMethod::ApiKey;
        }
        method
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::config_file::ModelsJsonModel;

    #[test]
    fn private_provider_and_model_endpoints_cannot_inherit_account_tokens() {
        let mut config = ModelsJsonProvider {
            base_url: Some("https://api.openai.com/v1/".into()),
            ..Default::default()
        };
        assert!(inherit_login("openai", Some(&config), false));
        assert!(!inherit_login("openai", Some(&config), true));
        assert!(!inherit_login("openrouter", Some(&config), false));
        config.models = Some(vec![ModelsJsonModel {
            id: "custom".into(),
            base_url: Some("https://private.example/v1".into()),
            ..Default::default()
        }]);
        assert!(!inherit_login("openai", Some(&config), false));
        config.models = None;
        config.base_url = Some("https://api.openai.com.private.example/v1".into());
        assert!(!inherit_login("openai", Some(&config), false));
    }
}
