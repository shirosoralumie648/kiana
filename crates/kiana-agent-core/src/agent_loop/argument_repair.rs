//! 工具调用参数的容错修复与错误示例。
//!
//! 只修不影响语义的小错（尾逗号、常见别名、bash 命令数组），并且只在正确参数缺失、
//! 只有一种解释时才修。冲突或含义不明的参数不猜，直接报错。修复结果会先写回调用并
//! 进入校验/权限/审批，之后才执行；被截断的内容绝不补全。

use crate::types::{AgentTool, AgentToolCall, JsonObject, JsonValue};

/// 一次工具调用的修复结果。
pub(super) struct RepairedToolCall {
    /// 修复后的调用（未知工具或无法修复时与原调用一致）。
    pub call: AgentToolCall,
    /// 已做的修复说明，供结果和错误提示使用。
    pub notes: Vec<String>,
    /// 修复过程中的冲突/歧义错误；有值时不应继续校验或执行。
    pub error: Option<String>,
}

/// 按工具 schema 修复一次调用。
pub(super) fn repair_tool_call(tools: &[AgentTool], call: &AgentToolCall) -> RepairedToolCall {
    let Some(tool) = tools.iter().find(|tool| tool.name == call.name) else {
        return RepairedToolCall {
            call: call.clone(),
            notes: Vec::new(),
            error: None,
        };
    };

    let mut repaired = call.clone();
    let mut notes = Vec::new();
    if repaired.arguments_error.is_some()
        && let Some(arguments) = repair_trailing_commas(&repaired)
    {
        repaired.arguments = arguments;
        repaired.arguments_error = None;
        notes.push("removed trailing comma".to_string());
    }

    if repaired.arguments_error.is_some() {
        return RepairedToolCall {
            call: repaired,
            notes,
            error: None,
        };
    }

    let mut working = repaired.arguments.clone();
    let mut working_notes = Vec::new();
    let result = (|| -> Result<(), String> {
        if let Some(properties) = schema_properties(tool) {
            apply_alias_rules(&tool.name, &mut working, properties, &mut working_notes)?;
        }
        apply_edit_repairs(&tool.name, &mut working, &mut working_notes)?;
        apply_command_array_repair(&tool.name, &mut working, &mut working_notes);
        Ok(())
    })();

    match result {
        Ok(()) => {
            repaired.arguments = working;
            notes.extend(working_notes);
            RepairedToolCall {
                call: repaired,
                notes,
                error: None,
            }
        }
        Err(error) => RepairedToolCall {
            call: repaired,
            notes,
            error: Some(error),
        },
    }
}

/// 正确写法的简短例子，用于失败提示和修复后的说明。
pub(super) fn tool_usage_example(tool: &AgentTool) -> String {
    let known = match tool.name.as_str() {
        "read" => Some(r#"{"path":"src/main.rs","offset":1,"limit":200}"#),
        "write" => Some(r#"{"path":"src/example.txt","content":"hello\n"}"#),
        "edit" => Some(r#"{"path":"src/main.rs","edits":[{"oldText":"old","newText":"new"}]}"#),
        "bash" => Some(r#"{"command":"ls -la","timeout":30}"#),
        "powershell" => Some(r#"{"command":"Get-ChildItem"}"#),
        "grep" => Some(r#"{"pattern":"TODO","path":"src"}"#),
        "find" => Some(r#"{"pattern":"**/*.rs","path":"src"}"#),
        "ls" => Some(r#"{"path":"src"}"#),
        _ => None,
    };
    if let Some(example) = known {
        return example.to_string();
    }

    let mut example = serde_json::Map::new();
    if let Some(required) = tool
        .parameters
        .get("required")
        .and_then(|value| value.as_array())
    {
        for key in required.iter().filter_map(|value| value.as_str()) {
            let placeholder = schema_properties(tool)
                .and_then(|properties| properties.get(key))
                .map(placeholder_for_schema)
                .unwrap_or_else(|| JsonValue::String("value".to_string()));
            example.insert(key.to_string(), placeholder);
        }
    }
    kiana_json::js_object::stringify(&JsonValue::Object(example))
}

/// 失败提示：保留原错误，追加修复说明（若有）和正确写法例子。
pub(super) fn append_repair_hint(message: &str, notes: &[String], example: &str) -> String {
    let mut text = message.to_string();
    if !notes.is_empty() {
        text.push_str(&format!(
            "\n\nNote: arguments were repaired automatically ({}).",
            notes.join("; ")
        ));
    }
    text.push_str(&format!("\n\nExample: {example}"));
    text
}

/// 成功（或进入审批后失败）时的修复说明。
pub(super) fn repair_success_note(notes: &[String], example: &str) -> Option<String> {
    if notes.is_empty() {
        return None;
    }
    Some(format!(
        "Note: arguments were repaired automatically ({}). Correct call: {example}",
        notes.join("; ")
    ))
}

fn schema_properties(tool: &AgentTool) -> Option<&serde_json::Map<String, JsonValue>> {
    tool.parameters.get("properties")?.as_object()
}

fn placeholder_for_schema(schema: &JsonValue) -> JsonValue {
    match schema.get("type").and_then(|value| value.as_str()) {
        Some("string") => JsonValue::String("value".to_string()),
        Some("number") | Some("integer") => JsonValue::from(0),
        Some("boolean") => JsonValue::Bool(false),
        Some("array") => JsonValue::Array(Vec::new()),
        Some("object") => JsonValue::Object(serde_json::Map::new()),
        _ => JsonValue::String("value".to_string()),
    }
}

const ALIASES: &[(&str, &[&str])] = &[
    ("path", &["file_path", "filePath", "filepath", "file"]),
    ("command", &["cmd"]),
    ("pattern", &["query"]),
    ("content", &["contents", "text", "body"]),
    (
        "limit",
        &["max_results", "maxResults", "max_entries", "maxEntries"],
    ),
];

fn apply_alias_rules(
    tool_name: &str,
    args: &mut JsonObject,
    properties: &serde_json::Map<String, JsonValue>,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    for &(canonical, aliases) in ALIASES {
        if !properties.contains_key(canonical) {
            continue;
        }
        let present: Vec<&str> = aliases
            .iter()
            .copied()
            .filter(|alias| !properties.contains_key(*alias) && args.contains_key(*alias))
            .collect();
        if present.is_empty() {
            continue;
        }
        apply_named_alias(tool_name, args, canonical, &present, "", notes)?;
    }
    Ok(())
}

fn apply_named_alias(
    tool_name: &str,
    args: &mut JsonObject,
    canonical: &str,
    aliases: &[&str],
    location: &str,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    let present: Vec<&str> = aliases
        .iter()
        .copied()
        .filter(|alias| args.contains_key(*alias))
        .collect();
    if present.is_empty() {
        return Ok(());
    }
    let where_suffix = if location.is_empty() {
        String::new()
    } else {
        format!(" ({location})")
    };
    if let Some(canonical_value) = args.get(canonical).cloned() {
        for alias in &present {
            let alias_value = args.get(*alias).expect("present alias");
            if kiana_json::js_object::deep_equal(&canonical_value, alias_value) {
                args.shift_remove(*alias);
                notes.push(format!(
                    "removed redundant '{alias}' (same as '{canonical}')"
                ));
            } else {
                return Err(format!(
                    "Conflicting arguments for tool \"{tool_name}\"{where_suffix}: both '{canonical}' and '{alias}' were provided with different values."
                ));
            }
        }
        return Ok(());
    }

    let first_value = args.get(present[0]).cloned().expect("present first alias");
    for alias in &present[1..] {
        let value = args.get(*alias).expect("present alias");
        if !kiana_json::js_object::deep_equal(&first_value, value) {
            let names = present
                .iter()
                .map(|alias| format!("'{alias}'"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "Ambiguous arguments for tool \"{tool_name}\"{where_suffix}: {names} provide different values for '{canonical}'."
            ));
        }
    }
    for alias in &present {
        args.shift_remove(*alias);
    }
    args.insert(canonical.to_string(), first_value);
    notes.push(format!("renamed '{}' to '{canonical}'", present[0]));
    Ok(())
}

fn apply_edit_repairs(
    tool_name: &str,
    args: &mut JsonObject,
    notes: &mut Vec<String>,
) -> Result<(), String> {
    if tool_name != "edit" {
        return Ok(());
    }
    const EDIT_ALIASES: &[(&str, &[&str])] = &[
        ("oldText", &["old_string", "oldString", "old_text"]),
        ("newText", &["new_string", "newString", "new_text"]),
    ];
    for &(canonical, aliases) in EDIT_ALIASES {
        apply_named_alias(tool_name, args, canonical, aliases, "", notes)?;
    }
    if let Some(edits) = args.get_mut("edits") {
        match edits {
            JsonValue::Array(items) => {
                for (index, item) in items.iter_mut().enumerate() {
                    if let JsonValue::Object(object) = item {
                        let mut object_args: JsonObject = object
                            .iter()
                            .map(|(key, value)| (key.clone(), value.clone()))
                            .collect();
                        let location = format!("edits[{index}]");
                        for &(canonical, aliases) in EDIT_ALIASES {
                            apply_named_alias(
                                tool_name,
                                &mut object_args,
                                canonical,
                                aliases,
                                &location,
                                notes,
                            )?;
                        }
                        *object = object_args.into_iter().collect();
                    }
                }
            }
            JsonValue::Object(object) => {
                let mut object_args: JsonObject = object
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                for &(canonical, aliases) in EDIT_ALIASES {
                    apply_named_alias(
                        tool_name,
                        &mut object_args,
                        canonical,
                        aliases,
                        "edits",
                        notes,
                    )?;
                }
                *object = object_args.into_iter().collect();
            }
            _ => {}
        }
    }
    Ok(())
}

fn apply_command_array_repair(tool_name: &str, args: &mut JsonObject, notes: &mut Vec<String>) {
    if !matches!(tool_name, "bash" | "powershell") {
        return;
    }
    let Some(JsonValue::Array(items)) = args.get("command") else {
        return;
    };
    if items.is_empty() || !items.iter().all(|item| item.is_string()) {
        return;
    }
    let joined = items
        .iter()
        .filter_map(|item| item.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    args.insert("command".to_string(), JsonValue::String(joined));
    notes.push("joined command array into a single string".to_string());
}

fn repair_trailing_commas(call: &AgentToolCall) -> Option<JsonObject> {
    let raw = call
        .arguments_error
        .as_deref()?
        .split_once("\n\nReceived arguments:\n")
        .map(|(_, raw)| raw)?;
    let stripped = strip_trailing_commas(raw)?;
    match kiana_json::js_parse::parse(&stripped).ok()? {
        JsonValue::Object(object) => Some(object.into_iter().collect()),
        _ => None,
    }
}

/// 删掉字符串字面量之外、紧邻 `}` 或 `]`（允许中间空白）的逗号。
/// 不补任何缺失的括号或值：被截断的参数保持原样，不会被当作可修复。
fn strip_trailing_commas(raw: &str) -> Option<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut output = String::with_capacity(raw.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut changed = false;
    for (index, &ch) in chars.iter().enumerate() {
        if in_string {
            output.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            output.push(ch);
            continue;
        }
        if ch == ',' {
            let next = chars[index + 1..]
                .iter()
                .copied()
                .find(|candidate| !candidate.is_whitespace());
            if matches!(next, Some('}') | Some(']')) {
                changed = true;
                continue;
            }
        }
        output.push(ch);
    }
    changed.then_some(output)
}
