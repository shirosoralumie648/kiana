use std::rc::Rc;

use kiana_agent_core::ThinkingLevel;
use kiana_ai::types::{JsonValue, Model, UserContent};
use kiana_ext_api::ExtensionCapability;
use kiana_ext_api::types::SendMessageOptions;
use rquickjs::{Ctx, Function, Object, Value};
use serde_json::json;

use crate::engine::{EngineResult, HostCall};

use super::api_entry::ApiEntry;
use super::api_events::entry_for_id;
use super::host_object::throw_message;
use super::js_values::{json_value, value_to_json};
use super::loader_messages::{NOT_INITIALIZED_MESSAGE, SET_MODEL_NOT_INITIALIZED_MESSAGE, lock};
use super::runtime_state::runtime_actions;
use super::tool_values::get_all_tools_value;

/// 动作分派（`kiana.*` 的同步动作方法）。未绑定时返回 [`NOT_INITIALIZED_MESSAGE`]。
fn dispatch_action(entry: &ApiEntry, name: &str, args: JsonValue) -> Result<JsonValue, String> {
    entry.check_active()?;
    match name {
        "sendMessage" | "sendUserMessage" | "appendEntry" | "setSessionName" | "setLabel"
        | "setActiveTools" | "setThinkingLevel" => {
            entry.check_capability(ExtensionCapability::SessionMutate)?;
        }
        "getSettings" => entry.check_capability(ExtensionCapability::EnvRead)?,
        _ => {}
    }
    if lock(&entry.shared.actions).is_none() {
        return Err(NOT_INITIALIZED_MESSAGE.to_string());
    }
    let actions = runtime_actions(&entry.shared);
    let args = args.as_array().cloned().unwrap_or_default();
    let argument = |index: usize| args.get(index).cloned().unwrap_or(JsonValue::Null);
    let from = |index: usize| -> JsonValue { argument(index) };
    match name {
        "sendMessage" => {
            let message: kiana_ext_api::types::CustomMessagePayload =
                serde_json::from_value(from(0))
                    .map_err(|error| format!("invalid sendMessage message: {error}"))?;
            let options = argument(1);
            let trigger_turn = options.get("triggerTurn").and_then(JsonValue::as_bool);
            let deliver_as = options
                .get("deliverAs")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| format!("invalid sendMessage options: {error}"))?;
            (actions.send_message)(SendMessageOptions {
                message,
                trigger_turn,
                deliver_as,
            });
            Ok(JsonValue::Null)
        }
        "sendUserMessage" => {
            let content: UserContent = serde_json::from_value(argument(0))
                .map_err(|error| format!("invalid sendUserMessage content: {error}"))?;
            let options = match argument(1) {
                JsonValue::Null => None,
                value => Some(
                    serde_json::from_value(value)
                        .map_err(|error| format!("invalid sendUserMessage options: {error}"))?,
                ),
            };
            (actions.send_user_message)(content, options);
            Ok(JsonValue::Null)
        }
        "appendEntry" => {
            let custom_type = argument(0).as_str().unwrap_or_default().to_string();
            let data = match argument(1) {
                JsonValue::Null => None,
                value => Some(value),
            };
            (actions.append_entry)(custom_type, data);
            Ok(JsonValue::Null)
        }
        "setSessionName" => {
            let name = argument(0).as_str().unwrap_or_default().to_string();
            (actions.set_session_name)(name);
            Ok(JsonValue::Null)
        }
        "getSessionName" => Ok(match (actions.get_session_name)() {
            Some(name) => JsonValue::String(name),
            None => JsonValue::Null,
        }),
        "setLabel" => {
            let entry_id = argument(0).as_str().unwrap_or_default().to_string();
            let label = argument(1).as_str().map(str::to_string);
            (actions.set_label)(entry_id, label);
            Ok(JsonValue::Null)
        }
        "getActiveTools" => {
            Ok(serde_json::to_value((actions.get_active_tools)()).unwrap_or(JsonValue::Null))
        }
        "getSettings" => {
            Ok(serde_json::to_value((actions.get_settings)()).unwrap_or(JsonValue::Null))
        }
        "setActiveTools" => {
            let tool_names: Vec<String> = serde_json::from_value(argument(0))
                .map_err(|error| format!("invalid setActiveTools argument: {error}"))?;
            (actions.set_active_tools)(tool_names);
            Ok(JsonValue::Null)
        }
        "getCommands" => {
            Ok(serde_json::to_value((actions.get_commands)()).unwrap_or(JsonValue::Null))
        }
        "getThinkingLevel" => {
            Ok(serde_json::to_value((actions.get_thinking_level)()).unwrap_or(JsonValue::Null))
        }
        "setThinkingLevel" => {
            let level: ThinkingLevel = serde_json::from_value(argument(0))
                .map_err(|error| format!("invalid thinking level: {error}"))?;
            (actions.set_thinking_level)(level);
            Ok(JsonValue::Null)
        }
        other => Err(format!("Unknown extension action: {other}")),
    }
}

pub(super) fn install_actions<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
    entry_id: u64,
) -> EngineResult<()> {
    {
        let entry = Rc::clone(entry);
        host.set(
            "action",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, name: String, args: Value<'js>| -> EngineResult<Value<'js>> {
                    // `getAllTools` 的每一项带 `reachesTools` 函数，只能就地物化。
                    if name == "getAllTools" {
                        return match get_all_tools_value(&entry, &ctx) {
                            Ok(value) => Ok(value),
                            Err(message) => throw_message(&ctx, message),
                        };
                    }
                    let args = value_to_json(&ctx, args)?;
                    match dispatch_action(&entry, &name, args) {
                        Ok(value) => json_value(&ctx, &value),
                        Err(message) => throw_message(&ctx, message),
                    }
                },
            )?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "isBound",
            Function::new(ctx.clone(), move |name: String| -> bool {
                let _ = name;
                lock(&entry.shared.actions).is_some()
            })?,
        )?;
    }

    {
        let entry = Rc::clone(entry);
        host.set(
            "setModel",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, model: Value<'js>| -> EngineResult<Value<'js>> {
                    super::api_capabilities::require_for_entry(
                        &ctx,
                        &entry,
                        ExtensionCapability::SessionMutate,
                    )?;
                    let model = value_to_json(&ctx, model)?;
                    let kiana: Object<'_> = ctx.globals().get("__kiana")?;
                    let promise: Function<'_> = kiana.get("promise")?;
                    let payload =
                        json_value(&ctx, &json!({ "entry_id": entry_id, "model": model }))?;
                    promise.call(("loader.setModel", payload))
                },
            )?,
        )?;
    }
    Ok(())
}

/// `setModel` 的宿主调用 payload（`__kiana.promise("loader.setModel", ...)`）。
#[derive(serde::Deserialize)]
struct SetModelPayload {
    entry_id: u64,
    model: JsonValue,
}

/// `setModel` 的 host kind 处理器：把绑定后的动作 future 投给 `LocalSet`，完成后 settle。
pub(super) fn handle_set_model(call: HostCall<'_>) -> EngineResult<()> {
    let payload: SetModelPayload = call.payload_json()?;
    let id = call.id();
    let sender = call.completion_sender();
    let Some(entry) = entry_for_id(payload.entry_id) else {
        sender.reject_message(id, NOT_INITIALIZED_MESSAGE);
        return Ok(());
    };
    if let Err(message) = entry.check_capability(ExtensionCapability::SessionMutate) {
        sender.reject_message(id, message);
        return Ok(());
    }
    super::api_capabilities::require_for_context(call.ctx(), ExtensionCapability::SessionMutate)?;
    let Some(actions) = lock(&entry.shared.actions).clone() else {
        sender.reject_message(id, SET_MODEL_NOT_INITIALIZED_MESSAGE);
        return Ok(());
    };
    let model: Model = match serde_json::from_value(payload.model) {
        Ok(model) => model,
        Err(error) => {
            sender.reject_message(id, format!("invalid model: {error}"));
            return Ok(());
        }
    };
    let future = (actions.set_model)(model);
    tokio::task::spawn_local(async move {
        let result = future.await;
        sender.resolve(id, result);
    });
    Ok(())
}
