//! Only declarations alongside steps are contracts. Ordinary instructions,
//! allowed-tools and descriptions carry no schema or availability guarantee.
use super::printable;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) type Catalogue = BTreeMap<String, (Value, Option<Value>)>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    tool: String,
    inputs: Option<BTreeMap<String, String>>,
    #[serde(default)]
    reads: Vec<String>,
}

#[derive(Debug, PartialEq)]
enum Check {
    Ok,
    Unknown(&'static str),
    Mismatch(&'static str),
}

fn complex(node: &Value) -> bool {
    !node.is_object()
        || [
            "$ref",
            "allOf",
            "oneOf",
            "anyOf",
            "not",
            "if",
            "patternProperties",
            "dependentSchemas",
            "unevaluatedProperties",
        ]
        .iter()
        .any(|k| node.get(k).is_some())
}

fn field(mut schema: &Value, path: &str, kind: Option<&str>) -> Check {
    for key in path.split('.') {
        if key.is_empty()
            || complex(schema)
            || schema.get("type").and_then(Value::as_str) != Some("object")
        {
            return Check::Unknown("字段结构不明确");
        }
        if let Some(child) = schema.get("properties").and_then(|v| v.get(key)) {
            schema = child;
        } else if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
            return Check::Mismatch("闭合定义中缺少字段");
        } else {
            return Check::Unknown("开放结构，无法证明字段不存在");
        }
    }
    let Some(kind) = kind else { return Check::Ok };
    let Some(actual) = schema.get("type").and_then(Value::as_str) else {
        return Check::Unknown("类型未声明");
    };
    let valid = [
        "boolean", "null", "array", "integer", "number", "object", "string",
    ];
    if complex(schema) || !valid.contains(&kind) || !valid.contains(&actual) {
        return Check::Unknown("类型无法核实");
    }
    match (kind, actual) {
        ("integer", "number") => Check::Ok,
        ("number", "integer") => Check::Unknown("数值可能不是整数"),
        _ if kind != actual => Check::Mismatch("参数类型变化"),
        _ => Check::Ok,
    }
}

fn inspect(step: Step, tools: &Catalogue) -> Vec<String> {
    let Some((parameters, output)) = tools.get(&step.tool) else {
        return vec!["无法核实 · 当前工具不可见".into()];
    };
    let mut issues = Vec::new();
    let mut add = |label: &str, result: Check| match result {
        Check::Ok => (),
        Check::Unknown(reason) => issues.push(format!("无法核实 · {label} · {reason}")),
        Check::Mismatch(reason) => issues.push(format!("不一致 · {label} · {reason}")),
    };
    // Omitting inputs altogether means that only consumed outputs were declared.
    if let Some(inputs) = step.inputs {
        if !complex(parameters) && parameters["type"] == "object" {
            for name in parameters["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !inputs
                    .keys()
                    .any(|field| field.split('.').next() == Some(name))
                {
                    add(name, Check::Mismatch("没有提供必填参数"));
                }
            }
        } else {
            add("输入", Check::Unknown("定义无法核实"));
        }
        for (path, kind) in inputs {
            add(&path, field(parameters, &path, Some(&kind)));
        }
    }
    for path in step.reads {
        let status = match output {
            Some(schema) => field(schema, &path, None),
            None => Check::Unknown("未声明输出结构"),
        };
        add(&path, status);
    }
    if issues.is_empty() {
        issues.push("已核对声明的字段 · 未运行工具".into());
    }
    issues
}

pub(super) fn report(path: &str, raw: &str, tools: &Catalogue) -> String {
    let mut results = Vec::new();
    for (line, text) in raw.lines().enumerate() {
        let Some(annotation) = text
            .trim()
            .strip_prefix("<!-- kiana-tool ")
            .and_then(|s| s.strip_suffix(" -->"))
        else {
            continue;
        };
        if results.len() == 100 {
            results.push("其余声明尚未检查。".into());
            break;
        }
        let notes = match serde_json::from_str::<Step>(annotation) {
            Ok(step)
                if !step.tool.trim().is_empty()
                    && (step.inputs.is_some() || !step.reads.is_empty()) =>
            {
                inspect(step, tools)
            }
            _ => vec!["无法核实 · 声明缺少工具或字段".into()],
        };
        results.push(printable(&format!(
            "{path}:{} · {annotation} · {}",
            line + 1,
            notes.join(" / ")
        )));
    }
    if results.is_empty() {
        return "没有显式标注的工具步骤。未执行或激活技能。".into();
    }
    results.join("\n")
}

#[cfg(test)]
mod tests;
