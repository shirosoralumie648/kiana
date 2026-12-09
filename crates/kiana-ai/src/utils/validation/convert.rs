//! TypeBox `Value.Convert` 的原地转换规则。

use serde_json::{Map, Value};

use super::check::check_json_schema;
use super::number_value;
use super::patterns::JsRegex;
use super::schema::get;

/// TypeBox 的 kind（隐藏的 `~kind` 字符串）。Rust 侧 schema 是 JSON，调用方用显式 `"~kind"`
/// 键标记“活 TypeBox 节点”（JSON 没有不可枚举属性）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConvertKind {
    Array,
    BigInt,
    Boolean,
    Cyclic,
    Enum,
    Integer,
    Intersect,
    Literal,
    Null,
    Number,
    Object,
    Record,
    Ref,
    String,
    TemplateLiteral,
    Tuple,
    Undefined,
    Union,
    Void,
    None,
}

fn kind_from_name(name: &str) -> ConvertKind {
    match name {
        "Array" => ConvertKind::Array,
        "BigInt" => ConvertKind::BigInt,
        "Boolean" => ConvertKind::Boolean,
        "Cyclic" => ConvertKind::Cyclic,
        "Enum" => ConvertKind::Enum,
        "Integer" => ConvertKind::Integer,
        "Intersect" => ConvertKind::Intersect,
        "Literal" => ConvertKind::Literal,
        "Null" => ConvertKind::Null,
        "Number" => ConvertKind::Number,
        "Object" => ConvertKind::Object,
        "Record" => ConvertKind::Record,
        "Ref" => ConvertKind::Ref,
        "String" => ConvertKind::String,
        "TemplateLiteral" => ConvertKind::TemplateLiteral,
        "Tuple" => ConvertKind::Tuple,
        "Undefined" => ConvertKind::Undefined,
        "Union" => ConvertKind::Union,
        "Void" => ConvertKind::Void,
        _ => ConvertKind::None,
    }
}

/// `schema` 的 TypeBox kind：`FromType` 按 `Type.Is*`（即自有 `~kind` 字符串）分派，普通 JSON
/// schema 没有任何 kind，`Value.Convert` 对它**整体空操作**（TS 里 `JSON.parse` 出来的 schema
/// 就是这样）。Rust 侧用显式 `"~kind"` 键表示活节点。
fn schema_convert_kind(schema: &Value) -> ConvertKind {
    match get(schema, "~kind") {
        Some(Value::String(name)) => kind_from_name(name),
        _ => ConvertKind::None,
    }
}

/// TypeBox 的 `FromType(context, schema, value)`（`context` 在 `validateToolArguments` 里是
/// 空对象，因此 `$ref` 不展开）。
fn convert_from_type(schema: &Value, value: Value) -> Value {
    match schema_convert_kind(schema) {
        ConvertKind::Literal => convert_literal(schema, value),
        ConvertKind::Enum => convert_enum(schema, value),
        ConvertKind::Union => convert_union(schema, value),
        ConvertKind::Intersect => convert_intersect(schema, value),
        ConvertKind::Object => convert_object_schema(schema, value),
        ConvertKind::Record => convert_record_schema(schema, value),
        ConvertKind::Array => convert_array(schema, value),
        ConvertKind::Tuple => convert_tuple(schema, value),
        ConvertKind::Number => try_number(value),
        ConvertKind::Integer => try_integer(value),
        ConvertKind::Boolean => try_boolean(value),
        ConvertKind::String => try_string(value),
        ConvertKind::Null => try_null(value),
        // `BigInt` 在 JSON 里没有表示；`Ref`/`Cyclic`/`Undefined`/`Void` 在
        // `validateToolArguments` 的 `Value.Convert(parameters, args)` 调用里都是空操作。
        _ => value,
    }
}

/// `FromLiteral`：`const` 等值时原样保留，否则按字面量类型尝试 `TryNumber/TryString/TryBoolean`。
fn convert_literal(schema: &Value, value: Value) -> Value {
    let Some(const_value) = get(schema, "const") else {
        return value;
    };
    if kiana_json::js_string::js_strict_equal(const_value, &value) {
        return value;
    }
    let converted = match const_value {
        Value::Number(_) => try_number(value.clone()),
        Value::String(_) => try_string(value.clone()),
        Value::Bool(_) => try_boolean(value.clone()),
        _ => return value,
    };
    if kiana_json::js_string::js_strict_equal(const_value, &converted) {
        converted
    } else {
        value
    }
}

/// `FromEnum`：`Evaluate(Enum)` 展开成字面量联合，再走 `FromUnion`。
fn convert_enum(schema: &Value, value: Value) -> Value {
    let Some(members) = get(schema, "enum").and_then(Value::as_array) else {
        return value;
    };
    let arms: Vec<Value> = members.iter().map(literal_arm).collect();
    let mut union_schema = Map::new();
    union_schema.insert("anyOf".to_string(), Value::Array(arms.clone()));
    convert_union_arms(&Value::Object(union_schema), &arms, value)
}

fn literal_arm(member: &Value) -> Value {
    let mut schema = Map::new();
    // `Evaluate(Enum)` 产出的是 `Type.Literal(...)` 活节点（自带 `~kind`）。
    schema.insert("~kind".to_string(), Value::String("Literal".to_string()));
    schema.insert(
        "type".to_string(),
        Value::String(js_typeof_name(member).to_string()),
    );
    schema.insert("const".to_string(), member.clone());
    Value::Object(schema)
}

fn js_typeof_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) | Value::Object(_) => "object",
    }
}

/// `FromUnion`：先看原值是否已匹配任一分支；否则逐个克隆并转换，取第一个通过**联合**
/// 校验的候选（与 TypeBox 1.3.27 的实现一致），都不行则原样返回。
fn convert_union(schema: &Value, value: Value) -> Value {
    let Some(arms) = get(schema, "anyOf").and_then(Value::as_array) else {
        return value;
    };
    convert_union_arms(schema, arms, value)
}

/// `convert_union` 的共用实现；`check_schema` 是用于 `Check` 的联合 schema（`Enum` 用
/// 合成的 `anyOf` 字面量联合）。
fn convert_union_arms(check_schema: &Value, arms: &[Value], value: Value) -> Value {
    if arms.iter().any(|arm| check_json_schema(arm, &value)) {
        return value;
    }
    let candidates: Vec<Value> = arms
        .iter()
        .map(|arm| convert_from_type(arm, value.clone()))
        .collect();
    for candidate in candidates {
        if check_json_schema(check_schema, &candidate) {
            return candidate;
        }
    }
    value
}

/// `FromIntersect`：TypeBox 先 `Instantiate`+`Evaluate` 再转换；Rust 侧按 `allOf` 顺序
/// 逐个子 schema 转换（对常见的不相交属性并集与原实现等价）。
fn convert_intersect(schema: &Value, mut value: Value) -> Value {
    if let Some(arms) = get(schema, "allOf").and_then(Value::as_array) {
        for arm in arms {
            value = convert_from_type(arm, value);
        }
    }
    value
}

/// `FromArray`：非数组先包成单元素数组（`TryArray`），再对每个元素递归转换。
fn convert_array(schema: &Value, value: Value) -> Value {
    let items_schema = get(schema, "items");
    let items = match value {
        Value::Array(items) => items,
        other => vec![other],
    };
    Value::Array(
        items
            .into_iter()
            .map(|item| match items_schema {
                Some(items_schema) => convert_from_type(items_schema, item),
                None => item,
            })
            .collect(),
    )
}

/// `FromTuple`：只转换下标小于 `items.len()` 的元素。
fn convert_tuple(schema: &Value, value: Value) -> Value {
    let Value::Array(mut items) = value else {
        return value;
    };
    if let Some(schemas) = get(schema, "items").and_then(Value::as_array) {
        for (item, item_schema) in items.iter_mut().zip(schemas) {
            *item = convert_from_type(item_schema, std::mem::take(item));
        }
    }
    Value::Array(items)
}

/// `properties` / `patternProperties` 的 `Guard.EntriesRegExp`：按插入顺序生成
/// `[new RegExp("^" + key + "$"), value]`（`properties` 的键不转义正则元字符；TypeBox 行为）。
fn property_entries<'a>(schema: &'a Value, keyword: &str) -> Vec<(Option<JsRegex>, &'a Value)> {
    get(schema, keyword)
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| (compile_key_matcher(key), value))
                .collect()
        })
        .unwrap_or_default()
}

fn matcher_matches(matcher: &Option<JsRegex>, key: &str) -> bool {
    matcher
        .as_ref()
        .is_some_and(|regex| regex.find(key).is_some())
}

/// `FromProperties`/`FromPatternProperties` 的赋值循环：`value[key] = FromType(schema, value[key])`
/// （对原对象的写入，因此根级调用也会保留）。
fn apply_entries(
    map: &mut Map<String, Value>,
    keys: &[String],
    entries: &[(Option<JsRegex>, &Value)],
) {
    for (matcher, property_schema) in entries {
        for key in keys {
            if !matcher_matches(matcher, key) {
                continue;
            }
            if let Some(current) = map.get_mut(key) {
                let taken = std::mem::take(current);
                *current = convert_from_type(property_schema, taken);
            }
        }
    }
}

/// `FromAdditionalProperties`：TypeBox 1.3.27 对**每个** entry 各跑一遍，把**不匹配该 entry**
/// 的键都按 `additionalProperties` 转换。多 entry 时，某个已声明的键可能在其他 entry 的循环里
/// 被再次转换（甚至被转成 additionalProperties 的类型）；逐字复刻，包括这个反直觉行为。
fn apply_additional_properties(
    map: &mut Map<String, Value>,
    keys: &[String],
    entries: &[(Option<JsRegex>, &Value)],
    schema: &Value,
) {
    let Some(additional) = get(schema, "additionalProperties") else {
        return;
    };
    if !additional.is_object() {
        return;
    }
    for (matcher, _) in entries {
        for key in keys {
            if matcher_matches(matcher, key) {
                continue;
            }
            if let Some(current) = map.get_mut(key) {
                let taken = std::mem::take(current);
                *current = convert_from_type(additional, taken);
            }
        }
    }
}

/// `FromObject`：`properties` 按 `^key$` 正则匹配（`EntriesRegExp`），随后无条件执行
/// `FromAdditionalProperties`。
fn convert_object_schema(schema: &Value, value: Value) -> Value {
    let Value::Object(mut map) = value else {
        return value;
    };
    let entries = property_entries(schema, "properties");
    let keys: Vec<String> = map.keys().cloned().collect();
    apply_entries(&mut map, &keys, &entries);
    apply_additional_properties(&mut map, &keys, &entries, schema);
    Value::Object(map)
}

/// `FromRecord`：`patternProperties` 的键本身就是正则；`additionalProperties` 的循环与
/// `FromObject` 相同（entry 来自 `patternProperties`）。
fn convert_record_schema(schema: &Value, value: Value) -> Value {
    let Value::Object(mut map) = value else {
        return value;
    };
    let entries = property_entries(schema, "patternProperties");
    let keys: Vec<String> = map.keys().cloned().collect();
    apply_entries(&mut map, &keys, &entries);
    apply_additional_properties(&mut map, &keys, &entries, schema);
    Value::Object(map)
}

/// TypeBox `EntriesRegExp`：`new RegExp("^" + key + "$")`
/// （**没有** `u` 标志；属性名里的正则元字符不转义）。
fn compile_key_matcher(source: &str) -> Option<JsRegex> {
    JsRegex::new(&format!("^{source}$")).ok()
}

/// `TryNumber`：`Number.isFinite(+value)` 优先，其次大小写不敏感的 `"true"/"false"`，
/// 最后是 `TryBigInt` 的 `123n`/`1.5`/`123` 三种字符串形态（仅在 `+value` 非有限时可达）。
fn try_number(value: Value) -> Value {
    match value {
        Value::Null => Value::from(0),
        Value::Bool(flag) => Value::from(if flag { 1 } else { 0 }),
        Value::Number(_) => value,
        Value::String(text) => {
            let parsed = kiana_json::js_num::parse_js_number(&text);
            if parsed.is_finite() {
                return number_value(parsed);
            }
            let lowercase = text.to_lowercase();
            if lowercase == "false" {
                return Value::from(0);
            }
            if lowercase == "true" {
                return Value::from(1);
            }
            if let Some(integer) = string_to_safe_integer(&text) {
                return number_value(integer);
            }
            Value::String(text)
        }
        other => other,
    }
}

/// `TryBigInt` 的字符串分支：`/^-?(0|[1-9]\d*)n$/`、`/^-?(0|[1-9]\d*)\.\d+$/`、
/// `/^-?(0|[1-9]\d*)$/`，超出 `Number.MAX_SAFE_INTEGER` 时失败。
fn string_to_safe_integer(text: &str) -> Option<f64> {
    if let Some(body) = text.strip_suffix('n')
        && is_integer_literal(body)
    {
        return safe_integer(body);
    }
    if let Some((integer, fraction)) = text.split_once('.')
        && !fraction.is_empty()
        && fraction.bytes().all(|byte| byte.is_ascii_digit())
        && is_integer_literal(integer)
    {
        return safe_integer(integer);
    }
    if is_integer_literal(text) {
        return safe_integer(text);
    }
    None
}

fn is_integer_literal(text: &str) -> bool {
    let body = text.strip_prefix('-').unwrap_or(text);
    if body == "0" {
        return true;
    }
    let mut bytes = body.bytes();
    matches!(bytes.next(), Some(b'1'..=b'9')) && bytes.all(|byte| byte.is_ascii_digit())
}

fn safe_integer(text: &str) -> Option<f64> {
    let (negative, digits) = match text.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, text),
    };
    if digits.len() > 16 {
        return None;
    }
    let magnitude: i64 = digits.parse().ok()?;
    const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;
    if magnitude > MAX_SAFE_INTEGER {
        return None;
    }
    Some(if negative {
        -(magnitude as f64)
    } else {
        magnitude as f64
    })
}

/// `TryNumber` + `Math.trunc`（`FromInteger`）；不可转换时原样返回。
fn try_integer(value: Value) -> Value {
    let number = match &value {
        Value::Number(_) => value.clone(),
        _ => try_number(value.clone()),
    };
    match number {
        Value::Number(numeric) => match numeric.as_f64() {
            Some(number) => number_value(number.trunc()),
            None => value,
        },
        _ => value,
    }
}

/// `TryBoolean`：`0/1` 数字、`null -> false`、大小写不敏感的 `"true"/"false"`，以及精确的
/// `"0"/"1"` 字符串。
fn try_boolean(value: Value) -> Value {
    match value {
        Value::Bool(_) => value,
        Value::Number(numeric) => {
            let number = numeric.as_f64();
            if number == Some(0.0) {
                Value::Bool(false)
            } else if number == Some(1.0) {
                Value::Bool(true)
            } else {
                Value::Number(numeric)
            }
        }
        Value::Null => Value::Bool(false),
        Value::String(text) => {
            let lowercase = text.to_lowercase();
            if lowercase == "false" {
                Value::Bool(false)
            } else if lowercase == "true" {
                Value::Bool(true)
            } else if text == "0" {
                Value::Bool(false)
            } else if text == "1" {
                Value::Bool(true)
            } else {
                Value::String(text)
            }
        }
        other => other,
    }
}

/// `TryString`：布尔/数字/null 转成 JS 的 `String(value)`。
fn try_string(value: Value) -> Value {
    match value {
        Value::Bool(flag) => Value::String(if flag {
            "true".to_string()
        } else {
            "false".to_string()
        }),
        Value::Number(numeric) => Value::String(kiana_json::js_num::format_js_number(
            numeric.as_f64().unwrap_or(f64::NAN),
        )),
        Value::Null => Value::String("null".to_string()),
        Value::String(_) => value,
        other => other,
    }
}

/// `TryNull`：`0`、`false`、`""`、`"0"`、`"null"`、`"undefined"` -> `null`。
fn try_null(value: Value) -> Value {
    match value {
        Value::Null => value,
        Value::Number(numeric) if numeric.as_f64() == Some(0.0) => Value::Null,
        Value::Bool(false) => Value::Null,
        Value::String(text) => {
            let lowercase = text.to_lowercase();
            if lowercase == "undefined" || lowercase == "null" || text.is_empty() || text == "0" {
                Value::Null
            } else {
                Value::String(text)
            }
        }
        other => other,
    }
}

/// `Value.Convert(schema, value)`（原地）。
///
/// TypeBox 的 `FromType` 按 `~kind` 分派；`~kind` 是**不可枚举**属性，`JSON.stringify` 会丢弃，
/// 所以 Rust 侧用显式 `"~kind"` 键表示活 TypeBox 节点。没有 `~kind` 的普通 JSON schema
/// （例如 MCP 服务器给的 `inputSchema`）与 TS 里 `JSON.parse` 得到的一样：整个转换是空操作。
///
/// TS 的调用点 `Value.Convert(tool.parameters, args)` **丢弃返回值**，只有原地写入会保留，
/// 因此这里只应用原地效果（见 `apply_root_convert`）：根级 Object/Record 的属性赋值与
/// Tuple 的元素赋值保留；根级 Array 的 `map` 结果被丢弃（只有元素内部的原地修改保留）；
/// 联合/枚举/字面量/原始类型的新值被丢弃。
pub fn value_convert(schema: &Value, value: &mut Value) {
    apply_root_convert(schema, value);
}

/// `Value.Convert` 根级调用的可观察效果（返回值被丢弃，只保留原地修改）。
fn apply_root_convert(schema: &Value, value: &mut Value) {
    match schema_convert_kind(schema) {
        // `FromObject`/`FromRecord`/`FromTuple` 直接写入传入的对象/数组，返回值就是同一个引用。
        ConvertKind::Object | ConvertKind::Record | ConvertKind::Tuple => {
            let current = std::mem::take(value);
            *value = convert_from_type(schema, current);
        }
        // `FromArray`：`TryArray(value).map(...)` 生成**新数组**（返回值被丢弃），元素赋值不保留；
        // 只有元素内部的原地修改保留。非数组被包成 `[value]` 后同理。
        ConvertKind::Array => {
            let Some(items_schema) = get(schema, "items") else {
                return;
            };
            match value {
                Value::Array(items) => {
                    for item in items {
                        apply_root_convert(items_schema, item);
                    }
                }
                other => apply_root_convert(items_schema, other),
            }
        }
        // `FromIntersect`：`FromType(Evaluate(...), value)`；按 `allOf` 顺序应用各分支的原地效果。
        ConvertKind::Intersect => {
            if let Some(arms) = get(schema, "allOf").and_then(Value::as_array) {
                for arm in arms {
                    apply_root_convert(arm, value);
                }
            }
        }
        // `Union` 只在克隆上转换候选；`Enum`/`Literal`/原始类型返回新值；`Ref` 在空 context 下
        // 不展开；`Cyclic`/`TemplateLiteral` 等同上。全部丢弃后无效果。
        _ => {}
    }
}
