//! Handles legacy RPC model, thinking level, and compaction commands.

use std::sync::Arc;

use kiana_agent_core::QueueMode;
use kiana_ai::types::ModelThinkingLevel;
use kiana_session::agent_session::{ModelCycleResult, ModelMutationOptions};
use serde_json::{Map, Value};

use crate::rpc_mode::js_values::{command_field, is_truthy, js_string, truthy_js_string};

use super::{AgentSessionFacade, RpcResponse, RpcServer, lock, success_response, to_value};

impl RpcServer {
    /// `get_state` 的 data（键序 = §2.5.3 声明序）。
    pub(super) fn session_state_value(
        &self,
        session: &Arc<dyn AgentSessionFacade>,
    ) -> Result<Value, String> {
        let mut state = Map::new();
        if let Some(model) = session.model() {
            state.insert("model".to_string(), to_value(&model)?);
        }
        state.insert(
            "thinkingLevel".to_string(),
            Value::String(thinking_level_text(session.thinking_level())),
        );
        state.insert(
            "isStreaming".to_string(),
            Value::Bool(session.is_streaming()),
        );
        state.insert(
            "isCompacting".to_string(),
            Value::Bool(session.is_compacting()),
        );
        match lock(&self.raw_settings.steering_mode).clone() {
            // 未调用过 setter：读会话的规范化 getter。
            None => {
                state.insert(
                    "steeringMode".to_string(),
                    queue_mode_text(session.steering_mode()),
                );
            }
            // TS 的 `agent.steeringMode = undefined` -> `JSON.stringify` 省略该键。
            Some(None) => {}
            Some(Some(value)) => {
                state.insert("steeringMode".to_string(), value);
            }
        }
        match lock(&self.raw_settings.follow_up_mode).clone() {
            None => {
                state.insert(
                    "followUpMode".to_string(),
                    queue_mode_text(session.follow_up_mode()),
                );
            }
            Some(None) => {}
            Some(Some(value)) => {
                state.insert("followUpMode".to_string(), value);
            }
        }
        if let Some(session_file) = session.session_file() {
            state.insert("sessionFile".to_string(), Value::String(session_file));
        }
        state.insert("sessionId".to_string(), Value::String(session.session_id()));
        if let Some(session_name) = session.session_name() {
            state.insert("sessionName".to_string(), Value::String(session_name));
        }
        match lock(&self.raw_settings.auto_compaction_enabled).clone() {
            None => {
                state.insert(
                    "autoCompactionEnabled".to_string(),
                    Value::Bool(session.auto_compaction_enabled()),
                );
            }
            // TS: `settings.compaction?.enabled ?? true`——`undefined`/`null` 落回默认 `true`。
            Some(None) | Some(Some(Value::Null)) => {
                state.insert("autoCompactionEnabled".to_string(), Value::Bool(true));
            }
            Some(Some(value)) => {
                state.insert("autoCompactionEnabled".to_string(), value);
            }
        }
        state.insert(
            "messageCount".to_string(),
            Value::Number(session.message_count().into()),
        );
        state.insert(
            "pendingMessageCount".to_string(),
            Value::Number(session.pending_message_count().into()),
        );
        Ok(Value::Object(state))
    }

    pub(super) fn set_steering_mode(
        &self,
        session: &dyn AgentSessionFacade,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        // TS 把原始值原样写进 agent/settings；`get_state` 会原样回显（含 `"bogus"`、
        // `undefined`）。Rust 的 `QueueMode` 只能表示两档，所以行为映射到
        // `mode === "all" ? All : OneAtATime`（TS 的 `peek()` 只认 `"all"`），
        // 回显则由 [`RawSessionSettings`] 记录原始 JSON。
        let raw = command_field(command, "mode").cloned();
        *lock(&self.raw_settings.steering_mode) = Some(raw.clone());
        session.set_steering_mode(js_queue_mode(raw.as_ref()));
        Ok(Some(success_response(id, "set_steering_mode", None)))
    }

    pub(super) fn set_follow_up_mode(
        &self,
        session: &dyn AgentSessionFacade,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let raw = command_field(command, "mode").cloned();
        *lock(&self.raw_settings.follow_up_mode) = Some(raw.clone());
        session.set_follow_up_mode(js_queue_mode(raw.as_ref()));
        Ok(Some(success_response(id, "set_follow_up_mode", None)))
    }

    pub(super) fn set_auto_compaction(
        &self,
        session: &dyn AgentSessionFacade,
        command: &Value,
        id: Option<Value>,
    ) -> Result<Option<RpcResponse>, String> {
        let raw = command_field(command, "enabled").cloned();
        // `settings.compaction.enabled = raw`；getter 是 `raw ?? true`。
        *lock(&self.raw_settings.auto_compaction_enabled) = Some(raw.clone());
        session.set_auto_compaction_enabled(enabled_value(raw.as_ref()));
        Ok(Some(success_response(id, "set_auto_compaction", None)))
    }
}

pub(super) async fn set_model(
    session: &dyn AgentSessionFacade,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let provider_raw = command_field(command, "provider");
    let model_id_raw = command_field(command, "modelId");
    let provider = provider_raw.and_then(Value::as_str);
    let model_id = model_id_raw.and_then(Value::as_str);
    let models = session.available_models();
    let model = models.iter().find(|model| {
        provider == Some(model.provider.as_str()) && model_id == Some(model.id.as_str())
    });
    let Some(model) = model.cloned() else {
        return Err(format!(
            "Model not found: {}/{}",
            js_string(provider_raw),
            js_string(model_id_raw)
        ));
    };
    session
        .set_model(model.clone(), ModelMutationOptions::default())
        .await
        .map_err(|error| error.to_string())?;
    Ok(Some(success_response(
        id,
        "set_model",
        Some(to_value(&model)?),
    )))
}

pub(super) async fn cycle_model(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let result = session
        .cycle_model()
        .await
        .map_err(|error| error.to_string())?;
    let data = match result {
        None => Value::Null,
        Some(result) => model_cycle_data(&result)?,
    };
    Ok(Some(success_response(id, "cycle_model", Some(data))))
}

pub(super) fn get_available_models(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let models = session.available_models();
    let mut data = Map::new();
    data.insert("models".to_string(), to_value(&models)?);
    Ok(Some(success_response(
        id,
        "get_available_models",
        Some(Value::Object(data)),
    )))
}

pub(super) fn set_thinking_level(
    session: &dyn AgentSessionFacade,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let level = parse_thinking_level(command_field(command, "level"));
    session.set_thinking_level(level, ModelMutationOptions::default());
    Ok(Some(success_response(id, "set_thinking_level", None)))
}

pub(super) fn cycle_thinking_level(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let level = session.cycle_thinking_level(ModelMutationOptions::default());
    let data = match level {
        None => Value::Null,
        Some(level) => {
            let mut data = Map::new();
            data.insert(
                "level".to_string(),
                Value::String(thinking_level_text(level)),
            );
            Value::Object(data)
        }
    };
    Ok(Some(success_response(
        id,
        "cycle_thinking_level",
        Some(data),
    )))
}

pub(super) fn get_available_thinking_levels(
    session: &dyn AgentSessionFacade,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    let levels: Vec<Value> = session
        .get_available_thinking_levels()
        .into_iter()
        .map(|level| Value::String(thinking_level_text(level)))
        .collect();
    let mut data = Map::new();
    data.insert("levels".to_string(), Value::Array(levels));
    Ok(Some(success_response(
        id,
        "get_available_thinking_levels",
        Some(Value::Object(data)),
    )))
}

pub(super) async fn compact(
    session: &dyn AgentSessionFacade,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    // TS 把原始值交给 `session.compact()`：`if (customInstructions)` 只做真值
    // 判断，随后用模板字符串插进摘要提示，因此真值非字符串会被 `String(v)`
    // 强转（如 `42` -> `"42"`、`{}` -> `"[object Object]"`），falsy 才丢弃。
    let custom_instructions = truthy_js_string(command_field(command, "customInstructions"));
    let result = session
        .compact(custom_instructions)
        .await
        .map_err(|error| error.to_string())?;
    Ok(Some(success_response(
        id,
        "compact",
        Some(to_value(&result)?),
    )))
}

pub(super) fn set_auto_retry(
    session: &dyn AgentSessionFacade,
    command: &Value,
    id: Option<Value>,
) -> Result<Option<RpcResponse>, String> {
    session.set_auto_retry_enabled(enabled_value(command_field(command, "enabled")));
    Ok(Some(success_response(id, "set_auto_retry", None)))
}

/// `set_auto_compaction` / `set_auto_retry` 的 `enabled`：缺失或 `null` 时 TS 把
/// `undefined`/`null` 写进 settings，getter 的 `?? 默认值` 落回 `true`（settings-defaults
/// 的 `compaction.enabled` / `retry.enabled` 都是 true）。
///
/// 已知跨 crate 缺口：TS 的 `SettingsManager.setCompactionEnabled` 原样保存非布尔值，
/// `get_state.autoCompactionEnabled` 会回显 `0`/`"false"`（由 [`super::super::RawSessionSettings`] 复刻）；
/// 但 Rust 的 settings 只能保存 `bool`，因此这些畸形值在**写盘后**（新进程）会退化成
/// 真值对应的布尔（需要 kiana-config/kiana-session 改成可保存原始 JSON 值）。
fn enabled_value(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(value) => is_truthy(Some(value)),
    }
}

/// `ThinkingLevel` 字段的解析：未知/缺失/非字符串 -> `Off`（TS 的 clamp 落到第一档）。
fn parse_thinking_level(value: Option<&Value>) -> ModelThinkingLevel {
    match value.and_then(Value::as_str) {
        Some("minimal") => ModelThinkingLevel::Minimal,
        Some("low") => ModelThinkingLevel::Low,
        Some("medium") => ModelThinkingLevel::Medium,
        Some("high") => ModelThinkingLevel::High,
        Some("xhigh") => ModelThinkingLevel::Xhigh,
        Some("max") => ModelThinkingLevel::Max,
        _ => ModelThinkingLevel::Off,
    }
}

/// `ThinkingLevel` 的 wire 文本；序列化意外失败时回退 `"off"`（防御性兜底，
/// `ModelThinkingLevel` 的 serde 实现实际总是产出字符串）。
fn thinking_level_text(level: ModelThinkingLevel) -> String {
    serde_json::to_value(level)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "off".to_string())
}

/// TS 的队列语义只看 `mode === "all"`（`PendingMessageQueue.peek()`），其它值——包括
/// `undefined`、`null`、数字、对象——都按 `"one-at-a-time"` 处理。
///
/// 已知跨 crate 缺口：TS 把原始值存进 agent 与 settings，`get_state` 会回显原值；
/// Rust 的 [`QueueMode`] 枚举无法表示未知值，`get_state` 的回显由 [`super::super::RawSessionSettings`]
/// 单独保存（持久化到 settings 文件仍是两档，跨进程后丢失畸形值）。
fn js_queue_mode(value: Option<&Value>) -> QueueMode {
    match value {
        Some(Value::String(mode)) if mode == "all" => QueueMode::All,
        _ => QueueMode::OneAtATime,
    }
}

fn queue_mode_text(mode: QueueMode) -> Value {
    match mode {
        QueueMode::All => Value::String("all".to_string()),
        QueueMode::OneAtATime => Value::String("one-at-a-time".to_string()),
    }
}

/// `ModelCycleResult` 不是 `Serialize`：按 `{ model, thinkingLevel, isScoped }` 手工构造。
fn model_cycle_data(result: &ModelCycleResult) -> Result<Value, String> {
    let mut data = Map::new();
    data.insert("model".to_string(), to_value(&result.model)?);
    data.insert(
        "thinkingLevel".to_string(),
        Value::String(thinking_level_text(result.thinking_level)),
    );
    data.insert("isScoped".to_string(), Value::Bool(result.is_scoped));
    Ok(Value::Object(data))
}
