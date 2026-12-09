//! 对象关键字的错误收集。

use serde_json::Value;

use super::ValidationError;
use super::check_objects::check_property_count;
use super::context::{Context, push_checked};
use super::errors::error_schema;
use super::patterns::{compile_pattern, properties_pattern, regex_test};
use super::references::RefFrame;
use super::schema::{get, has_property_key, object_entries, required_keys};

/// `ErrorRequired`。
pub(super) fn error_required(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
) -> bool {
    let Some(keys) = required_keys(schema) else {
        return true;
    };
    let missing: Vec<Value> = keys
        .iter()
        .filter(|key| !has_property_key(value, key))
        .map(|key| Value::String(key.clone()))
        .collect();
    if missing.is_empty() {
        return true;
    }
    context.add_error(ValidationError::new(
        "required",
        instance_path.to_string(),
        serde_json::json!({ "requiredProperties": missing }),
    ));
    false
}

/// `ErrorProperties`。
pub(super) fn error_properties(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(Value::Object(properties)) = get(schema, "properties") else {
        return true;
    };
    if !properties
        .values()
        .all(|schema| schema.is_object() || schema.is_boolean())
    {
        return true;
    }
    let mut result = true;
    for (key, property_schema) in properties {
        if !has_property_key(value, key) {
            continue;
        }
        let Some(property) = value.get(key) else {
            continue;
        };
        let next_instance_path = format!("{instance_path}/{key}");
        let ok = push_checked(context, |context| {
            error_schema(
                property_schema,
                &next_instance_path,
                property,
                context,
                frame,
            )
        });
        if ok {
            context.add_key(key);
        } else {
            result = false;
        }
    }
    result
}

/// `ErrorAdditionalProperties`。
pub(super) fn error_additional_properties(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(additional) = get(schema, "additionalProperties") else {
        return true;
    };
    if !(additional.is_object() || additional.is_boolean()) {
        return true;
    }
    let Some(object) = value.as_object() else {
        return true;
    };
    let regexp = properties_pattern(schema);
    let mut additional_properties: Vec<Value> = Vec::new();
    let mut result = true;
    for (key, property) in object {
        let next_instance_path = format!("{instance_path}/{key}");
        if regex_test(regexp.as_ref(), key) {
            continue;
        }
        let ok = push_checked(context, |context| {
            error_schema(additional, &next_instance_path, property, context, frame)
        });
        if ok {
            context.add_key(key);
        } else {
            additional_properties.push(Value::String(key.clone()));
            result = false;
        }
    }
    if result {
        return true;
    }
    context.add_error(ValidationError::new(
        "additionalProperties",
        instance_path.to_string(),
        serde_json::json!({ "additionalProperties": additional_properties }),
    ));
    false
}

/// `ErrorPatternProperties`。
pub(super) fn error_pattern_properties(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(Value::Object(patterns)) = get(schema, "patternProperties") else {
        return true;
    };
    if !patterns
        .values()
        .all(|schema| schema.is_object() || schema.is_boolean())
    {
        return true;
    }
    let Some(object) = value.as_object() else {
        return true;
    };
    let mut result = true;
    for (pattern, property_schema) in patterns {
        let regexp = compile_pattern(pattern);
        for (key, property) in object {
            if !regex_test(regexp.as_ref(), key) {
                continue;
            }
            let next_instance_path = format!("{instance_path}/{key}");
            let ok = push_checked(context, |context| {
                error_schema(
                    property_schema,
                    &next_instance_path,
                    property,
                    context,
                    frame,
                )
            });
            if ok {
                context.add_key(key);
            } else {
                result = false;
            }
        }
    }
    result
}

/// `ErrorPropertyNames`。
pub(super) fn error_property_names(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(property_names) = get(schema, "propertyNames") else {
        return true;
    };
    if !(property_names.is_object() || property_names.is_boolean()) {
        return true;
    }
    let Some(object) = value.as_object() else {
        return true;
    };
    let mut invalid: Vec<Value> = Vec::new();
    for key in object.keys() {
        let next_instance_path = format!("{instance_path}/{key}");
        if !error_schema(
            property_names,
            &next_instance_path,
            &Value::String(key.clone()),
            context,
            frame,
        ) {
            invalid.push(Value::String(key.clone()));
        }
    }
    if invalid.is_empty() {
        return true;
    }
    context.add_error(ValidationError::new(
        "propertyNames",
        instance_path.to_string(),
        serde_json::json!({ "propertyNames": invalid }),
    ));
    false
}

/// `ErrorMinProperties` / `ErrorMaxProperties`。
pub(super) fn error_property_count(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    keyword: &str,
    is_min: bool,
) -> bool {
    let Some(Value::Number(limit)) = get(schema, keyword) else {
        return true;
    };
    if !check_property_count(schema, value, keyword, is_min) {
        context.add_error(ValidationError::new(
            keyword,
            instance_path.to_string(),
            serde_json::json!({ "limit": limit.clone() }),
        ));
        return false;
    }
    true
}

/// `ErrorDependencies` / `ErrorDependentRequired` / `ErrorDependentSchemas`。
pub(super) fn error_dependencies(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(object) = value.as_object() else {
        return true;
    };
    if object.is_empty() {
        return true;
    }
    let mut result = true;
    if let Some(Value::Object(dependencies)) = get(schema, "dependencies") {
        for (key, dependency) in dependencies {
            if !has_property_key(value, key) {
                continue;
            }
            match dependency {
                Value::Array(keys) => {
                    // typebox 用 `schema.every(...)`：首个缺失的依赖就短路，因此每个条目
                    // **只**产生一条 `dependencies` 错误（`dependentRequired` 用 `EveryAll`，
                    // 每个缺失键各产生一条）。
                    let missing = keys.iter().any(|dependency_key| {
                        !dependency_key
                            .as_str()
                            .is_some_and(|key| has_property_key(value, key))
                    });
                    if missing {
                        context.add_error(ValidationError::new(
                            "dependencies",
                            instance_path.to_string(),
                            serde_json::json!({ "property": key, "dependencies": keys }),
                        ));
                        result = false;
                    }
                }
                other => {
                    let _next_schema_path = format!("{instance_path}/dependencies/{key}");
                    if !error_schema(other, instance_path, value, context, frame) {
                        result = false;
                    }
                }
            }
        }
    }
    if let Some(Value::Object(dependent)) = get(schema, "dependentRequired") {
        for (key, keys) in dependent {
            if !has_property_key(value, key) {
                continue;
            }
            let Some(keys) = keys.as_array() else {
                continue;
            };
            for dependency in keys {
                let present = dependency
                    .as_str()
                    .is_some_and(|dependency| has_property_key(value, dependency));
                if !present {
                    context.add_error(ValidationError::new(
                        "dependentRequired",
                        instance_path.to_string(),
                        serde_json::json!({ "property": key, "dependencies": keys }),
                    ));
                    result = false;
                }
            }
        }
    }
    if let Some(Value::Object(dependent)) = get(schema, "dependentSchemas") {
        for (key, nested) in dependent {
            if !has_property_key(value, key) {
                continue;
            }
            let _next_schema_path = format!("{instance_path}/dependentSchemas/{key}");
            if !error_schema(nested, instance_path, value, context, frame) {
                result = false;
            }
        }
    }
    result
}

/// `ErrorUnevaluatedProperties`：对**对象和数组**（数组用下标字符串作为键）检查未求值的成员。
pub(super) fn error_unevaluated_properties(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(unevaluated) = get(schema, "unevaluatedProperties") else {
        return true;
    };
    if !(unevaluated.is_object() || unevaluated.is_boolean()) {
        return true;
    }
    let mut unevaluated_properties: Vec<Value> = Vec::new();
    for (key, property) in object_entries(value) {
        if context.keys().contains(&key) {
            continue;
        }
        // 子 schema 的错误落在一个丢弃的上下文里，只把“已求值”记到外层。
        let mut local = Context::new();
        if error_schema(unevaluated, instance_path, property, &mut local, frame) {
            context.add_key(&key);
        } else {
            unevaluated_properties.push(Value::String(key));
        }
    }
    if unevaluated_properties.is_empty() {
        return true;
    }
    context.add_error(ValidationError::new(
        "unevaluatedProperties",
        instance_path.to_string(),
        serde_json::json!({ "unevaluatedProperties": unevaluated_properties }),
    ));
    false
}
