//! 和云端账号中继的配对接口：开始配对、撤销。

use kiana_config::cloud::{DeviceSession, account_request};
use serde_json::json;

use super::PhoneError;

pub struct PairStart {
    pub pair_id: String,
    pub token: String,
    pub expires_at: u64,
}

pub(crate) async fn start(
    device: &DeviceSession,
    desktop_pub_b64: &str,
    ttl_s: u64,
) -> Result<PairStart, PhoneError> {
    let body = json!({ "desktop_pub_b64": desktop_pub_b64, "ttl_s": ttl_s });
    let request = device
        .request(reqwest::Method::POST, "/api/phone/pair/start")?
        .header("Content-Type", "application/json")
        .body(kiana_json::js_object::stringify(&body));
    let value = account_request(request).await?;
    let pair_id = value
        .get("pair_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| PhoneError::msg("云端没有返回配对编号"))?
        .to_string();
    let token = value
        .get("token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| PhoneError::msg("云端没有返回配对码"))?
        .to_string();
    let expires_at = value
        .get("expires_at")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| PhoneError::msg("云端没有返回过期时间"))?;
    Ok(PairStart {
        pair_id,
        token,
        expires_at,
    })
}

pub(crate) async fn revoke(device: &DeviceSession, pair_id: &str) -> Result<(), PhoneError> {
    let body = json!({ "pair_id": pair_id });
    let request = device
        .request(reqwest::Method::POST, "/api/phone/pair/revoke")?
        .header("Content-Type", "application/json")
        .body(kiana_json::js_object::stringify(&body));
    account_request(request)
        .await
        .map(|_| ())
        .map_err(PhoneError::from)
}
