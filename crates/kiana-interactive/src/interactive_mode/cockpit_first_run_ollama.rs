//! Local Ollama probing, configuration, and `models.json` persistence for Cockpit first-run setup.

use std::{io::Write, path::Path, time::Duration};

use kiana_ai::types::ModelInputModality;
use kiana_config::models::composer::{
    ProviderChatModelConfig, ProviderConfigInput, ProviderModelConfig, ProviderModelConfigBase,
};
use kiana_config::models::config_file::{ModelConfig, read_models_json};
use kiana_json::js_object::{
    stringify as json_stringify, stringify_pretty as json_stringify_pretty,
};
use serde_json::{Value, json};

pub(super) const OLLAMA_PROVIDER: &str = "ollama";
pub(super) const OLLAMA_BASE: &str = "http://127.0.0.1:11434";
pub(super) const DEFAULT_OLLAMA_CONTEXT_WINDOW: u64 = 32_768;

pub(super) fn is_loopback_endpoint(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(addr)) => addr.is_loopback(),
            Some(url::Host::Ipv6(addr)) => addr.is_loopback(),
            None => false,
        }
}

async fn fetch_ollama_body(url: &str, body: Option<String>, timeout: Duration) -> Option<Vec<u8>> {
    const MAX_RESPONSE: usize = 256 * 1024;
    let client = kiana_core::http_dispatcher::redirect_manual_http_client().ok()?;
    let request = match body {
        Some(payload) => client
            .post(url)
            .header("content-type", "application/json")
            .body(payload),
        None => client.get(url),
    };
    let mut response = request.timeout(timeout).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut out = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(bytes)) if bytes.len() <= MAX_RESPONSE.saturating_sub(out.len()) => {
                out.extend_from_slice(&bytes)
            }
            Ok(None) => return Some(out),
            _ => return None,
        }
    }
}

pub(super) async fn local_model_names() -> Vec<String> {
    let url = format!("{OLLAMA_BASE}/api/tags");
    let Some(body) = fetch_ollama_body(&url, None, Duration::from_secs(2)).await else {
        return Vec::new();
    };
    let Ok(val) = serde_json::from_slice::<Value>(&body) else {
        return Vec::new();
    };
    let mut names: Vec<_> = val["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tag| tag["name"].as_str())
        .filter(|n| !n.trim().is_empty() && !n.chars().any(char::is_control))
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    names
}

pub(super) async fn probe_ollama_context_window(model: &str) -> Option<u64> {
    let payload = json_stringify(&json!({ "name": model }));
    let url = format!("{OLLAMA_BASE}/api/show");
    let body = fetch_ollama_body(&url, Some(payload), Duration::from_secs(1)).await?;
    parse_ollama_context_window(&serde_json::from_slice(&body).ok()?)
}

pub(super) fn parse_ollama_context_window(value: &Value) -> Option<u64> {
    if let Some(params) = value.get("parameters").and_then(Value::as_str) {
        for line in params.lines() {
            let mut parts = line.split_whitespace();
            if parts.next() == Some("num_ctx")
                && let Some(ctx) = parts.next().and_then(|raw| raw.parse::<u64>().ok())
                && ctx > 0
            {
                return Some(ctx);
            }
        }
    }
    value
        .get("model_info")
        .and_then(Value::as_object)
        .and_then(|info| {
            info.iter()
                .filter(|(k, _)| *k == "context_length" || k.ends_with(".context_length"))
                .find_map(|(_, v)| v.as_u64().filter(|&ctx| ctx > 0))
        })
}

pub(super) fn ollama_max_tokens(context_window: u64) -> u64 {
    (context_window / 4)
        .clamp(2_048, 16_384)
        .min(context_window)
}

fn ollama_compat() -> Value {
    json!({
        "supportsStore": false, "supportsDeveloperRole": false,
        "supportsUsageInStreaming": false, "maxTokensField": "max_tokens",
    })
}

pub(super) fn ollama_config(models: &[(&str, u64)]) -> ProviderConfigInput {
    let entries = models
        .iter()
        .map(|&(name, ctx)| {
            ProviderModelConfig::Chat(ProviderChatModelConfig {
                base: ProviderModelConfigBase {
                    id: name.to_owned(),
                    name: name.to_owned(),
                    input: vec![ModelInputModality::Text],
                    ..Default::default()
                },
                context_window: ctx as f64,
                max_tokens: ollama_max_tokens(ctx) as f64,
                compat: Some(ollama_compat()),
                ..Default::default()
            })
        })
        .collect();
    ProviderConfigInput {
        name: Some("Ollama".into()),
        base_url: Some(format!("{OLLAMA_BASE}/v1")),
        api_key: Some("ollama".into()),
        api: Some("openai-completions".into()),
        models: Some(entries),
        ..Default::default()
    }
}

fn ollama_model_json(id: &str, ctx: u64) -> Value {
    json!({
        "id": id, "name": id, "input": ["text"],
        "contextWindow": ctx, "maxTokens": ollama_max_tokens(ctx), "compat": ollama_compat(),
    })
}

fn merge_ollama_provider(doc: &mut Value, model_id: &str, ctx: u64) -> Result<(), String> {
    let root = doc
        .as_object_mut()
        .ok_or("models.json root must be an object")?;
    let providers = root
        .entry("providers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("models.json providers must be an object")?;
    let provider = providers
        .entry(OLLAMA_PROVIDER)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("models.json ollama provider must be an object")?;
    for (key, value) in [
        ("name", "Ollama".to_owned()),
        ("baseUrl", format!("{OLLAMA_BASE}/v1")),
        ("apiKey", "ollama".to_owned()),
        ("api", "openai-completions".to_owned()),
    ] {
        provider.entry(key).or_insert(Value::String(value));
    }
    let entry = ollama_model_json(model_id, ctx);
    match provider.entry("models").or_insert_with(|| json!([])) {
        Value::Array(models) => {
            match models
                .iter_mut()
                .find(|m| m["id"].as_str() == Some(model_id))
            {
                Some(slot) => *slot = entry,
                None => models.push(entry),
            }
        }
        Value::Object(models) => {
            models.insert(model_id.to_owned(), entry);
        }
        _ => return Err("models.json ollama.models must be an array or object".to_owned()),
    }
    match ModelConfig::validate_overlay_document(doc).first() {
        Some(err) => Err(err.to_string()),
        None => Ok(()),
    }
}

pub(super) async fn persist_ollama_model(
    path: &Path,
    model_id: &str,
    ctx: u64,
) -> Result<(), String> {
    let mut doc = read_models_json(path)
        .await?
        .unwrap_or_else(|| json!({ "providers": {} }));
    merge_ollama_provider(&mut doc, model_id, ctx)?;
    let serialized = format!("{}\n", json_stringify_pretty(&doc, 2));
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temp.write_all(serialized.as_bytes())
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    temp.persist(path).map_err(|e| e.error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ollama_context_window_honors_metadata_and_defaults_to_32768() {
        assert_eq!(
            parse_ollama_context_window(&json!({
                "model_info": { "qwen2.context_length": 131_072 }
            })),
            Some(131_072)
        );
        assert_eq!(
            parse_ollama_context_window(&json!({
                "parameters": "temperature 0.2\nnum_ctx 65536\n",
                "model_info": { "llama.context_length": 131_072 }
            })),
            Some(65_536)
        );
        assert_eq!(parse_ollama_context_window(&json!({})), None);

        let config = ollama_config(&[("qwen2.5:14b", DEFAULT_OLLAMA_CONTEXT_WINDOW)]);
        let ProviderModelConfig::Chat(chat) = &config.models.expect("models")[0] else {
            panic!("expected chat model");
        };
        assert_eq!(chat.context_window, 32_768.0);
        assert_eq!(chat.max_tokens, 8_192.0);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn persist_ollama_model_writes_valid_models_json_and_preserves_other_providers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("models.json");
        std::fs::write(
            &path,
            json_stringify_pretty(
                &json!({
                    "providers": {
                        "custom": {
                            "baseUrl": "http://127.0.0.1:8080/v1",
                            "apiKey": "custom",
                            "api": "openai-completions",
                            "models": [{ "id": "local-a" }]
                        }
                    }
                }),
                2,
            ),
        )
        .expect("seed models.json");

        persist_ollama_model(&path, "qwen2.5:14b", 65_536)
            .await
            .expect("persist ollama model");
        let saved = read_models_json(&path)
            .await
            .expect("read saved")
            .expect("document exists");
        assert!(ModelConfig::validate_overlay_document(&saved).is_empty());
        assert!(saved["providers"]["custom"].is_object());
        assert_eq!(
            saved["providers"]["ollama"]["baseUrl"],
            json!("http://127.0.0.1:11434/v1")
        );
        assert_eq!(
            saved["providers"]["ollama"]["models"][0]["id"],
            json!("qwen2.5:14b")
        );
        assert_eq!(
            saved["providers"]["ollama"]["models"][0]["contextWindow"],
            json!(65_536)
        );
        assert_eq!(
            saved["providers"]["ollama"]["models"][0]["maxTokens"],
            json!(16_384)
        );

        let corrupt_path = dir.path().join("corrupt.json");
        std::fs::write(&corrupt_path, "{ not valid json").expect("seed corrupt");
        assert!(
            persist_ollama_model(&corrupt_path, "llama3", 32_768)
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(&corrupt_path).expect("read corrupt"),
            "{ not valid json"
        );
    }
}
