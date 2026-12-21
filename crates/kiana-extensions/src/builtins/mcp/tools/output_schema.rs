//! Conservative runtime checks for MCP structured output contracts.

use serde_json::Value;

#[derive(Clone)]
pub(super) enum StructuredOutputCheck {
    NotChecked(&'static str),
    Passed,
    Failed(Vec<String>),
}

impl StructuredOutputCheck {
    pub(super) fn failed(&self) -> bool {
        matches!(self, Self::Failed(_))
    }

    pub(super) fn model_note(&self) -> Option<String> {
        match self {
            Self::NotChecked("no outputSchema was declared") => None,
            Self::NotChecked(reason) => Some(format!(
                "Output schema check: not_checked ({reason}). Treat the remote result as unverified."
            )),
            Self::Passed => Some(
                "Output schema check: passed. This confirms the returned shape only, not that a remote side effect occurred.".into(),
            ),
            Self::Failed(errors) => Some(format!(
                "Output schema check failed. Remote side effect not confirmed. Do not repeat the write automatically. Review the returned object and report the mismatch. {}",
                errors.join("; ")
            )),
        }
    }

    pub(super) fn details(&self) -> Value {
        match self {
            Self::NotChecked(reason) => serde_json::json!({
                "status": "not_checked",
                "reason": reason,
            }),
            Self::Passed => serde_json::json!({"status": "passed"}),
            Self::Failed(errors) => serde_json::json!({
                "status": "failed",
                "remoteSideEffect": "unconfirmed",
                "errors": errors,
            }),
        }
    }
}

fn supported_type(value: &Value) -> bool {
    let is_type_name = |value: &Value| {
        value.as_str().is_some_and(|name| {
            matches!(
                name,
                "null" | "boolean" | "object" | "array" | "number" | "integer" | "string"
            )
        })
    };
    is_type_name(value)
        || value
            .as_array()
            .is_some_and(|types| !types.is_empty() && types.iter().all(is_type_name))
}

fn supported_output_schema(schema: &Value) -> bool {
    match schema {
        Value::Bool(_) => true,
        Value::Object(object) => object.iter().all(|(key, value)| match key.as_str() {
            "type" => supported_type(value),
            "properties" => value
                .as_object()
                .is_some_and(|properties| properties.values().all(supported_output_schema)),
            "required" => value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string)),
            "additionalProperties" | "items" => supported_output_schema(value),
            "enum" => value.as_array().is_some_and(|items| !items.is_empty()),
            "const" | "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" => {
                value.is_number()
            }
            "multipleOf" => value.as_f64().is_some_and(|value| value > 0.0),
            "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties"
            | "maxProperties" => value.as_u64().is_some(),
            "uniqueItems" => value.is_boolean(),
            "title" | "description" => value.is_string(),
            "default" => true,
            "examples" => value.is_array(),
            _ => false,
        }),
        _ => false,
    }
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub(super) fn check_structured_output(
    schema: Option<&Value>,
    value: Option<&Value>,
) -> StructuredOutputCheck {
    let Some(schema) = schema else {
        return StructuredOutputCheck::NotChecked("no outputSchema was declared");
    };
    let Some(value) = value else {
        return StructuredOutputCheck::NotChecked("structuredContent was not returned");
    };
    if !supported_output_schema(schema) {
        return StructuredOutputCheck::NotChecked(
            "outputSchema contains unsupported keywords or structure",
        );
    }
    if kiana_ai::utils::validation::check_json_schema(schema, value) {
        return StructuredOutputCheck::Passed;
    }
    let errors = kiana_ai::utils::validation::collect_json_schema_errors(schema, value);
    if errors.is_empty() {
        return StructuredOutputCheck::NotChecked(
            "validator could not produce a supported diagnostic",
        );
    }
    let messages = errors
        .iter()
        .map(|error| {
            let path = kiana_ai::utils::validation::format_validation_path(error);
            if error.keyword == "type" {
                let expected = error
                    .params
                    .get("type")
                    .map_or("declared type".to_owned(), Value::to_string);
                let actual = value
                    .pointer(&error.instance_path)
                    .map_or("missing", json_type);
                format!("{path}: expected {expected}, received {actual}")
            } else if error.keyword == "required" {
                format!("{path}: expected required field, received missing")
            } else {
                format!("{path}: {}", error.message)
            }
        })
        .collect();
    StructuredOutputCheck::Failed(messages)
}
