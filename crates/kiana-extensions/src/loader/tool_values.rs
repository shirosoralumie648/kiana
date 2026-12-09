use std::sync::Arc;

use kiana_ai::types::JsonValue;
use rquickjs::{Ctx, Function, Object, Value};

use crate::engine::EngineResult;

use super::api_entry::ApiEntry;
use super::js_values::{json_value, value_to_json};
use super::loader_messages::{NOT_INITIALIZED_MESSAGE, lock};
use super::runtime_state::runtime_actions;

/// `AgentTool` 的 JS 视图（TS 的 `ToolLoadout.declared/callable/registered` 元素）。
fn agent_tool_value<'js>(
    ctx: &Ctx<'js>,
    tool: &kiana_agent_core::AgentTool,
) -> EngineResult<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set("name", tool.name.clone())?;
    object.set("label", tool.label.clone())?;
    object.set("description", tool.description.clone())?;
    object.set("parameters", json_value(ctx, &tool.parameters)?)?;
    match &tool.constrained_sampling {
        Some(value) => object.set(
            "constrainedSampling",
            json_value(ctx, &serde_json::to_value(value).unwrap_or(JsonValue::Null))?,
        )?,
        None => object.set("constrainedSampling", Value::new_undefined(ctx.clone()))?,
    }
    match &tool.output_schema {
        Some(value) => object.set("outputSchema", json_value(ctx, value)?)?,
        None => object.set("outputSchema", Value::new_undefined(ctx.clone()))?,
    }
    match tool.execution_mode {
        Some(value) => object.set(
            "executionMode",
            json_value(ctx, &serde_json::to_value(value).unwrap_or(JsonValue::Null))?,
        )?,
        None => object.set("executionMode", Value::new_undefined(ctx.clone()))?,
    }
    match tool.replay {
        Some(value) => object.set(
            "replay",
            json_value(ctx, &serde_json::to_value(value).unwrap_or(JsonValue::Null))?,
        )?,
        None => object.set("replay", Value::new_undefined(ctx.clone()))?,
    }
    Ok(object.into_value())
}

pub(super) fn agent_tools_value<'js>(
    ctx: &Ctx<'js>,
    tools: &[kiana_agent_core::AgentTool],
) -> EngineResult<Value<'js>> {
    let array = rquickjs::Array::new(ctx.clone())?;
    for (index, tool) in tools.iter().enumerate() {
        array.set(index, agent_tool_value(ctx, tool)?)?;
    }
    Ok(array.into_value())
}

/// `ToolInfo` 的 JS 视图（TS `getAllTools()` 的元素，含 `reachesTools` 函数）。
///
/// 键顺序与可选性逐字对齐 TS 的对象字面量：
/// `{name, description, parameters, promptGuidelines, exposure, ...(namespace),
/// ...(annotations), ...(reachesTools), sourceInfo}`。`promptGuidelines` 恒存在
/// （缺省为 `undefined`），其余三个可选键在缺省时**省略**。
fn tool_info_value<'js>(
    ctx: &Ctx<'js>,
    tool: kiana_ext_api::types::ToolInfo,
) -> EngineResult<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set("name", tool.name)?;
    object.set("description", tool.description)?;
    object.set("parameters", json_value(ctx, &tool.parameters)?)?;
    match tool.prompt_guidelines {
        Some(guidelines) => object.set(
            "promptGuidelines",
            json_value(
                ctx,
                &serde_json::to_value(guidelines).unwrap_or(JsonValue::Null),
            )?,
        )?,
        None => object.set("promptGuidelines", Value::new_undefined(ctx.clone()))?,
    }
    object.set(
        "exposure",
        json_value(
            ctx,
            &serde_json::to_value(tool.exposure).unwrap_or(JsonValue::Null),
        )?,
    )?;
    if let Some(namespace) = tool.namespace {
        object.set(
            "namespace",
            json_value(
                ctx,
                &serde_json::to_value(namespace).unwrap_or(JsonValue::Null),
            )?,
        )?;
    }
    if let Some(annotations) = tool.annotations {
        object.set(
            "annotations",
            json_value(
                ctx,
                &serde_json::to_value(annotations).unwrap_or(JsonValue::Null),
            )?,
        )?;
    }
    if let Some(reaches) = tool.reaches_tools {
        let reaches = Arc::clone(&reaches);
        object.set(
            "reachesTools",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, input: Value<'js>| -> EngineResult<Value<'js>> {
                    let input = value_to_json(&ctx, input)?;
                    let result = reaches(&input);
                    let json = match result {
                        kiana_ext_api::tool_types::ReachesToolsResult::All => {
                            JsonValue::String("all".to_string())
                        }
                        kiana_ext_api::tool_types::ReachesToolsResult::Names(names) => {
                            JsonValue::Array(names.into_iter().map(JsonValue::String).collect())
                        }
                    };
                    json_value(&ctx, &json)
                },
            )?,
        )?;
    }
    object.set(
        "sourceInfo",
        json_value(
            ctx,
            &serde_json::to_value(tool.source_info).unwrap_or(JsonValue::Null),
        )?,
    )?;
    Ok(object.into_value())
}

/// `kiana.getAllTools()`（需要 JS 函数值，因此不能走 JSON 化的
/// [`dispatch_action`](super::host_actions::dispatch_action)）。
pub(super) fn get_all_tools_value<'js>(
    entry: &ApiEntry,
    ctx: &Ctx<'js>,
) -> Result<Value<'js>, String> {
    entry.check_active()?;
    if lock(&entry.shared.actions).is_none() {
        return Err(NOT_INITIALIZED_MESSAGE.to_string());
    }
    let actions = runtime_actions(&entry.shared);
    let tools = (actions.get_all_tools)();
    let array = rquickjs::Array::new(ctx.clone()).map_err(|error| error.to_string())?;
    for (index, tool) in tools.into_iter().enumerate() {
        let value = tool_info_value(ctx, tool).map_err(|error| error.to_string())?;
        array.set(index, value).map_err(|error| error.to_string())?;
    }
    Ok(array.into_value())
}
