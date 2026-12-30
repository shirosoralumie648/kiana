//! `/side` 旁路提问的 legacy RPC 命令。
//!
//! 旁路会话是独立的 [`SideSession`]，只存在内存里；它的事件用
//! `{"type":"side_event","event":<toJsonEvent>}` 写回 legacy 输出，不经过主会话的
//! 事件订阅、v3 fanout 或主会话的 `PermissionRequested`。

use std::sync::Arc;
use std::sync::atomic::Ordering;

use kiana_session::agent_session::side::SideSession;
use kiana_session::agent_session::{
    AgentSessionEvent, AgentSessionEventListener, AgentSessionUnsubscribe,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::json_event::{serialize_wire_line, to_json_event};
use crate::rpc_mode::js_values::required_text_field;
use crate::rpc_mode::wire::{success_response, to_value};
use crate::rpc_types::RpcResponse;

use super::{RpcServer, lock};

/// 旁路打开期间的状态：旁路会话 + 它的事件订阅。
pub(crate) struct SideState {
    pub(super) session: Arc<SideSession>,
    pub(super) unsubscribe: AgentSessionUnsubscribe,
    generation: Option<String>,
    epoch: u64,
    prompt_cancel: CancellationToken,
}

async fn run_cancellable<T>(
    cancel: &CancellationToken,
    future: impl std::future::Future<Output = T>,
) -> Option<T> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => None,
        result = future => Some(result),
    }
}

impl RpcServer {
    /// 关闭并释放旁路（没开过就是空操作）。换会话、关停、rebind 时调用。
    pub(crate) async fn close_side(&self) {
        self.side_epoch.fetch_add(1, Ordering::SeqCst);
        let Some(state) = lock(&self.side).take() else {
            return;
        };
        state.prompt_cancel.cancel();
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

    fn subscribe_side_events(
        self: &Arc<Self>,
        side: &Arc<SideSession>,
        generation: Option<String>,
    ) -> AgentSessionUnsubscribe {
        let server = Arc::downgrade(self);
        let session_id = side.session_id().to_owned();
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
            let record = json!({
                "type": "side_event",
                "sessionId": session_id,
                "generation": generation,
                "event": event_value,
            });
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
        let opening_epoch = self
            .side_epoch
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        let generation = command["generation"].as_str().map(str::to_owned);
        if lock(&self.side).is_none() {
            let main = self.session().agent_session();
            let side = Arc::new(SideSession::open(&main).await.map_err(|e| e.to_string())?);
            if self.side_epoch.load(Ordering::SeqCst) != opening_epoch {
                side.close().await;
                return Err("Side open was cancelled".to_string());
            }
            let unsubscribe = self.subscribe_side_events(&side, generation.clone());
            *lock(&self.side) = Some(SideState {
                session: Arc::clone(&side),
                unsubscribe,
                generation: generation.clone(),
                epoch: 0,
                prompt_cancel: CancellationToken::new(),
            });
        } else {
            let mut state = lock(&self.side);
            if let Some(state) = state.as_mut()
                && state.generation != generation
            {
                (state.unsubscribe)();
                state.unsubscribe = self.subscribe_side_events(&state.session, generation.clone());
                state.generation = generation;
                state.epoch = state.epoch.wrapping_add(1);
                state.prompt_cancel.cancel();
                state.prompt_cancel = CancellationToken::new();
            }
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
        match lock(&self.side).as_ref() {
            None => return Err("No side conversation is open".to_string()),
            Some(state) if state.prompt_cancel.is_cancelled() => {
                return Err("Side conversation is stopping".to_string());
            }
            Some(_) => {}
        }
        self.spawn_side_prompt(message);
        Ok(Some(json!({ "accepted": true })))
    }

    fn spawn_side_prompt(self: &Arc<Self>, message: String) {
        let server = Arc::clone(self);
        let side = lock(&self.side).as_ref().map(|state| {
            (
                Arc::clone(&state.session),
                state.generation.clone(),
                state.epoch,
                state.prompt_cancel.clone(),
            )
        });
        let task = tokio::task::spawn_local(async move {
            let Some((side, generation, epoch, cancel)) = side else {
                return;
            };
            if !lock(&server.side)
                .as_ref()
                .is_some_and(|state| Arc::ptr_eq(&state.session, &side) && state.epoch == epoch)
            {
                return;
            }
            let Some(result) = run_cancellable(&cancel, side.prompt(message)).await else {
                return;
            };
            if let Err(error) = result {
                let record = json!({
                    "type": "side_event",
                    "sessionId": side.session_id(),
                    "generation": generation,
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
        self.side_epoch.fetch_add(1, Ordering::SeqCst);
        let side = lock(&self.side).as_mut().map(|state| {
            state.epoch = state.epoch.wrapping_add(1);
            state.prompt_cancel.cancel();
            (Arc::clone(&state.session), state.epoch)
        });
        if let Some((side, epoch)) = side {
            side.abort().await;
            if let Some(state) = lock(&self.side).as_mut()
                && Arc::ptr_eq(&state.session, &side)
                && state.epoch == epoch
            {
                state.prompt_cancel = CancellationToken::new();
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[tokio::test]
    async fn cancellation_during_preflight_prevents_old_dispatch() {
        let cancel = CancellationToken::new();
        let dispatched = AtomicBool::new(false);
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        let prompt = async {
            entered_tx.send(()).expect("test receiver alive");
            resume_rx.await.expect("test sender alive");
            dispatched.store(true, Ordering::SeqCst);
        };
        let run = run_cancellable(&cancel, prompt);
        tokio::pin!(run);
        tokio::select! {
            _ = entered_rx => {},
            _ = &mut run => panic!("prompt completed before preflight was released"),
        }
        cancel.cancel();
        assert!(run.await.is_none());
        assert!(resume_tx.send(()).is_err());
        assert!(!dispatched.load(Ordering::SeqCst));
    }
}
