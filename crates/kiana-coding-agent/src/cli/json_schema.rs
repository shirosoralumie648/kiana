//! 无头运行启动前读取并校验结构化输出的 JSON Schema。

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use kiana_ai::types::{Tool, ToolCall};
use kiana_ai::utils::validation::validate_tool_arguments;
use kiana_json::js_parse;
use serde_json::{Value, json};

/// 读取内联 JSON、`@path` 或裸路径，校验后返回原始 schema。
pub fn load_and_validate_json_schema(spec: &str) -> Result<Value, String> {
    let schema = if let Some(path) = spec.strip_prefix('@') {
        read_schema_file(path)?
    } else if Path::new(spec).exists() {
        read_schema_file(spec)?
    } else if spec.trim_start().starts_with(['{', '[']) {
        parse_schema(spec)?
    } else if let Ok(schema) = js_parse::parse(spec) {
        schema
    } else {
        read_schema_file(spec)?
    };

    if !schema.is_object() {
        return Err("--json-schema must be a JSON object".to_owned());
    }
    validate_schema(&schema).map_err(|detail| format!("Invalid JSON schema: {detail}"))?;
    Ok(schema)
}

fn read_schema_file(path: &str) -> Result<Value, String> {
    let source = fs::read_to_string(path)
        .map_err(|detail| format!("Failed to read --json-schema file {path}: {detail}"))?;
    parse_schema(&source)
}

fn parse_schema(source: &str) -> Result<Value, String> {
    js_parse::parse(source).map_err(|detail| format!("Failed to parse --json-schema: {detail}"))
}

fn validate_schema(root: &Value) -> Result<(), String> {
    let mut pending = vec![root];
    let mut visited = HashSet::new();
    while let Some(node) = pending.pop() {
        // 本地引用可以形成环，每个 schema 节点只检查一次。
        if !visited.insert(std::ptr::from_ref(node)) || node.is_boolean() {
            continue;
        }
        let object = node
            .as_object()
            .ok_or("subschema must be a JSON object or boolean")?;
        for (keyword, value) in object {
            validate_keyword(root, keyword, value, &mut pending)?;
        }
    }
    Ok(())
}

fn validate_keyword<'a>(
    root: &'a Value,
    keyword: &str,
    value: &'a Value,
    pending: &mut Vec<&'a Value>,
) -> Result<(), String> {
    match keyword {
        "$ref" => pending.push(resolve_local_ref(root, value)?),
        "type" if !value.as_str().is_some_and(is_type_name) => {
            if !value.as_array().is_some_and(|types| !types.is_empty())
                || !is_unique_string_array(value, is_type_name)
            {
                return Err(
                    "type must be a JSON type name or a non-empty array of unique JSON type names"
                        .to_owned(),
                );
            }
        }
        "required" if !is_unique_string_array(value, |_| true) => {
            return Err("required must be an array of unique strings".to_owned());
        }
        "enum" if !value.as_array().is_some_and(|items| !items.is_empty()) => {
            return Err("enum must be a non-empty array".to_owned());
        }
        "pattern" => validate_pattern(value.as_str().ok_or("pattern must be a string")?)?,
        "$defs" | "definitions" | "properties" | "patternProperties" | "dependentSchemas" => {
            let children = value
                .as_object()
                .ok_or_else(|| format!("{keyword} must be an object"))?;
            if keyword == "patternProperties" {
                for pattern in children.keys() {
                    validate_pattern(pattern)?;
                }
            }
            pending.extend(children.values());
        }
        "allOf" | "anyOf" | "oneOf" | "prefixItems" => {
            let children = value
                .as_array()
                .filter(|children| !children.is_empty())
                .ok_or_else(|| format!("{keyword} must be a non-empty array of schemas"))?;
            pending.extend(children);
        }
        "items" if value.is_array() => {
            // 兼容旧版 JSON Schema 的元组写法。
            let children = value
                .as_array()
                .filter(|children| !children.is_empty())
                .ok_or("items must be a schema or a non-empty array of schemas")?;
            pending.extend(children);
        }
        "items"
        | "additionalItems"
        | "additionalProperties"
        | "unevaluatedItems"
        | "unevaluatedProperties"
        | "propertyNames"
        | "contains"
        | "not"
        | "if"
        | "then"
        | "else"
        | "contentSchema" => pending.push(value),
        "dependencies" | "dependentRequired" => {
            let children = value
                .as_object()
                .ok_or_else(|| format!("{keyword} must be an object"))?;
            for child in children.values() {
                if keyword == "dependencies" && !child.is_array() {
                    pending.push(child);
                } else if !is_unique_string_array(child, |_| true) {
                    return Err(format!(
                        "{keyword} property lists must contain unique strings"
                    ));
                }
            }
        }
        "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties" | "maxProperties"
        | "minContains" | "maxContains"
            if !value
                .as_f64()
                .is_some_and(|number| number >= 0.0 && number.fract() == 0.0) =>
        {
            return Err(format!("{keyword} must be a non-negative integer"));
        }
        "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" if !value.is_number() => {
            return Err(format!("{keyword} must be a number"));
        }
        "multipleOf" if !value.as_f64().is_some_and(|number| number > 0.0) => {
            return Err("multipleOf must be a positive number".to_owned());
        }
        "uniqueItems" | "readOnly" | "writeOnly" | "deprecated" if !value.is_boolean() => {
            return Err(format!("{keyword} must be a boolean"));
        }
        "$id" | "$schema" | "$anchor" | "$dynamicAnchor" | "$comment" | "title" | "description"
        | "format" | "contentEncoding" | "contentMediaType"
            if !value.is_string() =>
        {
            return Err(format!("{keyword} must be a string"));
        }
        "examples" if !value.is_array() => return Err("examples must be an array".to_owned()),
        _ => {}
    }
    Ok(())
}

fn resolve_local_ref<'a>(root: &'a Value, value: &Value) -> Result<&'a Value, String> {
    let reference = value.as_str().ok_or("$ref must be a string")?;
    let pointer = reference
        .strip_prefix('#')
        .ok_or("only local $ref is supported")?;
    if pointer
        .split('~')
        .skip(1)
        .any(|part| !part.starts_with(['0', '1']))
    {
        return Err(format!("invalid local $ref JSON pointer {reference:?}"));
    }
    root.pointer(pointer)
        .ok_or_else(|| format!("unresolved local $ref {reference:?}"))
}

fn is_type_name(name: &str) -> bool {
    matches!(
        name,
        "array" | "boolean" | "integer" | "null" | "number" | "object" | "string"
    )
}

fn is_unique_string_array(value: &Value, valid: impl Fn(&str) -> bool) -> bool {
    let mut seen = HashSet::new();
    value.as_array().is_some_and(|items| {
        items.iter().all(|item| {
            item.as_str()
                .is_some_and(|text| valid(text) && seen.insert(text))
        })
    })
}

fn validate_pattern(pattern: &str) -> Result<(), String> {
    // 工具参数校验会先用 regress 编译 pattern。空对象能通过这个探测 schema，
    // 因为 pattern 只约束字符串，最终只会返回编译错误。
    let tool = Tool {
        name: String::new(),
        description: String::new(),
        parameters: json!({"type": "object", "pattern": pattern}),
        constrained_sampling: None,
    };
    validate_tool_arguments(&tool, &ToolCall::default())
        .map(|_| ())
        .map_err(|error| error.message)
}
