//! ECMAScript 正则匹配与 schema 编译预检。

use std::collections::HashSet;

use serde_json::Value;

use super::schema::get;

/// JS 正则（`new RegExp(pattern, 'u').test(text)`）。用 `regress` 精确复刻 ECMAScript
/// 语义：`\d`/`\w` 只认 ASCII、`\s` 含 U+FEFF、`.` 不匹配四个行终止符、`$` 只匹配输入末尾、
/// 支持 lookaround/反向引用。`fancy_regex` 的 Unicode 字符类与 JS 不同，不能用在这里。
pub(super) type JsRegex = regress::Regex;

/// 编译 JS 风格正则（`u` 标志）。非法模式的抛错行为见
/// [`validate_schema_patterns`]；直接校验路径上退化为「永不匹配」。
pub(super) fn compile_pattern(pattern: &str) -> Option<JsRegex> {
    JsRegex::with_flags(pattern, "u").ok()
}

pub(super) fn regex_test(pattern: Option<&JsRegex>, text: &str) -> bool {
    pattern.is_some_and(|regex| regex.find(text).is_some())
}

/// 对必存正则做 `is_match`（`fancy_regex` 会返回 `Result`；不可达的错误按不匹配处理）。
pub(super) fn regex_is_match(pattern: &fancy_regex::Regex, text: &str) -> bool {
    pattern.is_match(text).unwrap_or(false)
}

/// `GetPropertyKeyAsPattern`：`key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')`。
fn escape_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for ch in key.chars() {
        if matches!(
            ch,
            '.' | '*' | '+' | '?' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '[' | ']' | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// `GetPropertiesPattern`：`(^p1$|^p2$|...)`，没有任何键时是 `(?!)`。
pub(super) fn properties_pattern(schema: &Value) -> Option<JsRegex> {
    let mut patterns: Vec<String> = Vec::new();
    if let Some(Value::Object(map)) = get(schema, "patternProperties") {
        patterns.extend(map.keys().cloned());
    }
    if let Some(Value::Object(map)) = get(schema, "properties") {
        patterns.extend(map.keys().map(|key| format!("^{}$", escape_key(key))));
    }
    if patterns.is_empty() {
        patterns.push("(?!)".to_string());
    }
    compile_pattern(&format!("({})", patterns.join("|")))
}

// ---------------------------------------------------------------------------
// TypeBox `Compile(schema)` 的模式语法检查
// ---------------------------------------------------------------------------

/// TypeBox 的 `Compile` 在构建校验器时用 `new RegExp(pattern, 'u')` 编译每个 `pattern` 与
/// `patternProperties` 键；非法模式让 `validateToolArguments` 直接抛 `SyntaxError`
/// （`Invalid regular expression: /<pattern>/u: <reason>`）。Rust 侧在 `Value.Convert` 之后、
/// 强制转换之前做同样的可达性遍历（不遍历未被 `$ref` 引用的 `$defs`，与 `Compile` 一致）。
pub(super) fn validate_schema_patterns(schema: &Value) -> Result<(), String> {
    let mut visited = HashSet::new();
    walk_schema_patterns(schema, schema, &mut visited)
}

fn walk_schema_patterns(
    node: &Value,
    root: &Value,
    visited: &mut HashSet<usize>,
) -> Result<(), String> {
    if !node.is_object() {
        return Ok(());
    }
    if !visited.insert(node as *const Value as usize) {
        // 按节点地址去重：`$ref` 可以在 schema 图里形成环，每个节点最多预检一次。
        return Ok(());
    }
    if let Some(Value::String(pattern)) = get(node, "pattern") {
        check_js_pattern(pattern)?;
    }
    if let Some(Value::Object(patterns)) = get(node, "patternProperties") {
        for pattern in patterns.keys() {
            check_js_pattern(pattern)?;
        }
    }
    if let Some(Value::String(reference)) = get(node, "$ref")
        && let Some(pointer) = reference.strip_prefix('#')
        && let Some(target) = root.pointer(pointer)
    {
        // 只跟随 `#/...` 形式的 JSON Pointer；`#anchor` / `#dynamicAnchor` 不会在这里被检查。
        walk_schema_patterns(target, root, visited)?;
    }
    for keyword in [
        "additionalProperties",
        "additionalItems",
        "unevaluatedProperties",
        "unevaluatedItems",
        "propertyNames",
        "contains",
        "not",
        "if",
        "then",
        "else",
        "contentSchema",
    ] {
        if let Some(child) = get(node, keyword) {
            walk_schema_patterns(child, root, visited)?;
        }
    }
    if let Some(child) = get(node, "items") {
        match child {
            Value::Array(items) => {
                for item in items {
                    walk_schema_patterns(item, root, visited)?;
                }
            }
            _ => walk_schema_patterns(child, root, visited)?,
        }
    }
    if let Some(Value::Array(items)) = get(node, "prefixItems") {
        for item in items {
            walk_schema_patterns(item, root, visited)?;
        }
    }
    // `$defs`/`definitions` 只在被 `$ref` 引用时才会被 `Compile` 展开，因此这里故意
    // **不**遍历它们的内容（只看 `$ref` 解析到的目标）。
    for keyword in ["properties", "patternProperties", "dependentSchemas"] {
        if let Some(Value::Object(map)) = get(node, keyword) {
            for child in map.values() {
                walk_schema_patterns(child, root, visited)?;
            }
        }
    }
    for keyword in ["allOf", "anyOf", "oneOf"] {
        if let Some(Value::Array(items)) = get(node, keyword) {
            for item in items {
                walk_schema_patterns(item, root, visited)?;
            }
        }
    }
    Ok(())
}

fn check_js_pattern(pattern: &str) -> Result<(), String> {
    match JsRegex::with_flags(pattern, "u") {
        Ok(_) => Ok(()),
        Err(error) => Err(format!(
            "Invalid regular expression: /{pattern}/u: {}",
            js_regex_error_detail(pattern, &error.text)
        )),
    }
}

/// 把 `regress` 的解析错误文本映射为 V8（Node）的 `SyntaxError` 理由，消息逐字对齐：
/// `new RegExp(pattern, 'u')` 抛 `Invalid regular expression: /<pattern>/u: <reason>`。
///
/// 覆盖常见错误（未闭合字符类/分组、量词、转义、属性名、命名组、反向引用）；极少数
/// 语法错误在两个引擎里的分类不同（例如 `\c` 的残缺控制转义），此时保留 V8 的通用文案。
fn js_regex_error_detail(pattern: &str, detail: &str) -> String {
    match detail {
        "Unbalanced bracket" => "Unterminated character class".to_string(),
        "Unbalanced parenthesis" => {
            if has_unmatched_closing_paren(pattern) {
                "Unmatched ')'".to_string()
            } else {
                "Unterminated group".to_string()
            }
        }
        "Invalid atom character" => {
            if pattern.contains('*') || pattern.contains('+') || pattern.contains('?') {
                "Nothing to repeat".to_string()
            } else {
                "Lone quantifier brackets".to_string()
            }
        }
        "Invalid quantifier" | "Quantifier not allowed here" => {
            if let Some((low, high)) = reversed_quantifier(pattern) {
                let _ = (low, high);
                "numbers out of order in {} quantifier".to_string()
            } else if pattern.contains('{') && !pattern.contains('}') {
                "Incomplete quantifier".to_string()
            } else {
                "Invalid quantifier".to_string()
            }
        }
        "Range values reversed, start char code is greater than end char code." => {
            "Range out of order in character class".to_string()
        }
        "Invalid character range" => "Invalid character class".to_string(),
        "Incomplete escape" | "Unterminated escape" => "\\ at end of pattern".to_string(),
        "Invalid token at named capture group identifier" => {
            if pattern.contains("(?P") {
                "Invalid group".to_string()
            } else {
                "Invalid capture group name".to_string()
            }
        }
        "Invalid character escape" => "Invalid escape".to_string(),
        "Invalid unicode escape" => "Invalid Unicode escape".to_string(),
        "Invalid property name" => "Invalid property name".to_string(),
        "Duplicate capture group name" => "Duplicate capture group name".to_string(),
        other if other.starts_with("Backreference to invalid named capture group") => {
            "Invalid named capture referenced".to_string()
        }
        other => other.to_string(),
    }
}

/// 粗略判断 `)` 是否多于 `(`（V8 对多余的 `)` 报 `Unmatched ')'`，对未闭合的 `(` 报
/// `Unterminated group`）。跳过字符类与转义。
fn has_unmatched_closing_paren(pattern: &str) -> bool {
    let mut depth = 0i32;
    let mut in_class = false;
    let mut escaped = false;
    for ch in pattern.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '(' if !in_class => depth += 1,
            ')' if !in_class => {
                depth -= 1;
                if depth < 0 {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// 找到第一个 `{m,n}` 且 `m > n` 的量词。
fn reversed_quantifier(pattern: &str) -> Option<(u64, u64)> {
    let bytes = pattern.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'{' {
            index += 1;
            continue;
        }
        let end = pattern[index..].find('}').map(|offset| index + offset)?;
        let body = &pattern[index + 1..end];
        if let Some((low, high)) = body.split_once(',')
            && let (Ok(low), Ok(high)) = (low.trim().parse::<u64>(), high.trim().parse::<u64>())
            && low > high
        {
            return Some((low, high));
        }
        index = end + 1;
    }
    None
}
