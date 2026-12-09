//! 对象关键字的布尔校验。

use serde_json::{Map, Value};

use super::check::check_schema;
use super::context::{Context, push_checked};
use super::patterns::{compile_pattern, properties_pattern, regex_test};
use super::references::RefFrame;
use super::schema::{get, has_property_key, object_entries, required_keys};

/// `CheckRequired`。
pub(super) fn check_required(schema: &Value, value: &Value) -> bool {
    required_keys(schema).is_none_or(|keys| keys.iter().all(|key| has_property_key(value, key)))
}

/// `CheckProperties`。
pub(super) fn check_properties(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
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
    properties.iter().all(|(key, property_schema)| {
        // `InexactOptionalCheck`（`value[key] === undefined`）在 JSON 里恒为 false，
        // 因此 `IsExactOptional` 的两个分支都等价于 `isProperty`。
        if !has_property_key(value, key) {
            return true;
        }
        let ok = value.get(key).is_some_and(|property| {
            push_checked(context, |context| {
                check_schema(property_schema, property, frame, context)
            })
        });
        if ok {
            context.add_key(key);
        }
        ok
    })
}

/// `CheckAdditionalProperties`：`properties`/`patternProperties` 之外的键要过
/// `additionalProperties`。
pub(super) fn check_additional_properties(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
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
    object.iter().all(|(key, property)| {
        if regex_test(regexp.as_ref(), key) {
            return true;
        }
        let ok = push_checked(context, |context| {
            check_schema(additional, property, frame, context)
        });
        if ok {
            context.add_key(key);
        }
        ok
    })
}

/// `CheckPatternProperties`。
pub(super) fn check_pattern_properties(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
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
    for (pattern, property_schema) in patterns {
        let regexp = compile_pattern(pattern);
        for (key, property) in object {
            if !regex_test(regexp.as_ref(), key) {
                continue;
            }
            let ok = push_checked(context, |context| {
                check_schema(property_schema, property, frame, context)
            });
            if !ok {
                return false;
            }
            context.add_key(key);
        }
    }
    true
}

/// `CheckPropertyNames`。
pub(super) fn check_property_names(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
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
    object
        .keys()
        .all(|key| check_schema(property_names, &Value::String(key.clone()), frame, context))
}

/// `CheckMinProperties` / `CheckMaxProperties`。
pub(super) fn check_property_count(
    schema: &Value,
    value: &Value,
    keyword: &str,
    is_min: bool,
) -> bool {
    let Some(Value::Number(limit)) = get(schema, keyword) else {
        return true;
    };
    let Some(limit) = limit.as_f64() else {
        return true;
    };
    let count = value.as_object().map_or(0, Map::len) as f64;
    if is_min {
        count >= limit
    } else {
        count <= limit
    }
}

/// `CheckDependencies` / `CheckDependentRequired` / `CheckDependentSchemas`。
pub(super) fn check_dependencies(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    let Some(object) = value.as_object() else {
        return true;
    };
    if object.is_empty() {
        return true;
    }
    if let Some(Value::Object(dependencies)) = get(schema, "dependencies") {
        for (key, dependency) in dependencies {
            if !has_property_key(value, key) {
                continue;
            }
            let ok = match dependency {
                Value::Array(keys) => keys
                    .iter()
                    .all(|key| key.as_str().is_some_and(|key| has_property_key(value, key))),
                other => check_schema(other, value, frame, context),
            };
            if !ok {
                return false;
            }
        }
    }
    if let Some(Value::Object(dependent)) = get(schema, "dependentRequired") {
        for (key, keys) in dependent {
            if !has_property_key(value, key) {
                continue;
            }
            let ok = keys.as_array().is_none_or(|keys| {
                keys.iter()
                    .all(|key| key.as_str().is_some_and(|key| has_property_key(value, key)))
            });
            if !ok {
                return false;
            }
        }
    }
    if let Some(Value::Object(dependent)) = get(schema, "dependentSchemas") {
        for (key, nested) in dependent {
            if !has_property_key(value, key) {
                continue;
            }
            if !check_schema(nested, value, frame, context) {
                return false;
            }
        }
    }
    true
}

/// `CheckUnevaluatedProperties`：对**对象和数组**（数组用下标字符串作为键）检查未求值的成员。
pub(super) fn check_unevaluated_properties(
    schema: &Value,
    value: &Value,
    frame: &RefFrame<'_>,
    context: &mut Context,
) -> bool {
    let Some(unevaluated) = get(schema, "unevaluatedProperties") else {
        return true;
    };
    if !(unevaluated.is_object() || unevaluated.is_boolean()) {
        return true;
    }
    let entries = object_entries(value);
    for (key, property) in entries {
        if context.keys().contains(&key) {
            continue;
        }
        if !check_schema(unevaluated, property, frame, context) {
            return false;
        }
        context.add_key(&key);
    }
    true
}
