//! `/side` 旁路提问的 legacy RPC 命令。
//!
//! 旁路会话是独立的 [`SideSession`]，只存在内存里；它的事件用
//! `{"type":"side_event","event":<toJsonEvent>}` 写回 legacy 输出，不经过主会话的
//! 事件订阅、v3 fanout 或主会话的 `PermissionRequested`。

use std::sync::Arc;

use kiana_session::agent_session::side::SideSession;
use kiana_session::agent_session::{
    AgentSessionEvent, AgentSessionEventListener, AgentSessionUnsubscribe,
};
use serde_json::{Value, json};

use crate::json_event::{serialize_wire_line, to_json_event};
use crate::rpc_mode::js_values::required_text_field;
use crate::rpc_mode::wire::{success_response, to_value};
use crate::rpc_types::RpcResponse;

use super::{RpcServer, lock};

/// 旁路打开期间的状态：旁路会话 + 它的事件订阅。
pub(crate) struct SideState {
    pub(super) session: Arc<SideSession>,
    pub(super) unsubscribe: AgentSessionUnsubscribe,
}

impl RpcServer {
    /// 关闭并释放旁路（没开过就是空操作）。换会话、关停、rebind 时调用。
    pub(crate) async fn close_side(&self) {
        let Some(state) = lock(&self.side).take() else {
            return;
        };
        (state.unsubscribe)();
        state.session.close().await;
    }

    fn side_state_value(&self) -> Result<Value, String> {
        let state = lock(&self.side);
        let Some(state) = state.as_ref() else {
            return Ok(json!({ "open": false }));
        };
        let side = &state.session;
        let stats = side.stats();
        Ok(json!({
            "open": true,
            "sessionId": side.session_id(),
            "model": side.model().map(|model| format!("{}/{}", model.provider, model.id)),
            "running": side.is_running(),
            "readonlyTools": side.readonly_tools_enabled(),
            "cost": stats.cost,
            "tokens": to_value(&stats.tokens)?,
            "visibleAnswer": side.visible_answer(),
            "messages": side.transcript(),
        }))
    }

    fn subscribe_side_events(self: &Arc<Self>, side: &Arc<SideSession>) -> AgentSessionUnsubscribe {
        let server = Arc::downgrade(self);
        let listener: AgentSessionEventListener = Arc::new(move |event: &AgentSessionEvent| {
            let Some(server) = server.upgrade() else {
                return;
            };
            // 旁路没有交互 UI：权限请求不送主 RPC、不弹主审批，会话自己会按无 UI 拒绝。
            if matches!(event, AgentSessionEvent::PermissionRequested { .. }) {
                return;
            }
            let Ok(event_value) = to_json_event(event) else {
                return;
            };
            let record = json!({ "type": "side_event", "event": event_value });
            if let Ok(line) = serialize_wire_line(&record) {
                server.write_legacy(|io| io.write_raw(&line));
            }
        });
        side.agent_session().subscribe(listener)
    }

    pub(super) async fn side_open(
        self: &Arc<Self>,
        command: &Value,
    ) -> Result<Option<serde_json::Value>, String> {
        if lock(&self.side).is_none() {
            let main = self.session().agent_session();
            let side = Arc::new(SideSession::open(&main).await.map_err(|e| e.to_string())?);
            let unsubscribe = self.subscribe_side_events(&side);
            *lock(&self.side) = Some(SideState {
                session: Arc::clone(&side),
                unsubscribe,
            });
        }
        if let Some(Value::String(message)) = command.get("message")
            && !message.is_empty()
        {
            self.spawn_side_prompt(message.clone());
        }
        Ok(Some(self.side_state_value()?))
    }

    pub(super) fn side_prompt(
        self: &Arc<Self>,
        command: &Value,
    ) -> Result<Option<serde_json::Value>, String> {
        let message = required_text_field(command, "message", "text", "startsWith")?;
        if lock(&self.side).is_none() {
            return Err("No side conversation is open".to_string());
        }
        self.spawn_side_prompt(message);
        Ok(Some(json!({ "accepted": true })))
    }

    fn spawn_side_prompt(self: &Arc<Self>, message: String) {
        let server = Arc::clone(self);
        let task = tokio::task::spawn_local(async move {
            let side = lock(&server.side)
                .as_ref()
                .map(|state| Arc::clone(&state.session));
            let Some(side) = side else {
                return;
            };
            if let Err(error) = side.prompt(message).await {
                let record = json!({
                    "type": "side_event",
                    "event": { "type": "side_error", "error": error.to_string() },
                });
                if let Ok(line) = serialize_wire_line(&record) {
                    server.write_legacy(|io| io.write_raw(&line));
                }
            }
        });
        let mut tasks = lock(&self.line_tasks);
        tasks.retain(|task| !task.is_finished());
        tasks.push(task);
    }

    pub(super) async fn side_abort(self: &Arc<Self>) -> Result<Option<serde_json::Value>, String> {
        let side = lock(&self.side)
            .as_ref()
            .map(|state| Arc::clone(&state.session));
        if let Some(side) = side {
            side.abort().await;
        }
        Ok(Some(self.side_state_value()?))
    }

    pub(super) async fn side_close(self: &Arc<Self>) -> Result<Option<serde_json::Value>, String> {
        self.close_side().await;
        Ok(Some(json!({ "open": false })))
    }

    pub(super) async fn side_bring_back(
        self: &Arc<Self>,
        command: &Value,
    ) -> Result<Option<serde_json::Value>, String> {
        let text = required_text_field(command, "text", "text", "startsWith")?;
        let side = lock(&self.side)
            .as_ref()
            .map(|state| Arc::clone(&state.session));
        let Some(side) = side else {
            return Err("No side conversation is open".to_string());
        };
        side.bring_back(&text).await.map_err(|e| e.to_string())?;
        Ok(Some(json!({ "delivered": true })))
    }

    pub(super) fn side_set_tools(
        self: &Arc<Self>,
        command: &Value,
    ) -> Result<Option<serde_json::Value>, String> {
        let enabled = command
            .get("enabled")
            .and_then(Value::as_bool)
            .ok_or_else(|| "side_set_tools requires a boolean enabled field".to_string())?;
        let side = lock(&self.side)
            .as_ref()
            .map(|state| Arc::clone(&state.session));
        let Some(side) = side else {
            return Err("No side conversation is open".to_string());
        };
        side.set_readonly_tools(enabled);
        Ok(Some(self.side_state_value()?))
    }

    pub(super) async fn side_set_model(
        self: &Arc<Self>,
        command: &Value,
    ) -> Result<Option<serde_json::Value>, String> {
        let text = required_text_field(command, "model", "text", "startsWith")?;
        let (provider, model_id) = text
            .split_once('/')
            .ok_or_else(|| format!("Unknown model: {text}"))?;
        let side = lock(&self.side)
            .as_ref()
            .map(|state| Arc::clone(&state.session));
        let Some(side) = side else {
            return Err("No side conversation is open".to_string());
        };
        side.set_model(provider, model_id)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Some(self.side_state_value()?))
    }

    pub(super) fn side_state(self: &Arc<Self>) -> Result<Option<serde_json::Value>, String> {
        Ok(Some(self.side_state_value()?))
    }

    pub(super) async fn side_dispatch(
        self: &Arc<Self>,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let type_text = command
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let data = match type_text {
            "side_open" => self.side_open(command).await?,
            "side_prompt" => self.side_prompt(command)?,
            "side_abort" => self.side_abort().await?,
            "side_close" => self.side_close().await?,
            "side_bring_back" => self.side_bring_back(command).await?,
            "side_set_tools" => self.side_set_tools(command)?,
            "side_set_model" => self.side_set_model(command).await?,
            _ => self.side_state()?,
        };
        Ok(Some(success_response(id, type_text, data)))
    }
}
