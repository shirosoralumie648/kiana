//! `utils/validation.ts`——工具参数校验与强制转换。
//!
//! TS: `packages/ai/src/utils/validation.ts`。
//!
//! TS 侧依赖 TypeBox：`Compile(schema)` 编译校验器、`Value.Convert` 做类型强制转换、
//! `Object.getOwnPropertySymbols(...)` 判断 schema 是否带 `Symbol.for("TypeBox.Kind")`。
//! Rust 侧**不引入 typebox**（它是 JS 包），因此：
//!
//! - [`check_json_schema`] / [`collect_json_schema_errors`] 逐字复刻 TypeBox 1.3.27 的
//!   `CheckSchema` / `ErrorSchema`（关键字顺序、`keyword`、`instancePath`、`params` 与
//!   `en_US` 本地化消息全部对齐），包括 `maxErrors = 8` 的容量上限与 `anyOf`/`oneOf`/`allOf`
//!   各自独立的错误上下文；
//! - [`value_convert`] 复刻 `Value.Convert` 的 `FromType`（Number/Integer/Boolean/String/
//!   Null/Array/Tuple/Object/Record/Union/Literal/Enum/Intersect 及其 `Try*` 规则）。TypeBox
//!   的 `~kind` 用 `Object.defineProperty`（`enumerable: false`）挂载，`JSON.stringify` 会丢弃；
//!   Rust 侧用**显式 `"~kind"` 键**表示“活 TypeBox 节点”（与 `kiana-chord::schema` 的
//!   `mark_live_schema` 约定一致），**没有 `~kind` 的节点是普通 JSON schema，`Value.Convert`
//!   对它是空操作**（与 TS 里 `JSON.parse` 得到的 schema 行为相同，如 MCP 的 `inputSchema`）；
//! - TS 的 `Object.getOwnPropertySymbols(...)` 永远看不到字符串 `~kind`，所以 `Value.Convert`
//!   之后**总是**再走 [`coerce_with_json_schema`]；Rust 侧两步都做，顺序与 TS 相同；
//! - `Value.Convert` 的**返回值被 TS 丢弃**（`Value.Convert(tool.parameters, args)` 不接收
//!   结果），只有原地修改会保留：[`value_convert`] 只应用原地写入（Object/Record 的属性赋值、
//!   Tuple 的元素赋值、Intersect 各分支的原地效果、Array 元素内部的原地效果），根节点/数组
//!   `map`/联合候选产生的新值一律丢弃，与 TS 相同。
//!
//! 与 TS 的已知差异（均写在各函数文档里）：
//! - 活 schema 的 `~kind` 需要调用方用显式键标记（JSON 没有不可枚举属性）。未标记的 TypeBox
//!   构造物在 Rust 侧按普通 schema 处理，`Value.Convert` 为空操作（TS 里它们是活的）；
//! - 手写的 `~kind` 子 schema 与 TypeBox 构造的活节点字节相同，无法区分（同 kiana-chord）；
//! - `key in value` 的**原型链**语义：JS 里 `"toString" in {}` 为真，Rust 只认自有键；
//! - 正则（`pattern`/`patternProperties`/`format` 之外的内置正则）用 `regress`（ECMAScript
//!   引擎）复刻 JS `RegExp`；非法 `pattern` 在 TS 里 `Compile` 时抛 `SyntaxError`，这里在
//!   `Value.Convert` 之后、`Check` 之前返回同文本的 `Request` 错误；
//! - `idn-hostname` / `iri` / `iri-reference` 的 Bidi 规则与 WHATWG URL 解析无法逐字复刻，
//!   见 `format_test`。
//!
//! 错误文本（模型可见，必须逐字）：
//!
//! ```text
//! Validation failed for tool "<name>":
//!   - <path>: <message>
//!   - ...
//!
//! Received arguments:
//! <JSON.stringify(arguments, null, 2)>
//! ```
//!
//! # 在系统中的位置
//!
//! 本模块由 `utils/mod.rs` 声明，并经 `index.rs` 的 `pub use crate::utils::validation::*`
//! 再导出。仓库内的直接调用方：
//!
//! - `kiana-agent-core` 的 agent loop：对象参数走 [`validate_tool_arguments`]；非对象参数
//!   在本地按 `normalize_optional_nulls` → [`value_convert`] → [`coerce_with_json_schema`]
//!   → [`check_json_schema`] 的顺序组合，先后顺序与本模块相同；
//! - `kiana-durable` 的工具 harness：参数走 [`validate_tool_arguments`]，工具返回的
//!   `structuredOutput` 用 [`check_json_schema`] / [`collect_json_schema_errors`] 校验；
//! - `kiana-extensions` 的虚拟模块：直接调用 [`validate_tool_arguments`]，把错误文本抛给
//!   JS 调用方；
//! - 其他只需要“判定”或“错误目录”的调用方直接用 [`check_json_schema`] /
//!   [`collect_json_schema_errors`]。
//!
//! # 一次典型调用
//!
//! 1. [`validate_tool_call`] 按 `tool_call.name` 线性查找 [`Tool`]，找不到直接返回
//!    `Request` 错误；
//! 2. [`validate_tool_arguments`] 把参数复制成独立的 [`JsonValue`]（对应 TS 的
//!    `structuredClone`），后续原地修改不会写回 `tool_call`；
//! 3. `normalize_optional_nulls` 删除“可选且显式 null”的字段；
//! 4. `value_convert` 应用 TypeBox `Value.Convert` 的原地效果；
//! 5. `validate_schema_patterns` 预检非法正则（对应 TS `Compile` 的 `SyntaxError`）；
//! 6. `coerce_with_json_schema` 做普通 JSON Schema 的强制转换；
//! 7. `check_json_schema` 判定；失败时用 `collect_json_schema_errors` 生成有序错误列表；
//! 8. 成功返回强制转换后的参数，失败返回文件开头模板的错误文本。
//!
//! # 阅读顺序
//!
//! 关心“判定”的读者：`check_schema`（关键字顺序与对象/数组分组）→ 各 `check_*` 辅助函数
//! → `resolve_ref`。关心“错误文本”的读者：`error_schema` → `localized_message` →
//! `format_validation_path`。关心“转换”的读者：`coerce_with_json_schema`（普通 schema）与
//! `value_convert`（活 TypeBox schema）；两者互不依赖，可以分开读。
//!
//! # 注意事项
//!
//! - 判定引擎与错误引擎是两套独立实现（对应 TS 的 `CheckSchema` 与 `ErrorSchema`）。修改
//!   某个关键字的顺序或边界时必须同步另一套，否则 [`check_json_schema`] 的结论与
//!   `Validation failed ...` 列表会互相矛盾。`tests/validation.rs` 的黄金 fixture
//!   （`tests/fixtures/utils/validation.json`）锁定了 95 个 schema 用例和 117 条错误。
//! - 错误列表最多 [`MAX_ERRORS`] 条；到达上限后更深层的子 schema 不再展开，因此模型看到
//!   的列表可能不完整（这是 TypeBox 的既有行为）。
//! - `pattern` / `patternProperties` 的非法正则在 TS 里是 `Compile` 期异常；本模块把它
//!   推迟到 [`validate_tool_arguments`] 的第 5 步，直接调用 [`check_json_schema`] 的入口
//!   则静默判为不匹配。

use serde_json::Value;

use crate::error::{AiError, AiErrorKind};
use crate::types::{JsonValue, Tool, ToolCall};

use patterns::validate_schema_patterns;

mod check;
mod check_arrays;
mod check_objects;
mod coercion;
mod context;
mod convert;
mod error_applicators;
mod error_arrays;
mod error_objects;
mod errors;
mod formats;
mod graphemes;
mod hostnames;
mod js_regex;
mod patterns;
mod primitives;
mod references;
mod schema;
mod unicode_properties;

pub use check::check_json_schema;
pub use coercion::{coerce_with_json_schema, normalize_optional_nulls};
pub use convert::value_convert;
pub use errors::{collect_json_schema_errors, collect_json_schema_errors_with_root};
pub(crate) use primitives::{coerce_primitive_by_type, number_value};
pub(crate) use schema::{get_schema_types, is_object_not_array, matches_json_type};

/// TypeBox `Settings.maxErrors` 的默认值。
///
/// 只限制 [`collect_json_schema_errors`] 返回的条数：`Context` 达到上限后丢弃后续错误，
/// [`check_json_schema`] 的判定不受影响（判定引擎不记录错误）。
pub const MAX_ERRORS: usize = 8;

/// 一条校验错误（`TLocalizedValidationError`）。
///
/// `keyword` 与 `params` 决定 `message`；`instance_path` 仅参与错误路径的格式化
/// （`format_validation_path`），不影响 `message`。`params` 的形状随关键字变化
/// （例如 `type` 是 `{"type": ...}`、`required` 是 `{"requiredProperties": [...]}`）。
/// 这三个字段保持 TypeBox 的原始形状，`tests/validation.rs` 会与 TS 参照实现逐字段比对，
/// 因此不要为了“更好读”改写 `params` 的键名。
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationError {
    /// 关键字名（`type`、`required`、`anyOf`…）。
    pub keyword: String,
    /// 原始 JSON Pointer（**不**做 `~`/`/` 转义，与 typebox 一致）。
    pub instance_path: String,
    /// `en_US` 本地化后的消息。
    pub message: String,
    /// 关键字参数。
    pub params: JsonValue,
}

impl ValidationError {
    fn new(keyword: &str, instance_path: String, params: JsonValue) -> Self {
        let message = localized_message(keyword, &params);
        ValidationError {
            keyword: keyword.to_string(),
            instance_path,
            message,
            params,
        }
    }
}

/// `en_US` 本地化（`typebox/build/system/locale/en_US.mjs`）。
///
/// 文案是模型可见契约：`tests/validation.rs` 的黄金 fixture 逐字比对。未列出的关键字退回
/// `an unknown validation error occurred`；`type` 的 `params` 形状不对时也退回同一句。
/// 不要为了“更友好”改写这些字符串。
fn localized_message(keyword: &str, params: &Value) -> String {
    let text = |key: &str| -> String {
        params
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let number = |key: &str| -> String {
        match params.get(key) {
            Some(Value::Number(value)) => {
                kiana_json::js_num::format_js_number(value.as_f64().unwrap_or(f64::NAN))
            }
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        }
    };
    let list = |key: &str| -> String {
        match params.get(key) {
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| match item {
                    Value::String(text) => text.clone(),
                    other => kiana_json::js_string::js_string(Some(other)),
                })
                .collect::<Vec<_>>()
                .join(", "),
            _ => String::new(),
        }
    };
    match keyword {
        "additionalProperties" => "must not have additional properties".to_string(),
        "anyOf" => "must match a schema in anyOf".to_string(),
        "boolean" => "the schema rejects every value".to_string(),
        "const" => "must be equal to constant".to_string(),
        "contains" => "must contain at least 1 valid item".to_string(),
        "dependencies" | "dependentRequired" => format!(
            "must have properties {} when property {} is present",
            list("dependencies"),
            text("property")
        ),
        "enum" => "must be equal to one of the allowed values".to_string(),
        "exclusiveMaximum" | "exclusiveMinimum" | "maximum" | "minimum" => {
            format!("must be {} {}", text("comparison"), number("limit"))
        }
        "format" => format!("must match format \"{}\"", text("format")),
        "if" => format!("must match \"{}\" schema", text("failingKeyword")),
        "maxItems" => format!("must not have more than {} items", number("limit")),
        "maxLength" => format!("must not have more than {} characters", number("limit")),
        "maxProperties" => format!("must not have more than {} properties", number("limit")),
        "minItems" => format!("must not have fewer than {} items", number("limit")),
        "minLength" => format!("must not have fewer than {} characters", number("limit")),
        "minProperties" => format!("must not have fewer than {} properties", number("limit")),
        "multipleOf" => format!("must be multiple of {}", number("multipleOf")),
        "not" => "must not be valid".to_string(),
        "oneOf" => "must match exactly one schema in oneOf".to_string(),
        "pattern" => format!("must match pattern \"{}\"", text("pattern")),
        "propertyNames" => format!("property names {} are invalid", list("propertyNames")),
        "required" => format!(
            "must have required properties {}",
            list("requiredProperties")
        ),
        "type" => match params.get("type") {
            Some(Value::String(name)) => format!("must be {name}"),
            Some(Value::Array(names)) => format!(
                "must be either {}",
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" or ")
            ),
            _ => "an unknown validation error occurred".to_string(),
        },
        "unevaluatedItems" => "must not have unevaluated items".to_string(),
        "unevaluatedProperties" => "must not have unevaluated properties".to_string(),
        "uniqueItems" => "must not have duplicate items".to_string(),
        _ => "an unknown validation error occurred".to_string(),
    }
}

/// `formatValidationPath(error)`：`required` 带上首个缺失属性名，其余按 `a.b.0` 形式。
///
/// 返回的是给模型看的路径：去掉开头的 `/`，其余 `/` 换成 `.`；因此键名里的 `.` 或 `/`
/// 会与层级分隔符混淆（与 TS 的 `replace` 行为相同，不做转义）。空路径时：非 `required`
/// 错误返回 `root`；`required` 错误返回首个缺失属性名，而不是 `root`。
pub fn format_validation_path(error: &ValidationError) -> String {
    let base = |path: &str| -> String { path.strip_prefix('/').unwrap_or(path).replace('/', ".") };
    if error.keyword == "required"
        && let Some(required) = error
            .params
            .get("requiredProperties")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(Value::as_str)
    {
        let base_path = base(&error.instance_path);
        return if base_path.is_empty() {
            required.to_string()
        } else {
            format!("{base_path}.{required}")
        };
    }
    let path = base(&error.instance_path);
    if path.is_empty() {
        "root".to_string()
    } else {
        path
    }
}

/// `validateToolCall(tools, toolCall)`：按名字线性查找工具。
///
/// 返回强制转换后的参数值（工具参数通常是对象）；工具不存在时返回
/// `AiErrorKind::Request` 的 `Tool "<name>" not found`，参数不合法时错误由
/// [`validate_tool_arguments`] 生成。
// `AiError` 的尺寸由 `ARCHITECTURE.md` §4.1 的公开错误契约固定，签名保持不变。
#[allow(clippy::result_large_err)]
pub fn validate_tool_call(tools: &[Tool], tool_call: &ToolCall) -> Result<JsonValue, AiError> {
    let Some(tool) = tools.iter().find(|tool| tool.name == tool_call.name) else {
        return Err(AiError::new(
            AiErrorKind::Request,
            format!("Tool \"{}\" not found", tool_call.name),
        ));
    };
    validate_tool_arguments(tool, tool_call)
}

/// `validateToolArguments(tool, toolCall)`：返回强制转换后的参数。
///
/// 处理步骤的顺序有依赖：`argumentsError` 短路 → `structuredClone` → `normalizeOptionalNulls` →
/// `Value.Convert` → 普通 JSON Schema 的 `coerceWithJsonSchema` → `Check` → 失败时按
/// `  - <path>: <message>` 列表抛出。
///
/// 成功时返回**强制转换后**的独立副本，不修改 `tool_call`。错误一律是
/// `AiErrorKind::Request`：`arguments_error` 原样拼接；非法正则是
/// `Invalid regular expression: ...`；校验失败是文件开头的多行模板（错误列表为空时用
/// `Unknown validation error` 兜底）。
// `AiError` 的尺寸由 `ARCHITECTURE.md` §4.1 的公开错误契约固定，签名保持不变。
#[allow(clippy::result_large_err)]
pub fn validate_tool_arguments(tool: &Tool, tool_call: &ToolCall) -> Result<JsonValue, AiError> {
    if let Some(arguments_error) = &tool_call.arguments_error {
        return Err(AiError::new(
            AiErrorKind::Request,
            format!(
                "Invalid arguments for tool \"{}\": {arguments_error}",
                tool_call.name
            ),
        ));
    }
    let parameters = &tool.parameters;
    // 对应 TS 的 `structuredClone(toolCall.arguments)`：复制一份，后续的原地转换不会影响
    // 调用方持有的 `tool_call`。
    let mut args = Value::Object(
        tool_call
            .arguments
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    normalize_optional_nulls(&mut args, parameters);
    value_convert(parameters, &mut args);
    // TS 的 `getValidator(parameters)` 在这里 `Compile`（非法 `pattern` 抛 `SyntaxError`）。
    if let Err(message) = validate_schema_patterns(parameters) {
        return Err(AiError::new(AiErrorKind::Request, message));
    }

    // 非 TypeBox schema（JSON 里永远没有 `Symbol.for("TypeBox.Kind")`）：再做一次
    // `coerceWithJsonSchema`。返回的对象与 `args` 身份不同时，TS 会清空 `args` 再 `assign`，
    // 效果等同于直接用转换结果。
    // TS 用 `coerced !== args` 判身份；JSON 值没有可用的对象身份，这里用深比较近似：深相等
    // 时后续的“清空再 assign”不会改变内容，跳过该分支不影响结果。
    let coerced = coerce_with_json_schema(args.clone(), parameters);
    if !kiana_json::js_object::deep_equal(&coerced, &args) {
        if args.is_object() && coerced.is_object() {
            args = coerced;
        } else if check_json_schema(parameters, &coerced) {
            return Ok(coerced);
        }
    }

    if check_json_schema(parameters, &args) {
        return Ok(args);
    }

    let errors = collect_json_schema_errors(parameters, &args)
        .iter()
        .map(|error| format!("  - {}: {}", format_validation_path(error), error.message))
        .collect::<Vec<_>>()
        .join("\n");
    let errors = if errors.is_empty() {
        "Unknown validation error".to_string()
    } else {
        errors
    };
    let received = Value::Object(
        tool_call
            .arguments
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    Err(AiError::new(
        AiErrorKind::Request,
        format!(
            "Validation failed for tool \"{}\":\n{}\n\nReceived arguments:\n{}",
            tool_call.name,
            errors,
            kiana_json::js_object::stringify_pretty(&received, 2)
        ),
    ))
}

#[cfg(test)]
mod tests;
