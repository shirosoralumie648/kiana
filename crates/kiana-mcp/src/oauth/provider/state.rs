use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::oauth::types::OAuthDiscoveryState;

use super::McpOAuthState;

/// `McpOAuthState` 的已知键（TS 接口的书写顺序；也是补齐"还没记录键序"的字段时的顺序）。
const KNOWN_STATE_KEYS: [&str; 7] = [
    "serverUrl",
    "clientInformation",
    "tokens",
    "tokensExpireAt",
    "codeVerifier",
    "oauthState",
    "discovery",
];

impl std::fmt::Debug for McpOAuthState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpOAuthState").finish_non_exhaustive()
    }
}

impl PartialEq for McpOAuthState {
    /// 相等按字段值判断（键序/原始 discovery 无语义，和 `JSON.stringify` 的读取方一致）；
    /// 显式 `null` 与缺席的序列化结果不同，因此 `null_keys` 参与比较。
    fn eq(&self, other: &Self) -> bool {
        self.server_url == other.server_url
            && self.client_information == other.client_information
            && self.tokens == other.tokens
            && self.tokens_expire_at == other.tokens_expire_at
            && self.code_verifier == other.code_verifier
            && self.oauth_state == other.oauth_state
            && self.discovery == other.discovery
            && self.extra == other.extra
            && self.null_keys == other.null_keys
    }
}

impl McpOAuthState {
    /// `{ serverUrl }`：只属于某个服务器、还没有任何凭据的状态。
    ///
    /// `key_order` 预先放入 `serverUrl`，因此序列化时它固定是第一个键（与 TS 的
    /// `{ serverUrl }` 对象一致）。
    pub fn new(server_url: impl Into<String>) -> Self {
        McpOAuthState {
            server_url: server_url.into(),
            key_order: vec!["serverUrl".to_owned()],
            ..McpOAuthState::default()
        }
    }

    /// `key in state`（`undefined`/缺席为假；显式 `null` 也算存在）。
    fn has_key(&self, key: &str) -> bool {
        match key {
            // 必填字段：序列化总会写 `serverUrl`（哪怕值是空串），所以它永远算"存在"。
            "serverUrl" => true,
            "clientInformation" => self.client_information.is_some() || self.is_explicit_null(key),
            "tokens" => self.tokens.is_some() || self.is_explicit_null(key),
            "tokensExpireAt" => self.tokens_expire_at.is_some() || self.is_explicit_null(key),
            "codeVerifier" => self.code_verifier.is_some() || self.is_explicit_null(key),
            "oauthState" => self.oauth_state.is_some() || self.is_explicit_null(key),
            "discovery" => {
                self.discovery.is_some()
                    || self.discovery_raw.is_some()
                    || self.is_explicit_null(key)
            }
            other => self.extra.contains_key(other),
        }
    }

    /// 该已知可选键在持久化 JSON 里是显式 `null`。
    pub(super) fn is_explicit_null(&self, key: &str) -> bool {
        self.null_keys.iter().any(|existing| existing == key)
    }

    /// 把某个键的显式 `null` 标记清掉（`update` 里写入或删除该键时调用）。
    pub(super) fn clear_explicit_null(&mut self, key: &str) {
        self.null_keys.retain(|existing| existing != key);
    }

    /// 输出顺序：`key_order`（过滤掉已删除的键）→ 已知键的接口顺序 → 未知键的原顺序。
    fn serialized_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = Vec::new();
        for key in &self.key_order {
            self.push_key(key, &mut keys);
        }
        for key in KNOWN_STATE_KEYS {
            self.push_key(key, &mut keys);
        }
        for key in self.extra.keys() {
            self.push_key(key, &mut keys);
        }
        keys
    }

    /// 键存在且尚未收录时追加（保持首次出现的位置）。
    fn push_key(&self, key: &str, keys: &mut Vec<String>) {
        if self.has_key(key) && !keys.iter().any(|existing| existing == key) {
            keys.push(key.to_owned());
        }
    }
}

/// `update` 后的键序维护：修改前存在的键保持原位（被删除的去掉），新键追加到末尾。
///
/// 这正是 `{...value, key: …}` / `delete value.key` 在 JS 对象上的可观察结果。
pub(super) fn reconcile_key_order(previous: &McpOAuthState, next: &mut McpOAuthState) {
    let mut keys: Vec<String> = Vec::new();
    for key in &previous.key_order {
        next.push_key(key, &mut keys);
    }
    for key in previous.extra.keys() {
        next.push_key(key, &mut keys);
    }
    for key in KNOWN_STATE_KEYS {
        next.push_key(key, &mut keys);
    }
    for key in next.extra.keys() {
        next.push_key(key, &mut keys);
    }
    next.key_order = keys;
}

impl Serialize for McpOAuthState {
    /// `JSON.stringify(state)`：按 TS 对象的键序输出，`undefined` 字段省略。
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeMap as _;

        let keys = self.serialized_keys();
        let mut map = serializer.serialize_map(Some(keys.len()))?;
        for key in &keys {
            match key.as_str() {
                "serverUrl" => map.serialize_entry("serverUrl", &self.server_url)?,
                "clientInformation" => {
                    if let Some(value) = &self.client_information {
                        map.serialize_entry("clientInformation", value)?;
                    } else if self.is_explicit_null("clientInformation") {
                        map.serialize_entry("clientInformation", &Value::Null)?;
                    }
                }
                "tokens" => {
                    if let Some(value) = &self.tokens {
                        map.serialize_entry("tokens", value)?;
                    } else if self.is_explicit_null("tokens") {
                        map.serialize_entry("tokens", &Value::Null)?;
                    }
                }
                "tokensExpireAt" => {
                    if let Some(value) = self.tokens_expire_at {
                        // JS 的 `JSON.stringify` 把 1.7e12 写成 `1700000000000`，`NaN` 写成 `null`。
                        map.serialize_entry("tokensExpireAt", &js_number_value(value))?;
                    } else if self.is_explicit_null("tokensExpireAt") {
                        map.serialize_entry("tokensExpireAt", &Value::Null)?;
                    }
                }
                "codeVerifier" => {
                    if let Some(value) = &self.code_verifier {
                        map.serialize_entry("codeVerifier", value)?;
                    } else if self.is_explicit_null("codeVerifier") {
                        map.serialize_entry("codeVerifier", &Value::Null)?;
                    }
                }
                "oauthState" => {
                    if let Some(value) = &self.oauth_state {
                        map.serialize_entry("oauthState", value)?;
                    } else if self.is_explicit_null("oauthState") {
                        map.serialize_entry("oauthState", &Value::Null)?;
                    }
                }
                "discovery" => {
                    // 原始 JSON 优先：TS 的浅拷贝保留未知的嵌套属性（以及无法解析成 typed 的值）。
                    if let Some(raw) = &self.discovery_raw
                        && discovery_matches_raw(self.discovery.as_ref(), raw)
                    {
                        map.serialize_entry("discovery", raw)?;
                        continue;
                    }
                    if let Some(value) = &self.discovery {
                        map.serialize_entry("discovery", value)?;
                    } else if let Some(raw) = &self.discovery_raw {
                        map.serialize_entry("discovery", raw)?;
                    } else if self.is_explicit_null("discovery") {
                        map.serialize_entry("discovery", &Value::Null)?;
                    }
                }
                // 未知键：`{...value}` 把它们原样带回来。
                other => {
                    if let Some(value) = self.extra.get(other) {
                        map.serialize_entry(other, value)?;
                    }
                }
            }
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for McpOAuthState {
    /// `JSON.parse` 的逆过程：记录键序，未知键原样留下；显式 `null` 的已知键记录在
    /// [`null_keys`](McpOAuthState::null_keys)，`discovery` 的原始值记录在
    /// [`discovery_raw`](McpOAuthState::discovery_raw)；类型不符的已知字段按缺席处理。
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de::Error as _;

        let value = Value::deserialize(deserializer)?;
        let Value::Object(fields) = value else {
            return Err(D::Error::custom("McpOAuthState must be a JSON object"));
        };
        let mut state = McpOAuthState {
            key_order: fields.keys().cloned().collect(),
            ..McpOAuthState::default()
        };
        // 逐键分派：已知键解析成 typed 值（类型不符时按缺席），显式 null 只记录进
        // `null_keys`，未知键原样收进 `extra`（保留原相对顺序，写回时照抄）。
        for (key, value) in fields {
            match key.as_str() {
                // 非字符串按空串处理：它不会匹配任何规范化 URL，`own()` 会清空状态。
                "serverUrl" => {
                    if let Value::String(url) = value {
                        state.server_url = url;
                    }
                }
                "clientInformation" => {
                    if value.is_null() {
                        state.null_keys.push(key);
                    } else {
                        state.client_information = serde_json::from_value(value).ok().flatten();
                    }
                }
                "tokens" => {
                    if value.is_null() {
                        state.null_keys.push(key);
                    } else {
                        state.tokens = serde_json::from_value(value).ok().flatten();
                    }
                }
                "tokensExpireAt" => {
                    if value.is_null() {
                        state.null_keys.push(key);
                    } else {
                        state.tokens_expire_at = serde_json::from_value(value).ok().flatten();
                    }
                }
                "codeVerifier" => {
                    if value.is_null() {
                        state.null_keys.push(key);
                    } else {
                        state.code_verifier = serde_json::from_value(value).ok().flatten();
                    }
                }
                "oauthState" => {
                    if value.is_null() {
                        state.null_keys.push(key);
                    } else {
                        state.oauth_state = serde_json::from_value(value).ok().flatten();
                    }
                }
                "discovery" => {
                    if value.is_null() {
                        state.null_keys.push(key);
                    } else {
                        state.discovery = serde_json::from_value(value.clone()).ok();
                        state.discovery_raw = Some(value);
                    }
                }
                _ => {
                    state.extra.insert(key, value);
                }
            }
        }
        Ok(state)
    }
}

/// `discovery_raw` 是否仍然是当前 typed `discovery` 的投影（没有别的路径改过它）。
fn discovery_matches_raw(typed: Option<&OAuthDiscoveryState>, raw: &Value) -> bool {
    let parsed: Option<OAuthDiscoveryState> = serde_json::from_value(raw.clone()).ok();
    parsed.as_ref() == typed
}

/// JS 数字 → JSON 值（整数写在整数字面量里，`-0`/`NaN`/`Infinity` 按 `JSON.stringify` 处理）。
///
/// 与 `oauth::types` 里的同名私有辅助一致；`serde_json::Number` 无法保存 `1e+21` 这种 JS 文本，
/// 因此超出 ±2^53 的整数与浮点交给 `serde_json` 的 f64 写法。
fn js_number_value(value: f64) -> Value {
    if value.is_nan() || value.is_infinite() {
        return Value::Null;
    }
    if value == 0.0 {
        return Value::Number(serde_json::Number::from(0));
    }
    if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        return Value::Number(serde_json::Number::from(value as i64));
    }
    Value::Number(
        serde_json::Number::from_f64(value).unwrap_or_else(|| serde_json::Number::from(0)),
    )
}
