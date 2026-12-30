//! 和云端账号中继的配对接口：开始配对、撤销。

use kiana_config::cloud::{CloudError, DeviceSession, account_request};
use serde_json::json;
use zeroize::Zeroizing;

use super::{PhoneError, e2ee, qr};

const PAIR_VERSION: u64 = 2;
const UPDATE_PROMPT: &str = "请更新 Kiana 电脑端和手机网页，再重新输入 /phone 扫码。";

pub struct PairStart {
    pub pair_id: String,
    pub token: Zeroizing<String>,
    pub expires_at: u64,
}

pub(crate) async fn start(
    device: &DeviceSession,
    desktop_pub_b64: &str,
    ttl_s: u64,
) -> Result<PairStart, PhoneError> {
    let body = json!({
        "desktop_pub_b64": desktop_pub_b64,
        "ttl_s": ttl_s,
        "version": PAIR_VERSION,
    });
    let request = device
        .request(reqwest::Method::POST, "/api/phone/pair/start")?
        .header("Content-Type", "application/json")
        .body(kiana_json::js_object::stringify(&body));
    let mut value = match account_request(request).await {
        Err(CloudError::HttpStatus { status: 410 }) => return Err(PhoneError::msg(UPDATE_PROMPT)),
        result => result?,
    };
    let token = value.get_mut("token").and_then(|token| match token.take() {
        serde_json::Value::String(token) => Some(Zeroizing::new(token)),
        _ => None,
    });
    if value.get("version").and_then(|v| v.as_u64()) != Some(PAIR_VERSION) {
        return Err(PhoneError::msg(UPDATE_PROMPT));
    }
    let pair_id = value
        .get("pair_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| PhoneError::msg("云端没有返回配对编号"))?
        .to_string();
    let token = token.ok_or_else(|| PhoneError::msg("云端没有返回配对码"))?;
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

pub(crate) fn render_qr(
    origin: &str,
    token: &str,
    pairing: &e2ee::PairingKey,
) -> Result<Zeroizing<Vec<String>>, PhoneError> {
    if token.len() != 43 || e2ee::b64url_decode(token).is_none() {
        return Err(PhoneError::msg("配对码无效，请重新输入 /phone。"));
    }
    let key = Zeroizing::new(e2ee::b64url_encode(pairing.as_bytes()));
    let url = Zeroizing::new(format!(
        "{}/phone#pair={token}.{}",
        origin.trim_end_matches('/'),
        key.as_str(),
    ));
    qr::render(&url)
        .map(Zeroizing::new)
        .ok_or_else(|| PhoneError::msg("无法生成配对二维码。"))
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
