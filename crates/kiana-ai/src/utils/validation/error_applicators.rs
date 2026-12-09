//! 组合、条件和引用关键字的错误收集。

use serde_json::Value;

use super::ValidationError;
use super::check::check_schema;
use super::context::Context;
use super::errors::error_schema;
use super::references::{RefFrame, resolve_ref, value_address};
use super::schema::get;

/// 把 `context` 里已有的错误并入 `into`（`failedContext.GetErrors().forEach(...)`）。
fn merge_errors(into: &mut Context, from: &Context) {
    for error in &from.errors {
        into.add_error(error.clone());
    }
}

/// `ErrorIf`：`then`/`else` 的失败消息落在**各自的**上下文中，`if` 关键字只报
/// `{failingKeyword}`。
pub(super) fn error_if(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(if_schema) = get(schema, "if") else {
        return true;
    };
    if !(if_schema.is_object() || if_schema.is_boolean()) {
        return true;
    }
    let mut local = Context::new();
    let result = if error_schema(if_schema, instance_path, value, &mut local, frame) {
        let then_schema = get(schema, "then").cloned().unwrap_or(Value::Bool(true));
        let ok = error_schema(&then_schema, instance_path, value, &mut local, frame);
        if !ok {
            context.add_error(ValidationError::new(
                "if",
                instance_path.to_string(),
                serde_json::json!({ "failingKeyword": "then" }),
            ));
        }
        ok
    } else {
        // `else` 分支的错误直接进外层上下文（与 typebox 一致）。
        let else_schema = get(schema, "else").cloned().unwrap_or(Value::Bool(true));
        let ok = error_schema(&else_schema, instance_path, value, context, frame);
        if !ok {
            context.add_error(ValidationError::new(
                "if",
                instance_path.to_string(),
                serde_json::json!({ "failingKeyword": "else" }),
            ));
        }
        ok
    };
    if result {
        context.merge(&local);
    }
    result
}

/// `ErrorNot`：与 `CheckNot` 一致 —— 子 schema 在**新**上下文里校验，子 schema 失败时合并
/// 其栈顶的键/索引；子 schema 通过则报 `not` 错误。
pub(super) fn error_not(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(not_schema) = get(schema, "not") else {
        return true;
    };
    if !(not_schema.is_object() || not_schema.is_boolean()) {
        return true;
    }
    let mut next = Context::new();
    let failed = !check_schema(not_schema, value, frame, &mut next);
    if failed {
        context.merge(&next);
        return true;
    }
    context.add_error(ValidationError::new(
        "not",
        instance_path.to_string(),
        serde_json::json!({}),
    ));
    false
}

/// `ErrorAllOf`：失败时不产生 `allOf` 自身的错误，只把失败分支的错误并进外层。
pub(super) fn error_all_of(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(Value::Array(schemas)) = get(schema, "allOf") else {
        return true;
    };
    if !schemas.iter().all(|s| s.is_object() || s.is_boolean()) {
        return true;
    }
    let mut failed: Vec<Context> = Vec::new();
    let mut results: Vec<Context> = Vec::new();
    for (index, nested) in schemas.iter().enumerate() {
        let mut local = Context::new();
        // typebox 只把下标拼进 **schemaPath**；`instancePath` 保持调用方传入的值。
        let _schema_path = format!("{instance_path}/allOf/{index}");
        if error_schema(nested, instance_path, value, &mut local, frame) {
            results.push(local);
        } else {
            failed.push(local);
        }
    }
    if results.len() == schemas.len() {
        for result in &results {
            context.merge(result);
        }
        return true;
    }
    for failure in failed {
        merge_errors(context, &failure);
    }
    false
}

/// `ErrorAnyOf`。
pub(super) fn error_any_of(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(Value::Array(schemas)) = get(schema, "anyOf") else {
        return true;
    };
    if !schemas.iter().all(|s| s.is_object() || s.is_boolean()) {
        return true;
    }
    let mut failed: Vec<Context> = Vec::new();
    let mut results: Vec<Context> = Vec::new();
    for (index, nested) in schemas.iter().enumerate() {
        let mut local = Context::new();
        let _schema_path = format!("{instance_path}/anyOf/{index}");
        if error_schema(nested, instance_path, value, &mut local, frame) {
            results.push(local);
        } else {
            failed.push(local);
        }
    }
    if !results.is_empty() {
        for result in &results {
            context.merge(result);
        }
        return true;
    }
    for failure in failed {
        merge_errors(context, &failure);
    }
    context.add_error(ValidationError::new(
        "anyOf",
        instance_path.to_string(),
        serde_json::json!({}),
    ));
    false
}

/// `ErrorOneOf`。
pub(super) fn error_one_of(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(Value::Array(schemas)) = get(schema, "oneOf") else {
        return true;
    };
    if !schemas.iter().all(|s| s.is_object() || s.is_boolean()) {
        return true;
    }
    let mut failed: Vec<Context> = Vec::new();
    let mut results: Vec<Context> = Vec::new();
    let mut passing_schemas: Vec<Value> = Vec::new();
    for (index, nested) in schemas.iter().enumerate() {
        let mut local = Context::new();
        let _schema_path = format!("{instance_path}/oneOf/{index}");
        if error_schema(nested, instance_path, value, &mut local, frame) {
            passing_schemas.push(Value::from(index));
            results.push(local);
        } else {
            failed.push(local);
        }
    }
    if results.len() == 1 {
        for result in &results {
            context.merge(result);
        }
        return true;
    }
    if passing_schemas.is_empty() {
        for failure in failed {
            merge_errors(context, &failure);
        }
    }
    context.add_error(ValidationError::new(
        "oneOf",
        instance_path.to_string(),
        serde_json::json!({ "passingSchemas": passing_schemas }),
    ));
    false
}

/// `ErrorRef`。
pub(super) fn error_ref(
    schema: &Value,
    instance_path: &str,
    value: &Value,
    context: &mut Context,
    frame: &RefFrame<'_>,
) -> bool {
    let Some(Value::String(reference)) = get(schema, "$ref") else {
        return true;
    };
    let Some(target) = resolve_ref(frame.root, reference) else {
        // 解析失败时 typebox 用 `false`，即一条 `boolean`/`schema is false` 错误。
        context.add_error(ValidationError::new(
            "boolean",
            instance_path.to_string(),
            serde_json::json!({}),
        ));
        return false;
    };
    if !(target.is_object() || target.is_boolean()) {
        // `Schema.IsSchema(target)` 为假：视为校验失败，但不产生错误。
        return false;
    }
    if frame
        .refs
        .iter()
        .any(|(seen, address)| seen == reference && *address == value_address(value))
    {
        return true;
    }
    let mut refs = frame.refs.to_vec();
    refs.push((reference.clone(), value_address(value)));
    let nested = RefFrame {
        root: frame.root,
        refs: &refs,
    };
    let mut local = Context::new();
    // `ErrorRef` 用 `schemaPath = '#'`，但错误本身按 `instancePath` 记录。
    let result = error_schema(&target, instance_path, value, &mut local, &nested);
    if result {
        context.merge(&local);
    } else {
        merge_errors(context, &local);
    }
    result
}
