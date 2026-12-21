//! Legacy response transport and model IDs for saved configurations.
//! New ChatGPT connections use the `openai` provider and a Kiana-issued
//! dynamic registration. There is no bundled client for the legacy flow.

use std::sync::Arc;

use crate::api::openai_codex_responses::openai_codex_responses_api;
use crate::auth::types::ProviderAuth;
use crate::models::{CreateProviderOptions, Provider, create_provider};
use crate::providers::catalog_chat_models;

/// Preserve transport compatibility without registering a login method.
pub fn openai_codex_provider() -> Arc<dyn Provider> {
    create_provider(CreateProviderOptions {
        id: "openai-codex".into(),
        name: Some("OpenAI Codex (legacy)".into()),
        base_url: Some("https://chatgpt.com/backend-api".into()),
        auth: ProviderAuth {
            api_key: None,
            oauth: None,
        },
        models: catalog_chat_models("openai-codex"),
        api: Some(openai_codex_responses_api().into()),
        ..Default::default()
    })
    .expect("openai-codex provider declares an api implementation")
}
