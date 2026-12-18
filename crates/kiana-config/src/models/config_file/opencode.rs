//! Local catalog adapter for an already configured OpenCode Go account.
//! Import descriptive metadata only. Credentials and routing stay with Kiana.

use super::*;
use crate::auth::runtime_credentials::RuntimeCredentials;
use kiana_ai::auth::types::{AuthType, CredentialStore};
use kiana_ai::model_catalog::reasoning_options::{
    ModelsDevReasoningOption, get_effort_thinking_level_map,
};
use std::io::Read;
use std::path::PathBuf;

const GO: &str = "opencode-go";
const API: &str = "https://opencode.ai/inference/go/openai/v1";
const COMPATIBLE: &str = "@ai-sdk/openai-compatible";
const MAX_CACHE_BYTES: u64 = 24 * 1024 * 1024;

impl ModelConfig {
    /// Identifies the pinned OpenCode Go chat endpoint. An alias or an
    /// overridden gateway does not inherit its request format guarantees.
    pub fn is_opencode_go_chat(model: &kiana_ai::types::Model) -> bool {
        model.provider == GO
            && model.api == "openai-completions"
            && model.base_url.trim_end_matches('/') == API
    }

    /// Only runtimes using the user's model settings can consult their local
    /// catalog. Explicit definitions, including invalid ones, take precedence.
    pub(in crate::models) async fn for_runtime(
        path: Option<&str>,
        user_path: bool,
        credentials: &RuntimeCredentials,
    ) -> Self {
        let mut config = Self::load_overlays_with_authority(path, user_path).await;
        if !config.user_configuration
            || config.providers.contains_key(GO)
            || config.get_error().is_some()
            || config
                .diagnostics()
                .iter()
                .any(|item| item.provider_id.as_deref() == Some(GO))
        {
            return config;
        }
        let Some(cache) = cache_path() else {
            return config;
        };
        if !tokio::fs::symlink_metadata(&cache)
            .await
            .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_CACHE_BYTES)
        {
            return config;
        }
        // Never import OpenCode's auth.json or run external credential helpers.
        let configured = credentials
            .list(Default::default())
            .await
            .is_ok_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.provider_id == GO && entry.r#type == AuthType::ApiKey)
            });
        if configured
            && let Ok(Some(provider)) =
                tokio::task::spawn_blocking(move || read_cache(&cache)).await
        {
            config.providers.insert(GO.to_string(), Arc::new(provider));
            config.imported_catalog = Some(GO);
        }
        config
    }
}

fn cache_path() -> Option<PathBuf> {
    let root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            kiana_core::home_dir()
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".cache"))
        })?;
    Some(root.join("opencode").join("models.json"))
}

fn read_cache(path: &Path) -> Option<ModelsJsonProvider> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    file.take(MAX_CACHE_BYTES + 1).read_to_end(&mut data).ok()?;
    if data.len() as u64 > MAX_CACHE_BYTES {
        return None;
    }
    parse(&data)
}

fn parse(data: &[u8]) -> Option<ModelsJsonProvider> {
    // Skip all other provider objects, including their model lists.
    #[derive(Deserialize)]
    struct Catalog {
        #[serde(rename = "opencode-go")]
        go: Provider,
    }
    #[derive(Deserialize)]
    struct Provider {
        id: String,
        api: String,
        npm: String,
        models: IndexMap<String, Value>,
    }
    let go = serde_json::from_slice::<Catalog>(data).ok()?.go;
    if go.id != GO || go.api != API || go.npm != COMPATIBLE {
        return None;
    }
    let models: Vec<_> = go
        .models
        .iter()
        .filter_map(|(id, raw)| parse_model(id, raw))
        .collect();
    if models.is_empty() {
        return None;
    }
    Some(ModelsJsonProvider {
        name: Some("OpenCode Go".into()),
        base_url: Some(API.into()),
        api: Some("openai-completions".into()),
        discover_models: Some(false),
        models: Some(models),
        ..Default::default()
    })
}

fn parse_model(id: &str, raw: &Value) -> Option<ModelsJsonModel> {
    if id.is_empty()
        || id.len() > 160
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_./".contains(&c))
        || raw.get("id")?.as_str()? != id
        || raw.get("tool_call")? != true
        || raw.get("status").is_some_and(|value| value == "deprecated")
    {
        return None;
    }
    // The Go catalog also includes Anthropic Messages, Google and Responses
    // models. Never try those over the chat-completions adapter.
    if let Some(provider) = raw.get("provider")
        && (!provider.is_object()
            || provider.get("api").is_some_and(|value| value != API)
            || provider.get("npm").is_some_and(|value| value != COMPATIBLE))
    {
        return None;
    }
    let modalities = raw.get("modalities")?;
    let input = modalities.get("input")?.as_array()?;
    if !input.iter().any(|kind| kind == "text")
        || !modalities
            .get("output")?
            .as_array()?
            .iter()
            .any(|kind| kind == "text")
    {
        return None;
    }
    let mut accepted = vec![ModelInputModality::Text];
    if input.iter().any(|kind| kind == "image") {
        accepted.push(ModelInputModality::Image);
    }
    let context = raw["limit"]["context"].as_u64()?;
    let output = raw["limit"]["output"].as_u64()?;
    if context == 0 || context > 100_000_000 || output == 0 || output > context {
        return None;
    }
    let reasoning = raw["reasoning"].as_bool().unwrap_or(false);
    let options = raw["reasoning_options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(ModelsDevReasoningOption::from_json)
        .collect::<Vec<_>>();
    let thinking_level_map = get_effort_thinking_level_map(&options)
        .and_then(|map| serde_json::from_value(serde_json::to_value(map).ok()?).ok());
    let name = raw["name"]
        .as_str()
        .filter(|name| {
            name.len() <= 160 && !name.trim().is_empty() && !name.chars().any(char::is_control)
        })
        .unwrap_or(id);
    Some(ModelsJsonModel {
        id: id.into(),
        name: Some(name.into()),
        reasoning: Some(reasoning),
        input: Some(accepted),
        context_window: Some(context as f64),
        max_tokens: Some(output as f64),
        cost: cost(&raw["cost"]),
        compat: Some(serde_json::json!({
            "supportsStore": false,
            "supportsDeveloperRole": false,
            "maxTokensField": "max_tokens",
            "supportsReasoningEffort": reasoning && thinking_level_map.is_some(),
            "requiresReasoningContentOnAssistantMessages": raw["interleaved"]["field"]=="reasoning_content",
        })),
        thinking_level_map,
        ..Default::default()
    })
}

fn cost(value: &Value) -> Option<ModelCost> {
    let rate = |name: &str| {
        value
            .get(name)?
            .as_f64()
            .filter(|price| price.is_finite() && *price >= 0.0)
    };
    Some(ModelCost {
        input: rate("input")?,
        output: rate("output")?,
        cache_read: rate("cache_read").unwrap_or_default(),
        cache_write: rate("cache_write").unwrap_or_default(),
        tiers: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn go() -> Value {
        json!({GO:{
            "id":GO, "api":API, "npm":COMPATIBLE, "headers":{"Authorization":"!do not inherit"},
            "models":{"future-model":{
                "id":"future-model","name":"Dynamic model", "tool_call":true,
                "modalities":{"input":["text","image"],"output":["text"]},
                "limit":{"context":24000,"output":4000},
                "cost":{"input":1.4,"output":4.4,"cache_read":0.26},
                "reasoning":true,"reasoning_options":[{"type":"effort","values":["low","high","max"]}],
                "provider":{"api":API}, "headers":{"x-ignore":"untrusted"}, "apiKey":"!never"
            }}
        }})
    }

    fn parse_value(data: &Value) -> Option<ModelsJsonProvider> {
        parse(kiana_json::stringify_native(data).as_bytes())
    }

    #[test]
    fn imported_provider_is_not_a_user_definition_or_a_source_of_unlisted_models() {
        use crate::models::remote_catalog::ModelCatalogSource;
        let mut config = ModelConfig::empty();
        config
            .providers
            .insert(GO.to_owned(), Arc::new(parse_value(&go()).unwrap()));
        assert_eq!(
            config.configured_model_source(GO, "future-model"),
            Some(ModelCatalogSource::Define)
        );
        config.imported_catalog = Some(GO);
        assert_eq!(
            config.configured_model_source(GO, "future-model"),
            Some(ModelCatalogSource::Discovered)
        );
        assert_eq!(config.configured_model_source(GO, "unknown"), None);
    }

    #[test]
    fn derives_model_limits_cost_and_thinking_without_copying_headers_or_credentials() {
        let provider = parse_value(&go()).unwrap();
        assert_eq!(provider.base_url.as_deref(), Some(API));
        assert_eq!(provider.discover_models, Some(false));
        assert!(
            provider.api_key.is_none() && provider.auth.is_none() && provider.headers.is_none()
        );
        let models = provider.models.unwrap();
        assert_eq!(models.len(), 1);
        let model = &models[0];
        assert!(model.headers.is_none());
        assert_eq!(model.id, "future-model");
        assert_eq!(model.context_window, Some(24000.0));
        assert_eq!(model.max_tokens, Some(4000.0));
        assert_eq!(model.cost.as_ref().unwrap().cache_read, 0.26);
        assert_eq!(
            model.thinking_level_map.as_ref().unwrap()["max"].as_deref(),
            Some("max")
        );
        assert_eq!(model.thinking_level_map.as_ref().unwrap()["medium"], None);
    }

    #[test]
    fn rejects_incompatible_endpoints_non_chat_models_and_invalid_limits() {
        for (path, value) in [
            ("/opencode-go/api", json!("https://other.invalid")),
            (
                "/opencode-go/models/future-model/provider/api",
                json!("https://other.invalid"),
            ),
            (
                "/opencode-go/models/future-model/provider",
                json!({"npm":"@ai-sdk/anthropic"}),
            ),
            (
                "/opencode-go/models/future-model/limit/output",
                json!(25000),
            ),
            ("/opencode-go/models/future-model/tool_call", json!(false)),
            ("/opencode-go/models/future-model/id", json!("other id")),
        ] {
            let mut catalog = go();
            *catalog.pointer_mut(path).unwrap() = value;
            assert!(parse_value(&catalog).is_none(), "{path}");
        }
        assert!(parse(b"{}").is_none());
        assert!(parse(b"{").is_none());
    }
}
