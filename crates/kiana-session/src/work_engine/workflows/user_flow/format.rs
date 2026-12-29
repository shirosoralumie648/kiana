//! `/flow` 的文本渲染与输入解析（纯函数，不读写 WorkEngine 状态）。

use super::*;
use crate::panel_commands::sanitize_status_text;
use crate::workflow::{Outcome, WorkflowSnapshot};

/// 逐行清洗来自仓库文本的自由文本：保留换行和行首缩进，去掉控制序列。
pub(super) fn sanitize_multiline(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            let indent = line.len() - line.trim_start_matches(' ').len();
            let body = sanitize_status_text(&line[indent..]);
            if body.is_empty() {
                String::new()
            } else {
                format!("{}{body}", " ".repeat(indent))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn describe_run(run_id: &str, status: &WorkflowStatus) -> String {
    match status {
        WorkflowStatus::AwaitingHuman(gate) => format!(
            "流程 {run_id} 停在人工确认 · 节点 {}\n确认：{}\n确认后运行：/flow approve {run_id}",
            gate.node_id, gate.prompt
        ),
        WorkflowStatus::Failed { node_id, message } => format!(
            "流程 {run_id} 在节点 {node_id} 失败：{message}\n核对结果：/flow resume {run_id}\n确认需要重新执行：/flow resume {run_id} --retry"
        ),
        WorkflowStatus::Finished { outcome, output } => {
            let mut text = format!("流程 {run_id} 已结束 · {}", outcome_label(*outcome));
            if !output.is_null() {
                text.push_str(&format!("\n结果：{}", kiana_json::stringify_native(output)));
            }
            text
        }
        other => format!("流程 {run_id}：{}", status_label(other)),
    }
}

pub(super) fn status_label(status: &WorkflowStatus) -> String {
    match status {
        WorkflowStatus::Ready => "就绪".to_string(),
        WorkflowStatus::Running { node_id } => format!("运行中 · {node_id}"),
        WorkflowStatus::Paused => "已暂停".to_string(),
        WorkflowStatus::AwaitingHuman(gate) => format!("等人工确认 · {}", gate.node_id),
        WorkflowStatus::Failed { node_id, message } => format!("失败 · {node_id}：{message}"),
        WorkflowStatus::Finished { outcome, .. } => match outcome {
            Outcome::Passed => "已完成".to_string(),
            Outcome::Failed => "已结束 · 失败".to_string(),
        },
    }
}

pub(super) fn outcome_label(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Passed => "通过",
        Outcome::Failed => "失败",
    }
}

pub(super) fn snapshot_text(run_id: &str, snapshot: &WorkflowSnapshot, cancelled: bool) -> String {
    let mut lines = vec![format!(
        "流程 {run_id}：{}",
        if cancelled {
            "已取消".to_string()
        } else {
            status_label(&snapshot.status)
        }
    )];
    let current = match &snapshot.status {
        WorkflowStatus::Running { node_id } => Some(node_id.as_str()),
        WorkflowStatus::Failed { node_id, .. } => Some(node_id.as_str()),
        WorkflowStatus::AwaitingHuman(gate) => Some(gate.node_id.as_str()),
        _ => None,
    };
    let nodes = definition_nodes(&snapshot.definition);
    snapshot_node_lines(&mut lines, nodes, snapshot, current, 1);
    if cancelled {
        lines.push("这个流程已取消。".to_string());
    } else if let WorkflowStatus::AwaitingHuman(gate) = &snapshot.status {
        lines.push(format!("确认：{}", gate.prompt));
        lines.push(format!("确认后运行：/flow approve {run_id}"));
    } else if let WorkflowStatus::Failed { node_id, message } = &snapshot.status {
        lines.push(format!("在节点 {node_id} 失败：{message}"));
        lines.push(format!("核对：/flow resume {run_id}"));
        lines.push(format!("重试：/flow resume {run_id} --retry"));
    } else if let WorkflowStatus::Finished { output, .. } = &snapshot.status
        && !output.is_null()
    {
        lines.push(format!("结果：{}", kiana_json::stringify_native(output)));
    }
    lines.join("\n")
}

fn snapshot_node_lines(
    lines: &mut Vec<String>,
    nodes: &[Value],
    snapshot: &WorkflowSnapshot,
    current: Option<&str>,
    depth: usize,
) {
    for node in nodes {
        let id = node_id(node);
        let mark = if snapshot.completed.iter().any(|done| done == id) {
            "[x]"
        } else if current == Some(id) {
            "[>]"
        } else {
            "[ ]"
        };
        lines.push(format!(
            "{}{mark} {id} · {}",
            "  ".repeat(depth),
            node_type(node)
        ));
        if node_type(node) == "loop" {
            let body = node
                .get("body")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            snapshot_node_lines(lines, body, snapshot, current, depth + 1);
        }
    }
}

pub(super) fn definition_nodes(definition: &WorkflowDefinition) -> &[Value] {
    definition
        .as_value()
        .get("nodes")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(super) fn definition_description(definition: &WorkflowDefinition) -> String {
    definition
        .as_value()
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| "（没有描述）".to_string())
}

fn node_id(node: &Value) -> &str {
    node.get("id").and_then(Value::as_str).unwrap_or("?")
}

fn node_type(node: &Value) -> &str {
    node.get("type")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
}

fn node_targets(node: &Value) -> Vec<String> {
    let mut targets = Vec::new();
    if let Some(next) = node.get("next").and_then(Value::as_str) {
        targets.push(next.to_string());
    }
    let cases = node.get("cases").and_then(Value::as_array);
    for case in cases.into_iter().flatten() {
        if let Some(next) = case.get("next").and_then(Value::as_str) {
            targets.push(next.to_string());
        }
    }
    if let Some(next) = node.pointer("/default/next").and_then(Value::as_str) {
        targets.push(next.to_string());
    }
    if let Some(body) = node.get("body").and_then(Value::as_array) {
        for inner in body {
            targets.extend(node_targets(inner));
        }
    }
    targets
}

fn node_dependencies(definition: &WorkflowDefinition) -> BTreeMap<String, Vec<String>> {
    let mut dependencies: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for node in definition_nodes(definition) {
        let source = node_id(node).to_string();
        for target in node_targets(node) {
            let entry = dependencies.entry(target).or_default();
            if !entry.contains(&source) {
                entry.push(source.clone());
            }
        }
    }
    dependencies
}

fn required_inputs(definition: &WorkflowDefinition) -> Vec<String> {
    definition
        .as_value()
        .pointer("/inputs/required")
        .and_then(Value::as_array)
        .map(|required| {
            required
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn missing_required_inputs(
    definition: &WorkflowDefinition,
    inputs: &Value,
) -> Vec<String> {
    let provided = inputs.as_object();
    required_inputs(definition)
        .into_iter()
        .filter(|key| provided.is_none_or(|map| !map.contains_key(key)))
        .collect()
}

fn split_input_tokens(text: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut after_equals = false;
    let mut json_depth = 0usize;
    let mut json_string = false;
    let mut json_escaped = false;
    for ch in text.chars() {
        if let Some(marker) = quote {
            current.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == marker {
                quote = None;
            }
            continue;
        }
        if json_depth > 0 {
            current.push(ch);
            match (json_string, json_escaped, ch) {
                (true, true, _) => json_escaped = false,
                (true, false, '\\') => json_escaped = true,
                (true, false, '"') => json_string = false,
                (false, _, '"') => json_string = true,
                (false, _, '{' | '[') => json_depth += 1,
                (false, _, '}' | ']') => json_depth -= 1,
                _ => {}
            }
            continue;
        }
        if (ch == '"' || ch == '\'') && after_equals {
            quote = Some(ch);
            after_equals = false;
            current.push(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            after_equals = false;
            continue;
        }
        if after_equals && (ch == '{' || ch == '[') {
            json_depth = 1;
            after_equals = false;
            current.push(ch);
            continue;
        }
        after_equals = ch == '=';
        current.push(ch);
    }
    if quote.is_some() {
        return Err(format!("输入里的引号没有闭合\n{USAGE}"));
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Ok(tokens)
}

fn quoted_input_value(raw: &str) -> Option<String> {
    let quote = raw.chars().next()?;
    if (quote != '"' && quote != '\'') || raw.len() < 2 || !raw.ends_with(quote) {
        return None;
    }
    let mut out = String::new();
    let mut chars = raw[1..raw.len() - 1].chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    Some(out)
}

fn parse_input_value(
    definition: &WorkflowDefinition,
    key: &str,
    raw: &str,
) -> Result<Value, String> {
    if let Some(value) = quoted_input_value(raw) {
        return Ok(Value::String(value));
    }
    if expected_input_type(definition, key) == Some("string") {
        return Ok(Value::String(raw.to_string()));
    }
    match kiana_json::parse_native(raw) {
        Ok(value) => Ok(value),
        Err(error) if raw.starts_with('{') || raw.starts_with('[') => {
            Err(format!("输入 {key} 不是合法 JSON：{error}"))
        }
        Err(_) => Ok(Value::String(raw.to_string())),
    }
}

pub(super) fn parse_inputs(definition: &WorkflowDefinition, text: &str) -> Result<Value, String> {
    let mut map = serde_json::Map::new();
    for token in split_input_tokens(text)? {
        let Some((key, raw)) = token.split_once('=') else {
            return Err(format!("输入要写成 key=value：{token}\n{USAGE}"));
        };
        if key.is_empty() {
            return Err(format!("输入缺少 key：{token}\n{USAGE}"));
        }
        if map.contains_key(key) {
            return Err(format!("输入 {key} 重复了。\n{USAGE}"));
        }
        map.insert(key.to_string(), parse_input_value(definition, key, raw)?);
    }
    Ok(Value::Object(map))
}

fn expected_input_type<'a>(definition: &'a WorkflowDefinition, key: &str) -> Option<&'a str> {
    definition
        .as_value()
        .pointer("/inputs/properties")
        .and_then(Value::as_object)
        .and_then(|properties| properties.get(key))
        .and_then(|schema| schema.get("type"))
        .and_then(Value::as_str)
}

pub(super) fn check_input_types(
    definition: &WorkflowDefinition,
    inputs: &Value,
) -> Result<(), String> {
    let Some(map) = inputs.as_object() else {
        return Ok(());
    };
    for (key, value) in map {
        let Some(expected) = expected_input_type(definition, key) else {
            continue;
        };
        if !matches_input_type(value, expected) {
            return Err(format!(
                "输入 {key} 的类型不对：需要 {expected}，收到 {}",
                input_type_name(value)
            ));
        }
    }
    Ok(())
}

fn matches_input_type(value: &Value, expected: &str) -> bool {
    match expected {
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn input_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub(super) fn new_run_id(engine: &WorkEngine, name: &str) -> String {
    let start = chrono::Utc::now().timestamp_millis();
    for offset in 0..1000 {
        let candidate = run_id_at(name, start + offset);
        if let Err(WorkEngineError::NotFound(_)) = engine.load_run(&candidate) {
            return candidate;
        }
    }
    run_id_at(name, start)
}

fn run_id_at(name: &str, millis: i64) -> String {
    let suffix = format!("-{millis}");
    let room = 96usize.saturating_sub(suffix.len());
    let prefix: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(room)
        .collect();
    let prefix = if prefix.is_empty() {
        "flow".to_string()
    } else {
        prefix
    };
    format!("{prefix}{suffix}")
}

pub(super) fn preview_text(definition: &WorkflowDefinition) -> String {
    let nodes = definition_nodes(definition);
    let dependencies = node_dependencies(definition);
    let required = required_inputs(definition);
    let mut lines = Vec::new();
    lines.push(format!(
        "流程 {}：{}",
        definition.id(),
        definition_description(definition)
    ));
    lines.push(format!(
        "输入：{}",
        if required.is_empty() {
            "无".to_string()
        } else {
            required.join("、")
        }
    ));
    lines.push(format!("步骤（{}）：", nodes.len()));
    for (index, node) in nodes.iter().enumerate() {
        let id = node_id(node);
        let deps = match dependencies.get(id) {
            Some(deps) if !deps.is_empty() => deps.join("、"),
            _ => "入口".to_string(),
        };
        lines.push(format!(
            "  {}. {id} · {} · {} ← {deps}",
            index + 1,
            node_type(node),
            node_detail(node)
        ));
    }
    let (models, commands) = cost_estimate(definition);
    lines.push(format!(
        "约 {models} 次模型调用、{commands} 条命令；花费取决于模型和上下文"
    ));
    lines.join("\n")
}

fn text_field<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    node.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn node_detail(node: &Value) -> String {
    let count = |key: &str| node.get(key).and_then(Value::as_array).map_or(0, Vec::len);
    match node_type(node) {
        "agent" => format!(
            "Agent {} · 模型 {}",
            text_field(node, "role").unwrap_or("agent"),
            text_field(node, "model").unwrap_or("继承")
        ),
        "fleet" => fleet_detail(node),
        "command" => format!("Command {}", command_argv_text(node)),
        "human_gate" => match text_field(node, "prompt") {
            Some(prompt) => format!("人工确认：{prompt}"),
            None => "人工确认".to_string(),
        },
        "loop" => format!(
            "循环 最多 {} 轮 · 内嵌 {} 步：{}",
            node.get("max_iterations")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .max(1),
            count("body"),
            node.get("body")
                .and_then(Value::as_array)
                .map(|body| body.iter().map(node_id).collect::<Vec<_>>().join("、"))
                .unwrap_or_default()
        ),
        "router" => format!("分支 {} 条", count("cases")),
        other => other.to_string(),
    }
}

fn fleet_detail(node: &Value) -> String {
    let mut parts = Vec::new();
    match node.get("fan_out") {
        Some(Value::Array(members)) => {
            for member in members {
                parts.push(text_field(member, "role").unwrap_or("agent").to_string());
            }
        }
        Some(Value::Object(_)) => {
            let role = node.pointer("/fan_out/role").and_then(Value::as_str);
            parts.push(format!("{}（每个条目）", role.unwrap_or("agent")));
        }
        _ => {}
    }
    if let Some(role) = node
        .pointer("/synthesizer_agent/role")
        .and_then(Value::as_str)
    {
        parts.push(format!("汇总 {role}"));
    }
    if parts.is_empty() {
        "Fleet".to_string()
    } else {
        format!("Fleet {}", parts.join("、"))
    }
}

fn command_argv_text(node: &Value) -> String {
    match node.get("argv") {
        Some(Value::Array(argv)) => argv
            .iter()
            .map(|part| match part {
                Value::String(text) => text.clone(),
                other => kiana_json::stringify_native(other),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Some(Value::String(template)) => template.clone(),
        _ => String::new(),
    }
}

fn cost_estimate(definition: &WorkflowDefinition) -> (usize, usize) {
    count_cost(definition_nodes(definition))
}

fn count_cost(nodes: &[Value]) -> (usize, usize) {
    let mut models = 0;
    let mut commands = 0;
    for node in nodes {
        match node_type(node) {
            "agent" => models += 1,
            "fleet" => models += fleet_member_count(node),
            "command" => commands += 1,
            "loop" => {
                let max = node
                    .get("max_iterations")
                    .and_then(Value::as_u64)
                    .unwrap_or(1)
                    .max(1) as usize;
                let body = node
                    .get("body")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let (body_models, body_commands) = count_cost(body);
                models += body_models * max;
                commands += body_commands * max;
            }
            _ => {}
        }
    }
    (models, commands)
}

fn fleet_member_count(node: &Value) -> usize {
    let mut count = match node.get("fan_out") {
        Some(Value::Array(members)) => members.len(),
        Some(Value::Object(template)) => template
            .get("items")
            .and_then(Value::as_array)
            .map_or(1, Vec::len),
        _ => 0,
    };
    if node
        .get("synthesizer_agent")
        .is_some_and(|value| !value.is_null())
    {
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition() -> WorkflowDefinition {
        WorkflowDefinition::from_value(serde_json::json!({
            "schema_version": 1,
            "id": "demo",
            "entry": "gate",
            "inputs": {
                "type": "object",
                "properties": {
                    "target": {"type": "string"},
                    "version": {"type": "string"},
                    "data": {"type": "object"},
                    "items": {"type": "array"},
                    "count": {"type": "integer"}
                }
            },
            "nodes": [{"id": "gate", "type": "human_gate", "prompt": "ok", "end": "passed"}]
        }))
        .unwrap()
    }

    #[test]
    fn parse_inputs_keeps_json_objects_and_arrays_with_quotes() {
        let definition = definition();
        let inputs = parse_inputs(&definition, r#"data={"name":"a b"} items=["x","y"]"#).unwrap();
        assert_eq!(inputs["data"]["name"].as_str(), Some("a b"));
        assert_eq!(inputs["items"][1].as_str(), Some("y"));
    }

    #[test]
    fn parse_inputs_splits_json_values_at_the_top_level() {
        let definition = definition();
        let inputs = parse_inputs(&definition, r#"data={"a": 1} items=[1, 2]"#).unwrap();
        assert_eq!(inputs["data"]["a"].as_i64(), Some(1));
        assert_eq!(inputs["items"][1].as_i64(), Some(2));
    }

    #[test]
    fn parse_inputs_handles_nested_json_and_escaped_quotes() {
        let definition = definition();
        let inputs = parse_inputs(
            &definition,
            r#"data={"outer": {"inner": "a b \"q\""}} count=2"#,
        )
        .unwrap();
        assert_eq!(inputs["data"]["outer"]["inner"].as_str(), Some("a b \"q\""));
        assert_eq!(inputs["count"].as_i64(), Some(2));
    }

    #[test]
    fn parse_inputs_allows_apostrophes_and_quoted_spaces() {
        let definition = definition();
        let inputs = parse_inputs(&definition, "target=it's count=3").unwrap();
        assert_eq!(inputs["target"].as_str(), Some("it's"));
        assert_eq!(inputs["count"].as_i64(), Some(3));
        let inputs = parse_inputs(&definition, r#"target="a b""#).unwrap();
        assert_eq!(inputs["target"].as_str(), Some("a b"));
    }

    #[test]
    fn parse_inputs_unescapes_quoted_values() {
        let definition = definition();
        let inputs = parse_inputs(&definition, r#"target="say \"hi\" \\ bye""#).unwrap();
        assert_eq!(inputs["target"].as_str(), Some("say \"hi\" \\ bye"));
    }

    #[test]
    fn parse_inputs_rejects_broken_json_objects() {
        let definition = definition();
        let error = parse_inputs(&definition, r#"data={"a":}"#).unwrap_err();
        assert!(error.contains("不是合法 JSON"), "{error}");
        let error = parse_inputs(&definition, "items=[1,").unwrap_err();
        assert!(error.contains("不是合法 JSON"), "{error}");
    }

    #[test]
    fn parse_inputs_keeps_string_typed_numbers_as_strings() {
        let definition = definition();
        let inputs = parse_inputs(&definition, "version=1.2").unwrap();
        assert_eq!(inputs["version"].as_str(), Some("1.2"));
    }

    #[test]
    fn parse_inputs_reports_unclosed_quotes() {
        let definition = definition();
        let error = parse_inputs(&definition, r#"target="a b"#).unwrap_err();
        assert!(error.contains("引号没有闭合"), "{error}");
    }

    #[test]
    fn sanitize_multiline_keeps_layout_and_strips_control_sequences() {
        let text = "流程 demo：描述\x1b[31m红\x1b[0m\n  [ ] a · command\n第二行";
        assert_eq!(
            sanitize_multiline(text),
            "流程 demo：描述红\n  [ ] a · command\n第二行"
        );
    }
}
