//! 把用户模型声明归一化为目录定义，统一推理等级、能力和模式的表示。

use super::{Map, Value, merge_properties, models_json_schemas};

const LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ModelMode {
    Define,
    Override,
    LegacyDefine,
    LegacyOverride,
}

pub(super) fn normalize_model(
    value: &Value,
    key: Option<&str>,
    legacy_override: bool,
) -> Result<(String, ModelMode, Map<String, Value>), String> {
    let mut entry = value.as_object().cloned().ok_or("must be an object")?;
    let mode = match entry.shift_remove("mode") {
        Some(value) if value == "define" && !legacy_override => ModelMode::Define,
        Some(value) if value == "override" => ModelMode::Override,
        None if legacy_override => ModelMode::LegacyOverride,
        None => ModelMode::LegacyDefine,
        _ => return Err("mode must be 'define' or 'override'".to_owned()),
    };
    let id = match (key, entry.get("id")) {
        (Some(key), None) => key,
        (key, Some(Value::String(id))) if key.is_none_or(|key| key == id) => id,
        _ => return Err("id must be a non-empty string matching the model key".to_owned()),
    };
    if id.trim().is_empty() {
        return Err("id must be a non-empty string".to_owned());
    }
    let id = id.to_owned();
    for (alias, field) in [
        ("displayName", "name"),
        ("maxOutputTokens", "maxTokens"),
        ("costPerMillion", "cost"),
    ] {
        if let Some(value) = entry.shift_remove(alias) {
            entry.entry(field).or_insert(value);
        }
    }
    if let Some(api) = entry.get_mut("api") {
        if api == "google-genai" {
            *api = Value::String("google-generative-ai".into());
        } else if api.as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err("api must be a non-empty string".to_owned());
        }
    }
    if let Some(capabilities) = entry.shift_remove("capabilities") {
        let capabilities = capabilities
            .as_object()
            .ok_or("capabilities must be an object")?;
        if let Some(vision) = capabilities.get("vision") {
            let enabled = vision
                .as_bool()
                .ok_or("capabilities.vision must be a boolean")?;
            let mut input = vec![Value::String("text".into())];
            if enabled {
                input.push(Value::String("image".into()));
            }
            entry.entry("input").or_insert(Value::Array(input));
        }
        if let Some(tools) = capabilities.get("tools") {
            let enabled = tools
                .as_bool()
                .ok_or("capabilities.tools must be a boolean")?;
            let mut compat = take_object(&mut entry, "compat")?.unwrap_or_default();
            compat
                .entry("supportsTools")
                .or_insert(Value::Bool(enabled));
            entry.insert("compat".into(), Value::Object(compat));
        }
        if let Some(reasoning) = capabilities.get("reasoning") {
            entry
                .entry("reasoning")
                .or_insert_with(|| reasoning.clone());
        }
    }
    let is_override = matches!(mode, ModelMode::Override | ModelMode::LegacyOverride);
    if is_override {
        entry.shift_remove("id");
        if entry.contains_key("baseUrl")
            && entry
                .get("baseUrl")
                .and_then(Value::as_str)
                .is_none_or(|url| url.trim().is_empty())
        {
            return Err("baseUrl must be a non-empty string".to_owned());
        }
    } else {
        entry.insert("id".to_owned(), Value::String(id.clone()));
    }
    normalize_thinking(&mut entry)?;
    normalize_extra_body(&mut entry, mode, is_override)?;
    Ok((id, mode, entry))
}

fn normalize_thinking(entry: &mut Map<String, Value>) -> Result<(), String> {
    let mut budgets = take_object(entry, "thinkingBudgets")?;
    let mut compat = take_object(entry, "compat")?;
    if let Some(thinking) = entry.shift_remove("thinking") {
        let thinking = thinking.as_object().ok_or("thinking must be an object")?;
        if let Some(nested) = thinking.get("budgets") {
            let nested = nested
                .as_object()
                .ok_or("thinking.budgets must be an object")?;
            merge_properties(budgets.get_or_insert_with(Map::new), nested.clone());
        }
        if let Some(supported) = normalize_level_map(entry, thinking)? {
            compat.get_or_insert_with(Map::new).insert(
                "thinkingSupportedLevels".to_owned(),
                Value::Array(supported),
            );
        }
        let wire = thinking.get("wireMapping").and_then(Value::as_object);
        if let Some(style) = wire.and_then(|wire| wire.get("style")) {
            let (effort, budget) = match style.as_str() {
                Some("effort") => (true, false),
                Some("budget_tokens") => (false, true),
                Some("effort_and_budget") => (true, true),
                Some("google_thinking" | "custom_body") => (false, false),
                _ => return Err("thinking.wireMapping.style is unknown".to_owned()),
            };
            if !matches!(style.as_str(), Some("google_thinking" | "custom_body")) {
                let compat = compat.get_or_insert_with(Map::new);
                compat
                    .entry("supportsReasoningEffort")
                    .or_insert(Value::Bool(effort));
                compat
                    .entry("supportsThinkingTokenBudget")
                    .or_insert(Value::Bool(budget));
            }
        }
    }
    if let Some(budgets) = budgets {
        for (level, budget) in &budgets {
            if !LEVELS[1..].contains(&level.as_str()) || budget.as_u64().is_none() {
                return Err(format!(
                    "thinking budget for {level:?} must be a non-negative integer for a known reasoning level"
                ));
            }
        }
        compat
            .get_or_insert_with(Map::new)
            .insert("thinkingBudgets".to_owned(), Value::Object(budgets));
    }
    if let Some(compat) = compat {
        entry.insert("compat".to_owned(), Value::Object(compat));
    }
    Ok(())
}

fn normalize_level_map(
    entry: &mut Map<String, Value>,
    thinking: &Map<String, Value>,
) -> Result<Option<Vec<Value>>, String> {
    let mut levels = take_object(entry, "thinkingLevelMap")?;
    if let Some(wire) = thinking.get("wireMapping") {
        let wire = wire
            .as_object()
            .ok_or("thinking.wireMapping must be an object")?;
        if let Some(values) = wire.get("levelValues") {
            let values = values
                .as_object()
                .ok_or("thinking.wireMapping.levelValues must be an object")?;
            merge_properties(levels.get_or_insert_with(Map::new), values.clone());
        }
    }
    let supported = if let Some(supported) = thinking.get("supportedLevels") {
        let supported = supported
            .as_array()
            .ok_or("thinking.supportedLevels must be an array")?;
        for level in supported {
            let level = level
                .as_str()
                .filter(|level| LEVELS.contains(level))
                .ok_or("thinking.supportedLevels contains an unknown level")?;
            if levels
                .as_ref()
                .and_then(|levels| levels.get(level))
                .is_some_and(Value::is_null)
            {
                return Err(format!(
                    "thinking.supportedLevels includes {level:?}, which its wire mapping disables"
                ));
            }
        }
        let enabled = supported.iter().any(|level| level != "off");
        entry.entry("reasoning").or_insert(Value::Bool(enabled));
        Some(supported.clone())
    } else {
        None
    };
    if let Some(levels) = levels {
        entry.insert("thinkingLevelMap".to_owned(), Value::Object(levels));
    }
    Ok(supported)
}

fn normalize_extra_body(
    entry: &mut Map<String, Value>,
    mode: ModelMode,
    is_override: bool,
) -> Result<(), String> {
    let mut params = Map::new();
    let schemas = models_json_schemas();
    let schema = if is_override {
        &schemas.model_override
    } else {
        &schemas.model
    };
    entry.retain(|name, value| {
        if schema["properties"].get(name).is_some() || name == "extraBody" || name == "baseUrl" {
            return true;
        }
        if matches!(mode, ModelMode::Define | ModelMode::Override) {
            params.insert(name.clone(), value.clone());
        }
        false
    });
    let mut has_params = !params.is_empty();
    if let Some(sampling) = take_object(entry, "samplingParams")? {
        merge_properties(&mut params, sampling);
        has_params = true;
    }
    if let Some(compat) = entry.get_mut("compat").and_then(Value::as_object_mut)
        && let Some(body) = take_object(compat, "extraBody")?
    {
        merge_properties(&mut params, body);
        has_params = true;
    }
    if let Some(body) = take_object(entry, "extraBody")? {
        merge_properties(&mut params, body);
        has_params = true;
    }
    if has_params {
        entry.insert("samplingParams".to_owned(), Value::Object(params));
    }
    Ok(())
}

fn take_object(
    entry: &mut Map<String, Value>,
    key: &str,
) -> Result<Option<Map<String, Value>>, String> {
    match entry.shift_remove(key) {
        Some(Value::Object(value)) => Ok(Some(value)),
        Some(_) => Err(format!("{key} must be an object")),
        None => Ok(None),
    }
}
