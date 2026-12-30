//! 桌面端连云端账号中继的 WebSocket 客户端。

use kiana_config::cloud::DeviceSession;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};
use tokio_util::sync::CancellationToken;

use super::PhoneError;

pub type RelaySocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// 一帧最多 96 KiB，和云端 `FRAME_MAX` 一致：48 KiB 密文的 base64url 约 64 KiB，再加 JSON 外壳。
pub const FRAME_MAX: usize = 96 * 1024;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

pub fn relay_url(device: &DeviceSession, pair_id: &str) -> String {
    let base = device
        .origin
        .trim_end_matches('/')
        .replacen("http", "ws", 1);
    format!("{base}/api/phone/relay/{pair_id}")
}

pub(crate) async fn connect(
    device: &DeviceSession,
    pair_id: &str,
    cancel: &CancellationToken,
) -> Result<RelaySocket, PhoneError> {
    let url = relay_url(device, pair_id);
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|_| PhoneError::msg("手机中继地址无效"))?;
    let mut token = HeaderValue::from_str(&format!("Bearer {}", device.access_token()))
        .map_err(|_| PhoneError::msg("设备凭据无效"))?;
    token.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, token);
    let config = WebSocketConfig::default()
        .max_message_size(Some(FRAME_MAX))
        .max_frame_size(Some(FRAME_MAX));
    let connecting = connect_async_with_config(request, Some(config), false);
    let result = tokio::select! {
        _ = cancel.cancelled() => return Err(PhoneError::msg("已取消连接手机中继")),
        result = tokio::time::timeout(CONNECT_TIMEOUT, connecting) => result,
    };
    match result {
        Ok(Ok((socket, _))) => Ok(socket),
        Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response))) => {
            Err(PhoneError::RelayRejected {
                status: response.status().as_u16(),
            })
        }
        Ok(Err(_)) => Err(PhoneError::msg("无法连接手机中继")),
        Err(_) => Err(PhoneError::msg("连接手机中继超时")),
    }
}
