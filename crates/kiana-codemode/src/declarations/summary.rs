use indexmap::IndexSet;
use serde_json::{Map, Value};

use super::{
    MAX_REF_EXPANSIONS, RenderBudget, SchemaContext, js_length, render_documented_type,
    render_schema, resolve_ref, to_type, tool_property,
};

const TRUNCATED: &str = " /* ...truncated */ }";
const MAX_FIELD_TYPE_CHARS: usize = 96;
const MIN_SUMMARY_SCAN_FIELDS: usize = 4_096;

pub(super) fn render_declaration_type(schema: &Value, max_chars: usize) -> String {
    render_documented_type(schema, Some(max_chars))
        .or_else(|| render_schema(schema, Some(max_chars), false, false).0)
        .or_else(|| summarize_object(schema, max_chars))
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Include top-level constraints from local references and allOf. Fields taken from anyOf or
/// oneOf branches cannot be marked required for the whole input.
fn object_sections(root: &Value) -> Vec<&Map<String, Value>> {
    let mut sections = Vec::new();
    let mut pending = vec![root];
    let mut visited = IndexSet::new();
    while let Some(schema) = pending.pop() {
        if visited.len() >= MAX_REF_EXPANSIONS {
            break;
        }
        if !visited.insert(std::ptr::from_ref(schema)) {
            continue;
        }
        let Some(section) = schema.as_object() else {
            continue;
        };
        if let Some(parts) = section.get("allOf").and_then(Value::as_array) {
            let remaining = MAX_REF_EXPANSIONS.saturating_sub(pending.len());
            pending.extend(parts.iter().take(remaining).rev());
        }
        if let Some(reference) = section.get("$ref").and_then(Value::as_str)
            && let Some(target) = resolve_ref(reference, root)
        {
            pending.push(target);
        }
        if section.get("type").is_none_or(|kind| kind == "object") {
            sections.push(section);
        }
    }
    sections
}

fn summarize_object(schema: &Value, max_chars: usize) -> Option<String> {
    let mut remaining = max_chars.checked_sub(1 + TRUNCATED.len())?;
    let sections = object_sections(schema);
    let properties: Vec<_> = sections
        .iter()
        .filter_map(|section| section.get("properties").and_then(Value::as_object))
        .collect();
    // A short declaration may still describe a wide schema. Scan a wider window before choosing
    // optional fields so documented defaults near the end can outrank earlier plain fields.
    let scan_limit = max_chars.saturating_mul(4).max(MIN_SUMMARY_SCAN_FIELDS);
    let required: IndexSet<_> = sections
        .iter()
        .filter_map(|section| section.get("required").and_then(Value::as_array))
        .flatten()
        .take(scan_limit)
        .filter_map(Value::as_str)
        .collect();

    let mut output = String::from("{");
    let mut included = IndexSet::new();
    let mut context = SchemaContext {
        root: schema,
        resolving: Vec::new(),
        expansions: 0,
        descriptions: false,
        tags: false,
        rendered_tags: false,
        depth: 0,
        budget: RenderBudget::new(Some(max_chars)),
    };
    let mut add = |name, property, optional| {
        if included.contains(name) {
            return;
        }
        if let Some(member) = field(name, property, optional, remaining, &mut context) {
            remaining -= js_length(&member);
            output.push_str(&member);
            included.insert(name);
        }
    };
    for name in &required {
        let property = properties
            .iter()
            .find_map(|properties| properties.get(*name));
        add(*name, property, false);
    }
    for prefer_examples in [true, false] {
        for (name, property) in properties
            .iter()
            .flat_map(|map| map.iter())
            .take(scan_limit)
        {
            let has_example = ["default", "examples", "example"]
                .iter()
                .any(|key| property.get(key).is_some());
            if has_example == prefer_examples
                && property.get("deprecated") != Some(&Value::Bool(true))
                && !required.contains(name.as_str())
            {
                add(name.as_str(), Some(property), true);
            }
        }
    }
    if output.len() == 1 {
        return None;
    }
    output.push_str(TRUNCATED);
    Some(output)
}

fn field(
    name: &str,
    property: Option<&Value>,
    optional: bool,
    remaining: usize,
    context: &mut SchemaContext<'_>,
) -> Option<String> {
    if name.len() > remaining.saturating_mul(4) {
        return None;
    }
    let key = tool_property(name);
    let optional = if optional { "?" } else { "" };
    let type_limit = remaining
        .checked_sub(js_length(&key) + optional.len() + 4)?
        .min(MAX_FIELD_TYPE_CHARS);
    let simple = match property
        .and_then(|schema| schema.get("type"))
        .and_then(Value::as_str)
    {
        Some("string") => "string",
        Some("number" | "integer") => "number",
        Some("boolean") => "boolean",
        Some("null") => "null",
        Some("array") => "unknown[]",
        _ => "unknown",
    };
    let precise = property
        .and_then(|schema| to_type(schema, context).ok())
        .filter(|typed| js_length(typed) <= type_limit);
    let typed = precise.as_deref().unwrap_or(simple);
    (js_length(typed) <= type_limit).then(|| format!(" {key}{optional}: {typed};"))
}
