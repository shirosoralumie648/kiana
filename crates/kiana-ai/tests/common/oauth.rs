//! Live tests only ever read the user's credentials. No refresh or write-back.
//! Route ChatGPT through its account adapter and never use retired subscription
//! credentials as developer keys, even when the live tests are explicitly enabled.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;

/// `~/.kiana/agent/auth.json`（TS 的 `join(homedir(), ".kiana", "agent", "auth.json")`）。
pub fn auth_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|value| !value.is_empty())?;
    Some(
        PathBuf::from(home)
            .join(".kiana")
            .join("agent")
            .join("auth.json"),
    )
}

/// `loadAuthStorage()`：文件不存在或解析失败时返回空表。
pub fn load_auth_storage() -> HashMap<String, Value> {
    let Some(path) = auth_path() else {
        return HashMap::new();
    };
    let Ok(content) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&content) else {
        return HashMap::new();
    };
    map.into_iter().collect()
}

/// Developer keys and explicitly enabled legacy-compatible key formats.
/// In particular, do not hand a subscription token to a generic API test.
pub fn resolve_api_key(provider: &str) -> Option<String> {
    if live_tests_disabled() || provider == "openai-codex" {
        return None;
    }
    let storage = load_auth_storage();
    let entry = storage.get(provider)?;
    let key = match entry.get("type").and_then(Value::as_str) {
        Some("api_key") => entry.get("key")?,
        Some("oauth")
            if provider == "openrouter"
                || (provider == "github-copilot"
                    && kiana_ai::auth::login::copilot_application_id().is_some()) =>
        {
            entry.get("access").or_else(|| entry.get("accessToken"))?
        }
        _ => return None,
    }
    .as_str()?;
    (!key.is_empty() && !kiana_ai::auth::login::unsupported_subscription(key))
        .then(|| key.to_owned())
}

/// Require the issued client, verified subject, direct-use scope and an
/// unexpired ChatGPT session. Only call this with an OpenAI Responses model.
pub async fn chatgpt_token() -> Option<String> {
    use kiana_ai::auth::{
        oauth::openai_chatgpt::OpenAIChatGPTOAuth,
        types::{Credential, OAuthAuth},
    };
    if live_tests_disabled() {
        return None;
    }
    let Credential::OAuth(account) =
        serde_json::from_value(load_auth_storage().remove("openai")?).ok()?
    else {
        return None;
    };
    if account.expires
        <= std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis() as f64
    {
        return None;
    }
    OpenAIChatGPTOAuth::new()
        .to_auth(&account)
        .await
        .ok()?
        .api_key
}

/// 测试是否应跳过真实 API 调用：环境变量 `KIANA_TEST_NO_NETWORK` 或 `KIANA_OFFLINE` 为真时跳过。
///
/// TS 侧用 `it.skipIf(!resolveApiKey(...))`；Rust 侧把两者合成一个谓词，让 `#[ignore]`
/// 的测试在被显式 `--ignored` 运行时也能先自查。
pub fn live_tests_disabled() -> bool {
    std::env::var("KIANA_TEST_NO_NETWORK").is_ok_and(|value| !value.is_empty())
        || std::env::var("KIANA_OFFLINE").is_ok_and(|value| !value.is_empty())
}
