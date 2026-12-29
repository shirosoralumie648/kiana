use kiana_core::mcp_servers::McpClientRegistration;
use serde_json::Value;
use url::Url;

use super::{
    McpOAuthSettings, McpServerEntry, config_to_value, is_truthy, js_string,
    resolve_config_value_or_throw,
};

use super::{
    Arc, ConnectionState, McpClient, McpServerConnection, McpTransportError, stderr_tail,
    take_registered_stdio,
};

impl McpServerConnection {
    pub(super) fn check_ready_to_publish(
        &self,
        client: &McpClient,
    ) -> Result<(), McpTransportError> {
        if self.closed() {
            return Err(McpTransportError::new("shut down while connecting"));
        }
        if client.connection_state() != ConnectionState::Connected {
            return Err(McpTransportError::new("connection closed during setup"));
        }
        self.require_project_access()
    }

    /// `connectOnce` 里 `try { ... }` 的部分：调用传输工厂并在失败时抓取 stderr 尾部。
    pub(super) async fn setup_client(
        &self,
        client: &Arc<McpClient>,
    ) -> Result<(), McpTransportError> {
        // 工厂每轮尝试调用一次；stdio 传输若来自本模块的注册表，在此 take 出来。
        let create = self.inner.create_transport.clone();
        let entry = self.entry.clone();
        let cwd = self.inner.cwd.clone();
        let auth = self.inner.auth_provider.clone();
        let (transport, stdio) = tokio::task::spawn_blocking(move || {
            let transport = create(&entry, &cwd, auth);
            let stdio = take_registered_stdio(&transport);
            (transport, stdio)
        })
        .await
        .map_err(|error| {
            McpTransportError::new(format!("Cannot prepare MCP transport: {error}"))
        })?;
        let result = self
            .setup_connected_client(client, &transport, stdio.as_ref())
            .await;
        if result.is_err()
            && let Some(stdio) = &stdio
        {
            // TS 在 catch 里对任何失败（initialize、tools/list、setup 检查）都抓 stderr 尾部。
            self.set_stderr_tail(stderr_tail(&stdio.stderr()));
        }
        result
    }
}

/// 服务器的 OAuth 设置（clientSecret 每次调用重新解析）。
///
/// TS: `"url" in config ? config.oauth : undefined`——stdio 条目带 `url` 时，`oauth` 也来自
/// 未校验的输入对象。
pub(super) fn oauth_settings_for(entry: &McpServerEntry) -> Result<McpOAuthSettings, String> {
    let config = config_to_value(&entry.config);
    if !config.contains_key("url") {
        return Ok(McpOAuthSettings::default());
    }
    oauth_settings_from_value(&entry.name, config.get("oauth"))
}

/// `oauthSettings()` 的字段读取（`oauth` 已按 JS truthiness/属性语义处理）。
fn oauth_settings_from_value(
    name: &str,
    oauth: Option<&Value>,
) -> Result<McpOAuthSettings, String> {
    let Some(oauth) = oauth else {
        return Ok(McpOAuthSettings::default());
    };
    // TS: `if (!oauth) return {}`；truthy 的非对象值上所有字段都是 `undefined`。
    if !is_truthy(Some(oauth)) {
        return Ok(McpOAuthSettings::default());
    }
    let Some(oauth) = oauth.as_object() else {
        return Ok(McpOAuthSettings::default());
    };
    let client_secret = match oauth.get("clientSecret") {
        None => None,
        // TS 只跳过 `undefined`；`null`/非字符串会进 `resolveConfigValueOrThrow`，在
        // `config.startsWith` 抛 TypeError。
        Some(Value::String(secret)) => Some(
            resolve_config_value_or_throw(
                secret,
                &format!("MCP server \"{name}\" oauth.clientSecret"),
                None,
            )
            .map_err(|error| error.to_string())?,
        ),
        Some(_) => return Err("config.startsWith is not a function".to_string()),
    };
    // TS: `authServerMetadataUrl ? new URL(...) : undefined`。
    let auth_server_metadata_url = match oauth.get("authServerMetadataUrl") {
        Some(url) if is_truthy(Some(url)) => {
            Some(Url::parse(&js_string(Some(url))).map_err(|_| "Invalid URL".to_string())?)
        }
        _ => None,
    };
    // 其余字段只有类型匹配才生效：字符串字段用 `as_str`；`callbackPort` 用 `as_u64` 且必须
    // 能放进 `u16`；`clientRegistration` 只识别 "dcr"/"cimd"，其它值等价于未设置。
    Ok(McpOAuthSettings {
        client_id: oauth
            .get("clientId")
            .and_then(Value::as_str)
            .map(str::to_string),
        client_secret,
        callback_port: oauth
            .get("callbackPort")
            .and_then(Value::as_u64)
            .and_then(|port| u16::try_from(port).ok()),
        callback_url: oauth
            .get("callbackUrl")
            .and_then(Value::as_str)
            .map(str::to_string),
        scope: oauth
            .get("scope")
            .and_then(Value::as_str)
            .map(str::to_string),
        client_name: oauth
            .get("clientName")
            .and_then(Value::as_str)
            .map(str::to_string),
        client_registration: match oauth.get("clientRegistration").and_then(Value::as_str) {
            Some("dcr") => Some(McpClientRegistration::Dcr),
            Some("cimd") => Some(McpClientRegistration::Cimd),
            _ => None,
        },
        auth_server_metadata_url,
    })
}
