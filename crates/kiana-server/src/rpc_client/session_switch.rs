//! Typed client methods for the legacy session-switch command.

use serde::Serialize;
use serde_json::Value;

use super::{
    RpcClient, RpcClientError, RpcResponse, SessionChangeResult, command_body, deserialize_data,
};

/// Legacy `switch_session` result with the server's read-only indication.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSwitchResult {
    /// Whether the extension cancelled the switch.
    pub cancelled: bool,
    /// `Some(true)` when the server confirmed a read-only switch.
    /// Older servers, writable switches and cancellations can omit this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
}

impl RpcClient {
    /// 切换到另一个会话文件（TS: `switchSession(sessionPath)`）。
    pub async fn switch_session(
        &self,
        session_path: impl Into<String>,
    ) -> Result<SessionChangeResult, RpcClientError> {
        let response = self.send_switch_session(session_path.into()).await?;
        deserialize_data(&response, "switch_session")
    }

    /// Switch sessions and return any read-only indication provided by the server.
    pub async fn switch_session_with_access(
        &self,
        session_path: impl Into<String>,
    ) -> Result<SessionSwitchResult, RpcClientError> {
        let response = self.send_switch_session(session_path.into()).await?;
        deserialize_data(&response, "switch_session")
    }

    async fn send_switch_session(
        &self,
        session_path: String,
    ) -> Result<RpcResponse, RpcClientError> {
        let mut body = command_body("switch_session");
        body.insert("sessionPath".to_string(), Value::String(session_path));
        self.send(body).await
    }
}
