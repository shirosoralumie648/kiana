//! Optional capability negotiation with a configured account service.
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudCapabilities {
    pub schema: u32,
    pub install_telemetry: String,
    pub legacy_install: bool,
    pub version_check: bool,
    pub managed_updates: bool,
    pub mcp_client_metadata: bool,
    pub session_viewer: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_security: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice_center: Option<bool>,
}

/// Missing or unsupported manifests mean a legacy service. Never send
/// authentication or follow redirects for this public discovery request.
pub async fn discover() -> Option<CloudCapabilities> {
    let origin = crate::config::get_api_base_url()?;
    discover_at(&origin).await
}

/// Discover capabilities at the account origin already resolved by a caller.
/// Callers providing a packaged origin use the same lookup as runtime origins.
pub async fn discover_at(origin: &str) -> Option<CloudCapabilities> {
    if crate::config::is_offline_mode_nonempty() {
        return None;
    }
    let url = format!("{}/api/capabilities", origin.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
        .ok()?;
    let mut response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > 4096 {
            return None;
        }
        bytes.extend(chunk);
    }
    let result: CloudCapabilities = serde_json::from_slice(&bytes).ok()?;
    (result.schema == 1).then_some(result)
}
