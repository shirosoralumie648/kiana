//! Validates a theme JSON document and resolves its colors.
//!
//! Validation checks the shape of the document and reports field errors. Color strings stay
//! unresolved until the theme is loaded, so a custom theme can refer to variables by name.
//! Theme color names and optionality come from `ThemeToken::ALL` and `THEME_TOKENS`.
//!
//! The unvalidated loader retains the raw document for compatibility. This keeps variable
//! resolution lazy and preserves the existing behavior for numeric keys and unknown metadata.

use std::fmt;

use crate::TerminalColorScheme;
use indexmap::{IndexMap, IndexSet};
use serde_json::Value;

use crate::theme::theme_tokens::{THEME_TOKENS, ThemeToken};

/// TS: `ValidatedThemeJson` 里的颜色值（`string | integer 0..255`）。
///
/// 这个类型只承载两种 JSON 可表示的形态，**不校验字符串内容**：`Str` 可以是变量名、
/// 空串（终端默认色的哨兵，见 [`ThemeColorValue::is_empty`]）或其他任意文本，真正的颜色
/// 语法解析发生在 `Theme::new()`（内部走 `parse_color`）；`Index` 的载荷是 `u8`，因此天然
/// 落在 0..=255，只有把 JSON 数字转成索引时才需要显式拒绝非整数/越界值（见
/// `color_from_resolved`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeColorValue {
    /// 颜色字符串：`#RGB`/`#RRGGBB`、`oklch(...)`/`okhsl(...)`、变量引用，或 `""`（终端默认）。
    Str(String),
    /// 256 色索引（0-255）。
    Index(u8),
}

impl ThemeColorValue {
    /// 字符串形态（`Str`）。
    pub fn as_str(&self) -> Option<&str> {
        match self {
            ThemeColorValue::Str(value) => Some(value),
            ThemeColorValue::Index(_) => None,
        }
    }

    /// 数值形态（`Index`）。
    pub fn as_index(&self) -> Option<u8> {
        match self {
            ThemeColorValue::Str(_) => None,
            ThemeColorValue::Index(index) => Some(*index),
        }
    }

    /// 是否是空串（终端默认色）。
    pub fn is_empty(&self) -> bool {
        matches!(self, ThemeColorValue::Str(value) if value.is_empty())
    }
}

impl fmt::Display for ThemeColorValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThemeColorValue::Str(value) => formatter.write_str(value),
            ThemeColorValue::Index(index) => write!(formatter, "{index}"),
        }
    }
}

/// TS: `ThemeJson["export"]`（HTML 导出用）。
///
/// 三个字段都可省略，主题可以只给出其中一部分。本结构是 `ThemeJson.export` 的展示视图，
/// 每个字段独立尽力转换；需要 TS `getThemeExportColors()` 的“任一项失败则整段为空”语义
/// 时使用 `resolve_theme_export_from_document()`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThemeExport {
    /// `pageBg`。
    pub page_bg: Option<ThemeColorValue>,
    /// `cardBg`。
    pub card_bg: Option<ThemeColorValue>,
    /// `infoBg`。
    pub info_bg: Option<ThemeColorValue>,
}

/// TS: `ValidatedThemeJson`（`Static<typeof ThemeJsonSchema>`）。
///
/// 这是**文档视图**而不是解析结果：`colors`/`vars` 里的变量引用尚未展开（变量名原样留在
/// [`ThemeColorValue::Str`] 里），无法表示的值被跳过；完整原文保留在 `raw`，供
/// `resolve_theme_colors_for_create()` 与 `resolve_theme_export_from_document()` 复刻
/// TS 的惰性解析。`colors` 只包含已知 token，键序与主题文件一致（`serde_json` 开启
/// `preserve_order`）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThemeJson {
    /// `$schema`。
    pub schema: Option<String>,
    /// 主题名（`Type.String({ pattern: "^[^/]+$" })`）。
    pub name: Option<String>,
    /// 主题面向的终端外观（省略时由颜色推导）。
    pub appearance: Option<TerminalColorScheme>,
    /// 原始 `name` 值（TS `createTheme()` 原样保存进 `Theme.name`，未校验路径下可以是任意
    /// JSON 值；`name` 只保留字符串形态）。
    pub(crate) raw_name: Option<Value>,
    /// 原始 `appearance` 值（TS `Theme.appearance` 原样返回；`appearance` 只保留字面量）。
    pub(crate) raw_appearance: Option<Value>,
    /// 可复用颜色变量。
    pub vars: IndexMap<String, ThemeColorValue>,
    /// token → 颜色（键序 = 主题文件里的顺序，仅保留已知 token）。
    pub colors: IndexMap<ThemeToken, ThemeColorValue>,
    /// HTML 导出颜色（尽力而为的视图；真正解析见 `resolve_theme_export_from_document`）。
    pub export: Option<ThemeExport>,
    /// TS `parseThemeJson()` 原样 cast 的文档。
    ///
    /// TS 的变量解析发生在 `createTheme()`（颜色）与 `getThemeExportColors()`（导出）里，
    /// 而不是解析 JSON 时；`loadThemeJson()` 只做 JSON.parse + 可选校验。为了复刻这个
    /// 时序（例如 `getThemeExportColors()` 不会因为颜色的变量引用坏了而返回 `{}`），
    /// 这里保留原始文档供两处解析使用。
    pub(crate) raw: Value,
}

/// 主题子系统的公开错误。
///
/// `Display` returns the diagnostic shown to a theme author.
///
/// 错误只有一条消息，没有种类或 `source`：需要分支的调用方只能比较文本；主题加载路径
/// （`theme.rs` 的 `load_theme*`）也因此把各种失败统一当作 `ThemeError` 向上返回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeError {
    message: String,
}

impl ThemeError {
    /// Creates an error from a diagnostic message.
    pub fn new(message: impl Into<String>) -> Self {
        ThemeError {
            message: message.into(),
        }
    }

    /// 错误消息（TS: `error.message`）。
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ThemeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ThemeError {}

/// `/^ok(lch|hsl)\(/i`：直接可用的颜色字面量（变量解析时原样返回）。
///
/// JS 的非 unicode `i` 只对 ASCII 做大小写折叠（`/s/i.test("\u{17F}") === false`，Node
/// 26 实测），而 `regex` 的 `(?i)` 是 Unicode 感知的（会把 U+017F 折成 `s`），因此这里
/// 用 ASCII 比较而不是正则。
fn ok_lch_or_hsl(value: &str) -> bool {
    match value.get(..6) {
        Some(prefix) => {
            prefix.eq_ignore_ascii_case("oklch(") || prefix.eq_ignore_ascii_case("okhsl(")
        }
        None => false,
    }
}

// ---------------------------------------------------------------------------
// JS 对象/字符串语义（主题是 JS 模块的逐字移植，手写校验器与未校验路径都要跟 JS 一致）
// ---------------------------------------------------------------------------

/// `Object.prototype` 的自有属性名（`Object.getOwnPropertyNames(Object.prototype)`）。
///
/// Unvalidated color documents accept these inherited names as legacy metadata.
pub(crate) const OBJECT_PROTOTYPE_KEYS: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

/// 名字是否是 `Object.prototype` 的成员（`name in {}` 恒为真）。
pub(crate) fn is_object_prototype_key(name: &str) -> bool {
    OBJECT_PROTOTYPE_KEYS.contains(&name)
}

/// JS 的“数组索引”属性名：`"0"`、`"1"`…`"4294967294"`（无前导零，< 2^32-1）。
fn js_array_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 {
        return None;
    }
    let bytes = key.as_bytes();
    if bytes.len() > 1 && bytes[0] == b'0' {
        return None;
    }
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let index: u32 = key.parse().ok()?;
    (index != u32::MAX).then_some(index)
}

/// `Object.keys(object)` 的枚举顺序：数组索引形式的键按数值升序排在前面，其余键保持插入
/// 顺序（typebox 的 `additionalProperties`/`Record` 错误顺序、`Object.entries()` 都依赖它）。
pub(crate) fn js_ordered_keys(object: &serde_json::Map<String, Value>) -> Vec<&String> {
    // 规范数组索引形式的键在 JS 里总是最先枚举（按数值升序），其余键随后按插入顺序；
    // `serde_json` 开启 preserve_order 时 Map 保留插入顺序，正好提供后一组。
    let mut indices: Vec<(u32, &String)> = Vec::new();
    let mut others: Vec<&String> = Vec::new();
    for key in object.keys() {
        match js_array_index(key) {
            Some(index) => indices.push((index, key)),
            None => others.push(key),
        }
    }
    indices.sort_by_key(|(index, _)| *index);
    indices
        .into_iter()
        .map(|(_, key)| key)
        .chain(others)
        .collect()
}

/// `String.prototype.trim()`：去掉 ECMAScript 的 WhiteSpace + LineTerminator。
///
/// 与 Rust 的 [`str::trim`] 有两点不同：JS 去掉 U+FEFF（BOM）但**不**去掉 U+0085（NEL）；
/// Rust 恰好相反。自动主题设置（`"light/dark"`）与 `COLORFGBG` 的字段都按 JS 语义裁剪。
pub(crate) fn js_trim(text: &str) -> &str {
    fn is_js_whitespace(character: char) -> bool {
        matches!(
            character,
            '\u{0009}'
                | '\u{000A}'
                | '\u{000B}'
                | '\u{000C}'
                | '\u{000D}'
                | '\u{0020}'
                | '\u{00A0}'
                | '\u{1680}'
                | '\u{2000}'
                ..='\u{200A}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202F}'
                    | '\u{205F}'
                    | '\u{3000}'
                    | '\u{FEFF}'
        )
    }
    text.trim_matches(is_js_whitespace)
}

/// Resolves a typed color, retaining the variable chain for cycle diagnostics.
fn resolve_var_refs<'a>(
    mut value: &'a ThemeColorValue,
    vars: &'a IndexMap<String, ThemeColorValue>,
) -> Result<ThemeColorValue, ThemeError> {
    let mut visited = IndexSet::new();
    while let ThemeColorValue::Str(text) = value {
        if is_color_literal(text) {
            break;
        }
        if !visited.insert(text.clone()) {
            return Err(circular_variable(text, &visited));
        }
        value = vars.get(text).ok_or_else(|| undefined_variable(text))?;
    }
    Ok(value.clone())
}

pub(crate) fn resolve_theme_colors(
    colors: &IndexMap<ThemeToken, ThemeColorValue>,
    vars: &IndexMap<String, ThemeColorValue>,
) -> Result<IndexMap<ThemeToken, ThemeColorValue>, ThemeError> {
    let mut resolved = IndexMap::with_capacity(colors.len());
    for (token, value) in colors {
        let color = resolve_var_refs(value, vars)
            .map_err(|error| ThemeError::new(format!("colors.{token}: {error}")))?;
        resolved.insert(*token, color);
    }
    Ok(resolved)
}

fn is_color_literal(text: &str) -> bool {
    text.is_empty() || text.starts_with('#') || ok_lch_or_hsl(text)
}

fn circular_variable(name: &str, visited: &IndexSet<String>) -> ThemeError {
    let chain = visited
        .iter()
        .map(String::as_str)
        .chain([name])
        .collect::<Vec<_>>();
    ThemeError::new(format!(
        "circular variable reference: {}",
        chain.join(" -> ")
    ))
}

fn undefined_variable(name: &str) -> ThemeError {
    let message = if name.contains('(') {
        format!("invalid color {name:?}. {COLOR_FORMATS}")
    } else {
        format!(
            "variable {name:?} is not defined in \"vars\". Add it there or use a color such as \"#ff5555\"."
        )
    };
    ThemeError::new(message)
}

// =============================================================================
// Theme document validation
// =============================================================================

const MAX_ERRORS: usize = 20;
pub(crate) const COLOR_FORMATS: &str = "Expected #RGB, #RRGGBB, okhsl(...), oklch(...), an integer from 0 to 255, an empty string, or a variable in \"vars\".";

#[derive(Default)]
struct ValidationErrors {
    details: Vec<String>,
    omitted: usize,
    missing_colors: Vec<&'static str>,
}

impl ValidationErrors {
    fn push(&mut self, path: &str, message: impl fmt::Display) {
        if self.details.len() < MAX_ERRORS {
            self.details.push(format!("  - {path}: {message}"));
        } else {
            self.omitted += 1;
        }
    }

    fn finish(mut self, label: &str) -> Option<ThemeError> {
        let missing_colors = !self.missing_colors.is_empty();
        if self.details.is_empty() && !missing_colors {
            return None;
        }
        let mut message = format!("Invalid theme {label:?}:");
        if missing_colors {
            self.missing_colors.sort_unstable();
            message.push_str("\n\nMissing required color tokens:");
            for name in self.missing_colors {
                message.push_str("\n  - ");
                message.push_str(name);
            }
            message.push_str("\n\nPlease add these colors to your theme's \"colors\" object.");
            message.push_str(
                "\nSee the built-in themes (dark.json, light.json) for reference values.",
            );
        }
        if !self.details.is_empty() {
            message.push('\n');
            if missing_colors {
                message.push_str("\nOther errors:\n");
            }
            message.push_str(&self.details.join("\n"));
        }
        if self.omitted > 0 {
            use std::fmt::Write;
            let _ = write!(message, "\n  ... and {} more errors", self.omitted);
        }
        Some(ThemeError::new(message))
    }
}

fn validate_color_value(value: &Value, path: &str, errors: &mut ValidationErrors) {
    if value.is_string()
        || value
            .as_number()
            .and_then(serde_json::Number::as_f64)
            .is_some_and(|number| is_js_integer_value(number) && (0.0..=255.0).contains(&number))
    {
        return;
    }
    errors.push(path, format_args!("invalid color {value}. {COLOR_FORMATS}"));
}

fn unknown_color_token(name: &str) -> String {
    let mut message = "unknown color token.".to_string();
    if name.is_ascii() {
        let mut closest = None;
        let mut distance = 3;
        for token in ThemeToken::ALL {
            let difference = edit_distance(name.as_bytes(), token.as_str().as_bytes());
            if difference < distance {
                distance = difference;
                closest = Some(token);
            } else if difference == distance {
                closest = None;
            }
        }
        if let Some(token) = closest {
            use std::fmt::Write;
            let _ = write!(message, " Did you mean \"{token}\"?");
        }
    }
    message
}

fn edit_distance(name: &[u8], candidate: &[u8]) -> usize {
    if name.len().abs_diff(candidate.len()) > 2 {
        return 3;
    }
    let mut row: Vec<_> = (0..=candidate.len()).collect();
    for (i, &left) in name.iter().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, &right) in candidate.iter().enumerate() {
            let replaced = previous + usize::from(left != right);
            previous = row[j + 1];
            row[j + 1] = replaced.min(previous + 1).min(row[j] + 1);
        }
    }
    row[candidate.len()]
}

fn validate_colors(object: &serde_json::Map<String, Value>, errors: &mut ValidationErrors) {
    for key in js_ordered_keys(object) {
        if ThemeToken::from_str(key).is_none() {
            errors.push(&format!("colors.{key}"), unknown_color_token(key));
        }
    }
    for (token, descriptor) in ThemeToken::ALL.into_iter().zip(THEME_TOKENS) {
        let name = token.as_str();
        if let Some(value) = object.get(name) {
            validate_color_value(value, &format!("colors.{name}"), errors);
        } else if descriptor.fallback.is_none() {
            errors.missing_colors.push(name);
        }
    }
}

/// The legacy validator's regular expression excludes JS line terminators in variable names.
fn validate_vars(object: &serde_json::Map<String, Value>, errors: &mut ValidationErrors) {
    for key in js_ordered_keys(object) {
        if !key.chars().any(is_js_line_terminator) {
            validate_color_value(&object[key], &format!("vars.{key}"), errors);
        }
    }
}

fn is_js_line_terminator(character: char) -> bool {
    matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn validate_export(object: &serde_json::Map<String, Value>, errors: &mut ValidationErrors) {
    let known = ["pageBg", "cardBg", "infoBg"];
    for key in js_ordered_keys(object) {
        if !known.contains(&key.as_str()) {
            errors.push(&format!("export.{key}"), "unknown export field.");
        }
    }
    for key in known {
        if let Some(value) = object.get(key) {
            validate_color_value(value, &format!("export.{key}"), errors);
        }
    }
}

fn validate_document(value: &Value, errors: &mut ValidationErrors) {
    let Some(object) = value.as_object() else {
        errors.push("theme", "must be a JSON object.");
        return;
    };
    for name in ["name", "colors"] {
        if !object.contains_key(name) {
            errors.push(name, "required field.");
        }
    }
    let known = ["$schema", "name", "appearance", "vars", "colors", "export"];
    for key in js_ordered_keys(object) {
        if !known.contains(&key.as_str()) {
            errors.push(key, "unknown theme field.");
        }
    }
    if let Some(schema) = object.get("$schema")
        && !schema.is_string()
    {
        errors.push("$schema", "must be a string.");
    }
    if let Some(name) = object.get("name")
        && !name.as_str().is_some_and(|text| !text.is_empty())
    {
        errors.push("name", "must be a nonempty string.");
    }
    if let Some(appearance) = object.get("appearance")
        && !matches!(appearance.as_str(), Some("dark" | "light"))
    {
        errors.push(
            "appearance",
            format_args!("must be \"dark\" or \"light\" (got {appearance})."),
        );
    }
    for (name, validate) in [
        (
            "vars",
            validate_vars as fn(&serde_json::Map<String, Value>, &mut ValidationErrors),
        ),
        ("colors", validate_colors),
        ("export", validate_export),
    ] {
        if let Some(section) = object.get(name) {
            if let Some(fields) = section.as_object() {
                validate(fields, errors);
            } else {
                errors.push(name, "must be a JSON object.");
            }
        }
    }
}

/// Validates the theme document's fields without resolving color variables or reading from disk.
pub fn validate_theme_json(label: &str, json: &Value) -> Result<ThemeJson, ThemeError> {
    if let Some(name) = json.get("name").and_then(Value::as_str)
        && name.contains('/')
    {
        return Err(ThemeError::new(format!(
            "Invalid theme name \"{name}\": theme names cannot contain \"/\" because it is reserved for automatic light/dark theme settings."
        )));
    }

    let mut errors = ValidationErrors::default();
    validate_document(json, &mut errors);
    match errors.finish(label) {
        Some(error) => Err(error),
        None => theme_json_from_value(json),
    }
}

/// 把一个主题 JSON 转成 [`ThemeJson`] 的**可表示视图**。
///
/// TS 的 `parseThemeJson()` 只是把 `JSON.parse` 的结果 cast 成 `ThemeJson`（安装校验器时
/// 还要先过 schema）；真正的解析发生在 `createTheme()`（颜色/变量）与
/// `getThemeExportColors()`（导出）里。Rust 的 `ThemeColorValue` 只能表示字符串与合法索引，
/// 所以这里跳过无法表示的条目，并把原始文档保存在 [`ThemeJson`] 的 `raw` 字段，供
/// `resolve_theme_colors_from_document()` / `resolve_theme_export_from_document()` 复刻
/// TS 的惰性解析（未引用非法变量不报错，export 整段失败等）。
///
/// 安装校验器时输入已经过严格校验，可表示视图就是完整文档。
///
/// # 边界
///
/// - 顶层不是对象时返回固定文案 `Invalid theme: expected an object with a "colors" map.`
///   （这条错误不带 `label`，与 `theme.rs` 未装校验器时的分支不同）；
/// - `vars`/`colors`/`export` 里无法表示的值被跳过，不会让整个转换失败；`name` 只保留
///   字符串形态，`appearance` 只认 `"dark"`/`"light"` 两个字面量，其他形态在视图中为
///   `None`，但原文保留在 `raw_name`/`raw_appearance`；
/// - `raw` 是完整克隆，`resolve_*` 依赖它复刻 TS 的惰性/宽松行为。
pub(crate) fn theme_json_from_value(value: &Value) -> Result<ThemeJson, ThemeError> {
    let Some(object) = value.as_object() else {
        return Err(ThemeError::new(
            "Invalid theme: expected an object with a \"colors\" map.",
        ));
    };

    // 字符串字段取字符串形态，类型化字段（appearance）只认两个合法字面量；原始 JSON 值
    // 一律另存，供未校验路径的调用方按 TS 语义读取。
    let schema = match object.get("$schema") {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    };
    let raw_name = object.get("name").cloned();
    let raw_appearance = object.get("appearance").cloned();
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let appearance = match object.get("appearance").and_then(Value::as_str) {
        Some("dark") => Some(TerminalColorScheme::Dark),
        Some("light") => Some(TerminalColorScheme::Light),
        _ => None,
    };

    // 变量表保留全部可表示条目（包括未被引用的），非字符串/非合法索引的值跳过；
    // 引用解析留到 createTheme 阶段，因此这里不能因为某个变量非法而失败。
    let mut vars = IndexMap::new();
    if let Some(Value::Object(entries)) = object.get("vars") {
        for (key, item) in entries {
            if let Some(converted) = representable_color(item) {
                vars.insert(key.clone(), converted);
            }
        }
    }

    // colors 只收已知 token（未知键在严格路径已被 schema 拒绝，未校验路径留到
    // splitThemeColors 的 TypeError）；插入顺序 = 文档顺序。
    let mut colors = IndexMap::new();
    if let Some(Value::Object(entries)) = object.get("colors") {
        for (key, item) in entries {
            let Some(token) = ThemeToken::from_str(key) else {
                continue;
            };
            if let Some(converted) = representable_color(item) {
                colors.insert(token, converted);
            }
        }
    }

    // export 视图逐字段尽力转换：某个字段不可表示只会变成 None，不影响同段的其他字段
    // （“整段失败”的语义在 resolve_theme_export_from_document()）。
    let export = match object.get("export") {
        Some(Value::Object(entries)) => {
            let field = |key: &str| entries.get(key).and_then(representable_color);
            Some(ThemeExport {
                page_bg: field("pageBg"),
                card_bg: field("cardBg"),
                info_bg: field("infoBg"),
            })
        }
        _ => None,
    };

    Ok(ThemeJson {
        schema,
        name,
        appearance,
        raw_name,
        raw_appearance,
        vars,
        colors,
        export,
        // 视图会丢信息（跳过非法值、只保留已知 token），原文是两处惰性解析的唯一依据。
        raw: value.clone(),
    })
}

/// 一个 JSON 值能否放进 [`ThemeColorValue`]（字符串原样；数字仅限合法索引）。
///
/// 与 `color_from_resolved()` 不同，这里把不可表示的值降级为 `None`（视图跳过），不报错：
/// `24.5`、`-1`、`256`、`true`、`null` 都不会进入 `ThemeJson` 视图，但原文仍在 `raw` 中，
/// 由未校验路径的解析函数决定是否报错。
fn representable_color(value: &Value) -> Option<ThemeColorValue> {
    match value {
        Value::String(text) => Some(ThemeColorValue::Str(text.clone())),
        Value::Number(number) => number
            .as_f64()
            .filter(|numeric| is_js_integer_value(*numeric) && (0.0..=255.0).contains(numeric))
            .map(|numeric| ThemeColorValue::Index(numeric as u8)),
        _ => None,
    }
}

/// `createTheme()` 的 `resolveThemeColors()` + `splitThemeColors()` + 构造器的逐 token
/// `parseColor`（不含 `withThemeTokenFallbacks()`；完整顺序见
/// [`resolve_theme_colors_for_create`]）。
///
/// 这是加载主题时真正会失败的一步（`loadThemeJson()` 本身不解析颜色）。生产路径用
/// [`resolve_theme_colors_for_create`]，本函数保留给单元测试逐阶段核对 TS 的中间步骤。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn resolve_theme_colors_from_document(
    value: &Value,
) -> Result<IndexMap<ThemeToken, ThemeColorValue>, ThemeError> {
    let object = value.as_object();
    let colors = object.and_then(|object| object.get("colors"));
    let vars = object.and_then(|object| object.get("vars"));
    theme_json_colors(colors, vars)
}

/// TS: `getThemeExportColors()` 的 `export` 段解析（变量引用 + CSS 形态转换前的字面量）。
///
/// 任何一项无法解析都返回 `None`（TS 整个对象字面量在 `try` 里，失败返回 `{}`）。
pub(crate) fn resolve_theme_export_from_document(value: &Value) -> Option<ThemeExport> {
    let object = value.as_object()?;
    theme_json_export(object.get("export"), object.get("vars"))
}

/// JS 的 `Number.isInteger(value)`。
fn is_js_integer_value(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0
}

/// 变量引用解析的结果（JS 的 `string | number`）。
#[derive(Debug, Clone)]
enum ResolvedColor {
    /// 数字（还需要 `indexedColor()` 的范围检查）。
    Number(f64),
    /// 已经解析成字面量（`""`、`#…`、`ok(lch|hsl)(…)`）的字符串。
    Text(String),
}

/// Resolves a raw color value. Numeric range validation follows variable resolution.
fn resolve_json_var_refs<'a>(
    mut value: &'a Value,
    vars: Option<&'a Value>,
) -> Result<ResolvedColor, ThemeError> {
    let mut visited = IndexSet::new();
    loop {
        match value {
            Value::Number(number) => {
                return Ok(ResolvedColor::Number(number.as_f64().unwrap_or(f64::NAN)));
            }
            Value::String(text) if is_color_literal(text) => {
                return Ok(ResolvedColor::Text(text.clone()));
            }
            Value::String(text) => {
                if !visited.insert(text.clone()) {
                    return Err(circular_variable(text, &visited));
                }
                if text == "length"
                    && let Some(Value::Array(entries)) = vars
                {
                    return Ok(ResolvedColor::Number(entries.len() as f64));
                }
                value = json_var_lookup(vars, text)?.ok_or_else(|| undefined_variable(text))?;
            }
            _ => {
                let field = visited.last().map(|name| format!(" in vars.{name}"));
                return Err(ThemeError::new(format!(
                    "invalid color {value}{}. {COLOR_FORMATS}",
                    field.as_deref().unwrap_or_default()
                )));
            }
        }
    }
}

/// Arrays on the unvalidated path retain their legacy index and length lookups.
fn json_var_lookup<'a>(
    vars: Option<&'a Value>,
    name: &str,
) -> Result<Option<&'a Value>, ThemeError> {
    match vars {
        None => Ok(None),
        Some(Value::Object(entries)) => Ok(entries.get(name)),
        Some(Value::Array(items)) => {
            Ok(js_array_index(name).and_then(|index| items.get(index as usize)))
        }
        Some(other) => Err(ThemeError::new(format!(
            "vars must be a JSON object to look up {name:?} (got {other})."
        ))),
    }
}

/// `Object.entries(value)`：null/undefined 抛 TypeError；数组/字符串按索引展开；
/// 其他原始值没有条目。
///
/// 数组与字符串分支只为未校验路径的异常输入存在：它们的键随后都会走未知 token 检查，
/// 因而通常以未知 token 错误结束。
fn js_object_entries(value: &Value) -> Result<Vec<(String, Value)>, ThemeError> {
    match value {
        Value::Null => Err(ThemeError::new("colors must be a JSON object.")),
        Value::Object(entries) => Ok(js_ordered_keys(entries)
            .into_iter()
            .map(|key| (key.clone(), entries[key].clone()))
            .collect()),
        Value::Array(items) => Ok(items
            .iter()
            .enumerate()
            .map(|(index, item)| (index.to_string(), item.clone()))
            .collect()),
        Value::String(text) => Ok(text
            .chars()
            .enumerate()
            .map(|(index, character)| (index.to_string(), Value::String(character.to_string())))
            .collect()),
        _ => Ok(Vec::new()),
    }
}

/// `colors` 段：先 `resolveThemeColors()`（变量引用/类型错误），再 `splitThemeColors()`
/// （未知 token 的 TypeError），最后按构造器顺序（前景 token 先、背景 token 后）校验索引。
///
/// 这里不含 `withThemeTokenFallbacks()` 的缺失检查（那是 `createTheme()` 的完整顺序的一
/// 部分，见 [`resolve_theme_colors_for_create`]）。
fn theme_json_colors(
    value: Option<&Value>,
    vars: Option<&Value>,
) -> Result<IndexMap<ThemeToken, ThemeColorValue>, ThemeError> {
    typed_theme_colors(resolved_color_entries(value, vars)?)
}

/// TS: `createTheme()` 里颜色的完整顺序：
/// `resolveThemeColors()` → `withThemeTokenFallbacks()` → `splitThemeColors()` → 构造器。
///
/// 顺序决定错误优先级：变量/类型错误先于 fallback 缺失（例如
/// `Theme token scrollbarTrack has unresolved fallback muted`），两者又都先于未知 token 的
/// 未知 token 与非法索引错误。
///
/// 返回按“前景 token 在前、背景 token 在后”排列的新 map；调用方 `create_theme()` 随后按
/// slot 拆分并交给 `Theme::new()`。`colors`/`vars` 缺失时分别按 TS 的空表处理；必填项检查
/// 不在这里（严格路径由 schema，未校验路径由 `parse_theme_json()` 只检查 `colors` 是否存在）。
pub(crate) fn resolve_theme_colors_for_create(
    value: &Value,
) -> Result<IndexMap<ThemeToken, ThemeColorValue>, ThemeError> {
    let object = value.as_object();
    let colors = object.and_then(|object| object.get("colors"));
    let vars = object.and_then(|object| object.get("vars"));
    let resolved = resolved_color_entries(colors, vars)?;
    check_color_fallbacks(&resolved)?;
    typed_theme_colors(resolved)
}

/// 阶段 1：TS 的 `resolveThemeColors(colors, vars)` —— 按 JS 枚举顺序解析每个值。
fn resolved_color_entries(
    value: Option<&Value>,
    vars: Option<&Value>,
) -> Result<Vec<(String, ResolvedColor)>, ThemeError> {
    let entries = match value {
        Some(value) => js_object_entries(value)?,
        // `parseThemeJson()` 保证 `"colors" in json`；直接调用时按空对象处理。
        None => Vec::new(),
    };
    let mut resolved = Vec::with_capacity(entries.len());
    // 任一条目解析失败立即返回：JS 的 map 回调抛错会中断整个 createTheme()，后面的条目
    // 不会再产生错误。每个条目使用独立的 visited 集合。
    for (key, item) in entries {
        let color = resolve_json_var_refs(&item, vars)
            .map_err(|error| ThemeError::new(format!("colors.{key}: {error}")))?;
        resolved.push((key, color));
    }
    Ok(resolved)
}

/// 阶段 2：TS 的 `withThemeTokenFallbacks()` 的失败检查。
///
/// 只检查 fallback 是否可解析；值的补全发生在 `Theme::new()` 的
/// `with_theme_token_fallbacks()`（两处遍历顺序相同）。
fn check_color_fallbacks(resolved: &[(String, ResolvedColor)]) -> Result<(), ThemeError> {
    let present: std::collections::HashSet<&str> =
        resolved.iter().map(|(key, _)| key.as_str()).collect();
    // 遍历顺序 = THEME_TOKENS 声明顺序，第一个缺失的 fallback 决定错误文案（与 TS 的
    // 逐项 throw 一致）。只看键是否存在：阶段 1 已保证每个键的值可解析（索引范围检查
    // 留到阶段 3 的构造器）。
    for (index, descriptor) in THEME_TOKENS.iter().enumerate() {
        let Some(fallback) = descriptor.fallback else {
            continue;
        };
        let token = ThemeToken::ALL[index];
        if token.is_extension()
            || present.contains(token.as_str())
            || present.contains(fallback.as_str())
        {
            continue;
        }
        return Err(ThemeError::new(format!(
            "Theme token {token} has unresolved fallback {fallback}"
        )));
    }
    Ok(())
}

/// 阶段 3：`splitThemeColors()`（未知 token 的 TypeError）＋构造器（索引校验）。
fn typed_theme_colors(
    resolved: Vec<(String, ResolvedColor)>,
) -> Result<IndexMap<ThemeToken, ThemeColorValue>, ThemeError> {
    let mut foregrounds = Vec::new();
    let mut backgrounds = Vec::new();
    // 第一遍按 JS 枚举顺序分类，同时做 splitThemeColors() 的未知键检查：任何一个未知
    // token 都会先于构造器的索引错误抛出（测试 create_theme_error_order_matches_the_reference）。
    for (key, value) in resolved {
        let Some(token) = ThemeToken::from_str(&key) else {
            // `THEME_TOKENS[key]` 会看到 `Object.prototype` 的继承成员：它们的 `.slot` 是
            // undefined，于是被当成前景 token（`"__proto__"` 还会因为赋值走原型 setter
            // 被丢弃）。TS 里主题照常加载；这些条目没有对应的 `ThemeToken`，Rust 无法表示，
            // 这里接受文档并跳过它们（真实 token 的解析结果不受影响）。
            if is_object_prototype_key(&key) {
                continue;
            }
            return Err(ThemeError::new(format!(
                "colors.{key}: {}",
                unknown_color_token(&key)
            )));
        };
        if token.is_background() {
            backgrounds.push((token, value));
        } else {
            foregrounds.push((token, value));
        }
    }

    // 第二遍才做索引校验：构造器先处理全部前景 token、再处理背景 token，非法索引的
    // 报错顺序依赖这个分组顺序。
    let mut colors = IndexMap::with_capacity(foregrounds.len() + backgrounds.len());
    for (token, value) in foregrounds.into_iter().chain(backgrounds) {
        let color = color_from_resolved(value)
            .map_err(|error| ThemeError::new(format!("colors.{token}: {error}")))?;
        colors.insert(token, color);
    }
    Ok(colors)
}

/// `ResolvedColor` → [`ThemeColorValue`]：数字走 `indexedColor()` 的逐字校验。
///
/// 与 `representable_color()` 使用同一组范围判定，但失败时返回 TS 的逐字错误而不是跳过；
/// 数字格式化走 `crate::colors::format_number`（ECMAScript 数字格式），与 TS 消息里的
/// 数字写法对齐。
fn color_from_resolved(value: ResolvedColor) -> Result<ThemeColorValue, ThemeError> {
    match value {
        ResolvedColor::Text(text) => Ok(ThemeColorValue::Str(text)),
        ResolvedColor::Number(numeric) => {
            if is_js_integer_value(numeric) && (0.0..=255.0).contains(&numeric) {
                Ok(ThemeColorValue::Index(numeric as u8))
            } else {
                Err(ThemeError::new(format!(
                    "ANSI color index must be an integer from 0 to 255: {}",
                    crate::colors::format_number(numeric)
                )))
            }
        }
    }
}

/// `export` 段。TS 的 `getThemeExportColors()` 把整个对象字面量的求值放在 `try` 里，任何
/// 一项抛错都返回 `{}`，所以这里一遇到无法解析的值就返回 `None`（等价于空对象）。
fn theme_json_export(value: Option<&Value>, vars: Option<&Value>) -> Option<ThemeExport> {
    let Some(Value::Object(entries)) = value else {
        return None;
    };
    // `getThemeExportColors()` 用 `themeJson.vars ?? {}`：null 视作空表。
    let vars = match vars {
        Some(Value::Null) | None => None,
        other => other,
    };
    let field = |key: &str| -> Option<Option<ThemeColorValue>> {
        let Some(item) = entries.get(key) else {
            // 字段缺省是合法的“未设置”，与解析失败（外层 None）区分。
            return Some(None);
        };
        match resolve_json_var_refs(item, vars) {
            Ok(resolved) => color_from_resolved(resolved).ok().map(Some),
            Err(_) => None,
        }
    };
    // 三个字段全部成功才返回 Some；任一字段解析/范围失败都会让整段变成 None，
    // 与 TS 把对象字面量整体放进 try 的行为一致。
    Some(ThemeExport {
        page_bg: field("pageBg")?,
        card_bg: field("cardBg")?,
        info_bg: field("infoBg")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dark() -> Value {
        kiana_json::js_parse::parse(crate::theme::assets::DARK_JSON).expect("dark.json parses")
    }

    fn with(mut value: Value, edit: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Value {
        if let Value::Object(object) = &mut value {
            edit(object);
        }
        value
    }

    #[test]
    fn accepts_the_builtin_document_and_optional_tokens() {
        let theme = validate_theme_json("custom", &dark()).expect("dark.json is valid");
        assert_eq!(theme.name.as_deref(), Some("dark"));
        assert_eq!(theme.appearance, Some(TerminalColorScheme::Dark));
        assert_eq!(
            theme.schema.as_deref(),
            Some("https://kiana.dev/schemas/theme.schema.json")
        );
        // `ThemeJson` 是 JSON 文档的可表示视图（TS 的 `parseThemeJson()` 只是 cast）：
        // `"violet"` 保持原样，解析发生在 createTheme。
        assert_eq!(
            theme.colors.get(&ThemeToken::Accent),
            Some(&ThemeColorValue::Str("violet".to_string()))
        );
        assert_eq!(
            theme
                .export
                .as_ref()
                .and_then(|export| export.page_bg.clone()),
            Some(ThemeColorValue::Str("okhsl(262 14% 16%)".to_string()))
        );
        // 整数值的浮点数算 integer。
        let with_float = with(dark(), |object| {
            let colors = object.get_mut("colors").expect("colors");
            if let Value::Object(colors) = colors {
                colors.insert("accent".to_string(), serde_json::json!(24.0));
            }
        });
        assert!(validate_theme_json("custom", &with_float).is_ok());
        // 未知的可选 token 名（拼写错误）被拒绝。
        let typo = with(dark(), |object| {
            let colors = object.get_mut("colors").expect("colors");
            if let Value::Object(colors) = colors {
                colors.insert("scrollbarThmb".to_string(), serde_json::json!(""));
            }
        });
        let message = validate_theme_json("invalid", &typo)
            .expect_err("typo is rejected")
            .to_string();
        assert_eq!(
            message,
            "Invalid theme \"invalid\":\n  - colors.scrollbarThmb: unknown color token. Did you mean \"scrollbarThumb\"?"
        );
    }

    #[test]
    fn rejects_names_with_slashes_before_schema_validation() {
        let document = with(dark(), |object| {
            object.insert("name".to_string(), serde_json::json!("invalid/name"));
        });
        let message = validate_theme_json("invalid", &document)
            .expect_err("slash names are rejected")
            .to_string();
        assert_eq!(
            message,
            "Invalid theme name \"invalid/name\": theme names cannot contain \"/\" because it is reserved for automatic light/dark theme settings."
        );
    }

    #[test]
    fn aggregates_missing_tokens_in_alphabetical_order() {
        let document = with(dark(), |object| {
            object.insert("colors".to_string(), serde_json::json!({}));
        });
        let message = validate_theme_json("invalid", &document)
            .expect_err("empty colors is rejected")
            .to_string();
        let expected = "Invalid theme \"invalid\":\n\nMissing required color tokens:\n  - accent\n  - bashMode\n  - border\n  - borderAccent\n  - borderMuted\n  - customMessageBg\n  - customMessageLabel\n  - customMessageText\n  - dim\n  - error\n  - mdCode\n  - mdCodeBlock\n  - mdCodeBlockBorder\n  - mdHeading\n  - mdHr\n  - mdLink\n  - mdLinkUrl\n  - mdListBullet\n  - mdQuote\n  - mdQuoteBorder\n  - muted\n  - selectedBg\n  - success\n  - syntaxComment\n  - syntaxFunction\n  - syntaxKeyword\n  - syntaxNumber\n  - syntaxOperator\n  - syntaxPunctuation\n  - syntaxString\n  - syntaxType\n  - syntaxVariable\n  - text\n  - thinkingHigh\n  - thinkingLow\n  - thinkingMedium\n  - thinkingMinimal\n  - thinkingOff\n  - thinkingText\n  - thinkingXhigh\n  - toolDiffAdded\n  - toolDiffContext\n  - toolDiffRemoved\n  - toolErrorBg\n  - toolOutput\n  - toolPendingBg\n  - toolSuccessBg\n  - toolTitle\n  - userMessageBg\n  - userMessageText\n  - warning\n\nPlease add these colors to your theme's \"colors\" object.\nSee the built-in themes (dark.json, light.json) for reference values.";
        assert_eq!(message, expected);
    }

    #[test]
    fn reports_missing_colors_and_other_errors_together() {
        let document = with(dark(), |object| {
            object.insert("colors".to_string(), serde_json::json!({}));
            object.insert("unexpected".to_string(), serde_json::json!(true));
        });
        let message = validate_theme_json("invalid", &document)
            .expect_err("invalid document")
            .to_string();
        assert!(message.ends_with(
            "\n\nPlease add these colors to your theme's \"colors\" object.\nSee the built-in themes (dark.json, light.json) for reference values.\n\nOther errors:\n  - unexpected: unknown theme field."
        ));
    }

    #[test]
    fn reports_each_invalid_color_value_once() {
        for value in [
            serde_json::json!(true),
            serde_json::json!(-2.5),
            serde_json::json!(256),
            serde_json::json!(24.5),
        ] {
            let mut document = dark();
            document["colors"]["accent"] = value.clone();
            let error = validate_theme_json("invalid", &document).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "Invalid theme \"invalid\":\n  - colors.accent: invalid color {value}. {COLOR_FORMATS}"
                ),
            );
        }
    }

    #[test]
    fn reports_root_and_export_errors() {
        let cases = [
            (serde_json::json!([]), "  - theme: must be a JSON object."),
            (
                serde_json::json!({}),
                "  - name: required field.\n  - colors: required field.",
            ),
            (
                with(dark(), |document| {
                    document.insert(
                        "export".to_string(),
                        serde_json::json!({ "unexpected": "" }),
                    );
                }),
                "  - export.unexpected: unknown export field.",
            ),
            (
                with(dark(), |document| {
                    document.insert("name".to_string(), serde_json::json!(""));
                }),
                "  - name: must be a nonempty string.",
            ),
            (
                with(dark(), |document| {
                    document.insert("vars".to_string(), serde_json::json!([]));
                }),
                "  - vars: must be a JSON object.",
            ),
        ];
        for (document, expected) in cases {
            let error = validate_theme_json("invalid", &document).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!("Invalid theme \"invalid\":\n{expected}")
            );
        }
    }

    #[test]
    fn caps_field_errors_and_reports_how_many_were_omitted() {
        let mut document = dark();
        document["vars"] = Value::Object(
            (0..23)
                .map(|index| (index.to_string(), Value::Null))
                .collect(),
        );
        document["colors"]
            .as_object_mut()
            .unwrap()
            .remove("borderMuted");
        let message = validate_theme_json("invalid", &document)
            .unwrap_err()
            .to_string();
        assert!(message.contains("Missing required color tokens:\n  - borderMuted"));
        assert_eq!(
            message
                .lines()
                .filter(|line| line.starts_with("  - vars."))
                .count(),
            20
        );
        assert!(message.contains("  - vars.19: invalid color null."));
        assert!(!message.contains("  - vars.20:"));
        assert!(message.ends_with("  ... and 3 more errors"), "{message}");
    }

    #[test]
    fn reports_supported_appearances_and_the_invalid_value() {
        for value in [
            serde_json::json!("auto"),
            serde_json::json!(5),
            Value::Null,
            serde_json::json!(true),
            serde_json::json!(["dark"]),
            serde_json::json!({}),
        ] {
            let mut document = dark();
            document["appearance"] = value.clone();
            let error = validate_theme_json("invalid", &document).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "Invalid theme \"invalid\":\n  - appearance: must be \"dark\" or \"light\" (got {value})."
                ),
            );
        }
    }

    #[test]
    fn resolves_variable_references() {
        let mut vars = IndexMap::new();
        vars.insert(
            "deep".to_string(),
            ThemeColorValue::Str("#123456".to_string()),
        );
        vars.insert(
            "alias".to_string(),
            ThemeColorValue::Str("deep".to_string()),
        );
        vars.insert(
            "cycleA".to_string(),
            ThemeColorValue::Str("cycleB".to_string()),
        );
        vars.insert(
            "cycleB".to_string(),
            ThemeColorValue::Str("cycleA".to_string()),
        );

        let resolve =
            |value: &str| resolve_var_refs(&ThemeColorValue::Str(value.to_string()), &vars);
        assert_eq!(
            resolve("alias").expect("alias resolves"),
            ThemeColorValue::Str("#123456".to_string())
        );
        assert_eq!(
            resolve("#abc").expect("literal hex"),
            ThemeColorValue::Str("#abc".to_string())
        );
        assert_eq!(
            resolve("okhsl(1 2% 3%)").expect("literal okhsl"),
            ThemeColorValue::Str("okhsl(1 2% 3%)".to_string())
        );
        assert_eq!(
            resolve("").expect("empty literal"),
            ThemeColorValue::Str(String::new())
        );
        assert_eq!(
            resolve("missing").expect_err("missing").to_string(),
            "variable \"missing\" is not defined in \"vars\". Add it there or use a color such as \"#ff5555\"."
        );
        assert_eq!(
            resolve("cycleA").expect_err("cycle").to_string(),
            "circular variable reference: cycleA -> cycleB -> cycleA"
        );
        // 数字原样返回。
        assert_eq!(
            resolve_var_refs(&ThemeColorValue::Index(4), &vars).expect("index literal"),
            ThemeColorValue::Index(4)
        );
    }

    #[test]
    fn converts_documents_into_typed_theme_json() {
        let value = serde_json::json!({
            "name": "demo",
            "colors": { "accent": "#fff", "selectedBg": 3 },
            "vars": { "brand": 12 },
            "export": { "pageBg": "", "infoBg": 5 },
        });
        let theme = theme_json_from_value(&value).expect("converts");
        assert_eq!(theme.name.as_deref(), Some("demo"));
        assert_eq!(
            theme.colors.get(&ThemeToken::Accent),
            Some(&ThemeColorValue::Str("#fff".to_string()))
        );
        assert_eq!(
            theme.colors.get(&ThemeToken::SelectedBg),
            Some(&ThemeColorValue::Index(3))
        );
        assert_eq!(theme.colors.len(), 2);
        assert_eq!(theme.vars.get("brand"), Some(&ThemeColorValue::Index(12)));
        let export = theme.export.expect("export");
        assert_eq!(export.page_bg, Some(ThemeColorValue::Str(String::new())));
        assert_eq!(export.card_bg, None);
        assert_eq!(export.info_bg, Some(ThemeColorValue::Index(5)));

        // `theme_json_from_value()` 只给出可表示视图：无法表示的值被跳过，真正的解析在
        // `resolve_theme_colors_from_document()`（对应 TS 的 `createTheme()`）。
        let bad = serde_json::json!({ "colors": { "accent": 24.5 } });
        assert_eq!(
            theme_json_from_value(&bad).expect("parses").colors.len(),
            0,
            "fractional indices are not representable"
        );
        assert_eq!(
            resolve_theme_colors_from_document(&bad).expect_err("fractional index"),
            ThemeError::new(
                "colors.accent: ANSI color index must be an integer from 0 to 255: 24.5"
            )
        );
        let bad = serde_json::json!({ "colors": { "accent": null } });
        assert_eq!(
            resolve_theme_colors_from_document(&bad).expect_err("invalid value"),
            ThemeError::new(format!(
                "colors.accent: invalid color null. {COLOR_FORMATS}"
            ))
        );
        let bad = serde_json::json!({ "colors": { "accent": true } });
        assert_eq!(
            resolve_theme_colors_from_document(&bad).expect_err("non-string value"),
            ThemeError::new(format!(
                "colors.accent: invalid color true. {COLOR_FORMATS}"
            ))
        );
        // Both the strict validator and the lazy loader identify unknown color keys.
        let bad = serde_json::json!({ "colors": { "unknownToken": "#fff" } });
        assert_eq!(
            resolve_theme_colors_from_document(&bad).expect_err("unknown token"),
            ThemeError::new("colors.unknownToken: unknown color token.")
        );
        // The lazy loader reports a bad variable only when a color references it.
        let lazy = serde_json::json!({
            "colors": { "accent": "#fff" },
            "vars": { "unused": null, "used": null },
        });
        assert!(resolve_theme_colors_from_document(&lazy).is_ok());
        let referenced = serde_json::json!({
            "colors": { "accent": "used" },
            "vars": { "used": null },
        });
        assert_eq!(
            resolve_theme_colors_from_document(&referenced).expect_err("referenced invalid var"),
            ThemeError::new(format!(
                "colors.accent: invalid color null in vars.used. {COLOR_FORMATS}"
            ))
        );
        // 非对象的 vars 上使用 `in` 的 TypeError。
        let bad_vars = serde_json::json!({
            "colors": { "accent": "violet" },
            "vars": null,
        });
        assert_eq!(
            resolve_theme_colors_from_document(&bad_vars).expect_err("null vars"),
            ThemeError::new(
                "colors.accent: vars must be a JSON object to look up \"violet\" (got null)."
            )
        );
        // `colors` 为 null：`Object.entries(null)`。
        let null_colors = serde_json::json!({ "colors": null });
        assert_eq!(
            resolve_theme_colors_from_document(&null_colors).expect_err("null colors"),
            ThemeError::new("colors must be a JSON object.")
        );
        // export 段任何一项无法解析 → 整段不可用（TS 的 catch 返回 {}）。
        let bad_export = serde_json::json!({
            "colors": { "accent": "#fff" },
            "export": { "pageBg": "missing-var", "cardBg": "#112233" },
        });
        assert_eq!(resolve_theme_export_from_document(&bad_export), None);
        // okhsl 字面量原样保留（解析失败只发生在 getThemeExportColors 的 CSS 转换里）。
        let raw_okhsl = serde_json::json!({
            "colors": { "accent": "#fff" },
            "export": { "pageBg": "okhsl(bad)", "cardBg": "#112233" },
        });
        let export = resolve_theme_export_from_document(&raw_okhsl).expect("export resolves");
        assert_eq!(
            export.page_bg,
            Some(ThemeColorValue::Str("okhsl(bad)".to_string()))
        );
        // 变量引用会解析成字面量（递归）。
        let chained = serde_json::json!({
            "colors": { "accent": "alias" },
            "vars": { "alias": "deep", "deep": "#123456" },
            "export": { "pageBg": "alias" },
        });
        assert_eq!(
            resolve_theme_colors_from_document(&chained)
                .expect("resolves")
                .get(&ThemeToken::Accent),
            Some(&ThemeColorValue::Str("#123456".to_string()))
        );
        assert_eq!(
            resolve_theme_export_from_document(&chained)
                .expect("resolves")
                .page_bg,
            Some(ThemeColorValue::Str("#123456".to_string()))
        );
    }

    #[test]
    fn validator_reports_keys_in_javascript_object_order() {
        let unknown = || serde_json::json!({ "zzz": 1, "10": 2, "2": 3 });
        let mut document = dark();
        document
            .as_object_mut()
            .unwrap()
            .extend(unknown().as_object().unwrap().clone());
        let mut colors = dark();
        colors["colors"]
            .as_object_mut()
            .unwrap()
            .extend(unknown().as_object().unwrap().clone());
        let mut export = dark();
        export["export"] = unknown();
        let mut vars = dark();
        vars["vars"] = serde_json::json!({"b": null, "1": null, "02": null, "2": null});
        for (document, expected) in [
            (document, vec!["2", "10", "zzz"]),
            (colors, vec!["colors.2", "colors.10", "colors.zzz"]),
            (export, vec!["export.2", "export.10", "export.zzz"]),
            (vars, vec!["vars.1", "vars.2", "vars.b", "vars.02"]),
        ] {
            let message = validate_theme_json("custom", &document)
                .unwrap_err()
                .to_string();
            let actual: Vec<_> = message
                .lines()
                .skip(1)
                .map(|line| {
                    line.strip_prefix("  - ")
                        .unwrap()
                        .split_once(':')
                        .unwrap()
                        .0
                })
                .collect();
            assert_eq!(actual, expected);
        }
    }

    /// 回归：`value in vars` 的 JS 语义（原型成员、数组 `length`、规范索引）。
    #[test]
    fn resolves_legacy_variable_arrays_and_keys() {
        let accent = |document: &Value| {
            resolve_theme_colors_from_document(document)
                .expect("resolves")
                .get(&ThemeToken::Accent)
                .cloned()
        };

        // Inherited JavaScript property names need explicit definitions like any other variable.
        for name in [
            "constructor",
            "toString",
            "hasOwnProperty",
            "valueOf",
            "__proto__",
            "isPrototypeOf",
        ] {
            let document = serde_json::json!({ "colors": { "accent": name } });
            assert_eq!(
                resolve_theme_colors_from_document(&document),
                Err(ThemeError::new(format!(
                    "colors.accent: {}",
                    undefined_variable(name)
                ))),
                "name: {name}"
            );
        }

        // 数组 `vars`：`length` 是数字（走 indexedColor），索引按规范数字字符串查找。
        let document = serde_json::json!({
            "colors": { "accent": "length" },
            "vars": ["#112233", "#445566"],
        });
        assert_eq!(accent(&document), Some(ThemeColorValue::Index(2)));
        let document = serde_json::json!({ "colors": { "accent": "length" }, "vars": [] });
        assert_eq!(accent(&document), Some(ThemeColorValue::Index(0)));
        let document = serde_json::json!({
            "colors": { "accent": "1" },
            "vars": ["#112233", "#445566"],
        });
        assert_eq!(
            accent(&document),
            Some(ThemeColorValue::Str("#445566".to_string()))
        );
        // 前导零不是数组索引（`"01" in []` 为 false）。
        let document = serde_json::json!({
            "colors": { "accent": "01" },
            "vars": ["#112233", "#445566"],
        });
        assert_eq!(
            resolve_theme_colors_from_document(&document),
            Err(ThemeError::new(format!(
                "colors.accent: {}",
                undefined_variable("01")
            )))
        );
        // `Array.prototype` 的继承成员。
        for name in ["push", "toString", "constructor", "__proto__", "map"] {
            let document = serde_json::json!({
                "colors": { "accent": name },
                "vars": ["#112233"],
            });
            assert_eq!(
                resolve_theme_colors_from_document(&document),
                Err(ThemeError::new(format!(
                    "colors.accent: {}",
                    undefined_variable(name)
                ))),
                "name: {name}"
            );
        }

        // 自有键遮蔽原型成员。
        let document = serde_json::json!({
            "colors": { "accent": "constructor" },
            "vars": { "constructor": "#112233" },
        });
        assert_eq!(
            accent(&document),
            Some(ThemeColorValue::Str("#112233".to_string()))
        );
    }

    /// 回归：`createTheme()` 的错误优先级锁定为下面这条链
    /// （`resolveThemeColors` → `withThemeTokenFallbacks` → `splitThemeColors` → `parseColor`）。
    #[test]
    fn create_theme_error_order_matches_the_reference() {
        // fallback 缺失先于未知 token 的 slot TypeError。
        let document = serde_json::json!({ "colors": { "unknownToken": "#fff" } });
        assert_eq!(
            resolve_theme_colors_for_create(&document),
            Err(ThemeError::new(
                "Theme token scrollbarTrack has unresolved fallback muted"
            ))
        );
        // 变量解析错误又先于 fallback 检查。
        let document = serde_json::json!({ "colors": { "accent": "missing" } });
        assert_eq!(
            resolve_theme_colors_for_create(&document),
            Err(ThemeError::new(format!(
                "colors.accent: {}",
                undefined_variable("missing")
            )))
        );
        // fallback 都能解析后，才轮到未知 token。
        let document = serde_json::json!({
            "colors": {
                "unknownToken": "#fff",
                "muted": "#fff",
                "text": "",
                "selectedBg": "#000",
                "thinkingXhigh": "#fff",
            },
        });
        assert_eq!(
            resolve_theme_colors_for_create(&document),
            Err(ThemeError::new("colors.unknownToken: unknown color token."))
        );
        // 未知 token 先于非法索引（split 在构造器之前）。
        let document = serde_json::json!({
            "colors": {
                "accent": 24.5,
                "unknownToken": "#fff",
                "muted": "#fff",
                "text": "",
                "selectedBg": "#000",
                "thinkingXhigh": "#fff",
            },
        });
        assert_eq!(
            resolve_theme_colors_for_create(&document),
            Err(ThemeError::new("colors.unknownToken: unknown color token."))
        );
        // 没有未知 token 时才是构造器的索引错误。
        let document = serde_json::json!({
            "colors": { "accent": 24.5, "muted": "#fff", "text": "", "selectedBg": "#000", "thinkingXhigh": "#fff" },
        });
        assert_eq!(
            resolve_theme_colors_for_create(&document),
            Err(ThemeError::new(
                "colors.accent: ANSI color index must be an integer from 0 to 255: 24.5"
            ))
        );
    }

    /// 回归：未校验路径下，`colors` 里以 `Object.prototype` 成员命名的键被 JS 当成前景
    /// token（`__proto__` 则因赋值走原型 setter 被丢弃）；Rust 接受文档并跳过这些不可表示
    /// 的条目，真正的未知键仍然抛 TypeError。
    #[test]
    fn unvalidated_colors_accept_prototype_named_keys() {
        for key in ["toString", "constructor", "valueOf", "hasOwnProperty"] {
            let mut colors = serde_json::Map::new();
            colors.insert("accent".to_string(), serde_json::json!("#ffffff"));
            colors.insert(key.to_string(), serde_json::json!("#112233"));
            let document = Value::Object({
                let mut object = serde_json::Map::new();
                object.insert("colors".to_string(), Value::Object(colors));
                object
            });
            let resolved =
                resolve_theme_colors_from_document(&document).expect("prototype key accepted");
            assert_eq!(
                resolved.get(&ThemeToken::Accent),
                Some(&ThemeColorValue::Str("#ffffff".to_string())),
                "key: {key}"
            );
            assert_eq!(resolved.len(), 1, "key: {key}");
        }

        let document = serde_json::json!({ "colors": { "notAToken": "#112233" } });
        assert_eq!(
            resolve_theme_colors_from_document(&document),
            Err(ThemeError::new("colors.notAToken: unknown color token."))
        );
    }

    /// 回归：有类型路径（`resolveThemeColors`）同样看到 `Object.prototype` 成员。
    #[test]
    fn typed_var_resolution_requires_own_variable_keys() {
        let colors = IndexMap::from([(
            ThemeToken::Accent,
            ThemeColorValue::Str("constructor".to_string()),
        )]);
        let vars = IndexMap::new();
        assert_eq!(
            resolve_theme_colors(&colors, &vars),
            Err(ThemeError::new(format!(
                "colors.accent: {}",
                undefined_variable("constructor")
            )))
        );

        let vars = IndexMap::from([(
            "constructor".to_string(),
            ThemeColorValue::Str("#112233".to_string()),
        )]);
        assert_eq!(
            resolve_theme_colors(&colors, &vars)
                .expect("own vars shadow the prototype")
                .get(&ThemeToken::Accent),
            Some(&ThemeColorValue::Str("#112233".to_string()))
        );
    }

    /// 回归（gate 评审 7）：JS 的非 unicode `/i` 只折叠 ASCII。`/^ok(lch|hsl)\(/i` 不认
    /// `okhſl(`（U+017F LONG S），`regex` 的 Unicode `(?i)` 会认——这里用 ASCII 比较。
    #[test]
    fn ok_lch_or_hsl_is_ascii_case_insensitive_only() {
        for literal in [
            "oklch(50% 0.1 250)",
            "OKLCH(50% 0.1 250)",
            "OkHsL(50 0.5 250)",
            "okLCH(",
        ] {
            assert!(ok_lch_or_hsl(literal), "{literal:?}");
        }
        assert!(!ok_lch_or_hsl("oklch"));
        assert!(!ok_lch_or_hsl("okhsl 50"));
        // Node 26.12.1：`/s/i.test("\u{17F}") === false`；Kelvin 符号同理不折叠。
        let long_s = "okh\u{17f}l(50% 50% 50%)";
        assert!(!ok_lch_or_hsl(long_s));
        assert!(!ok_lch_or_hsl("o\u{212a}hsl(50% 50% 50%)"));

        // `resolveVarRefs()` 把 `okhſl(...)` 当变量引用：有同名 vars 条目就解析成它的值。
        let vars = IndexMap::from([(
            long_s.to_string(),
            ThemeColorValue::Str("#123456".to_string()),
        )]);
        assert_eq!(
            resolve_var_refs(&ThemeColorValue::Str(long_s.to_string()), &vars,),
            Ok(ThemeColorValue::Str("#123456".to_string()))
        );
        assert_eq!(
            resolve_var_refs(&ThemeColorValue::Str(long_s.to_string()), &IndexMap::new(),),
            Err(ThemeError::new(format!(
                "invalid color {long_s:?}. {COLOR_FORMATS}"
            )))
        );

        // 端到端：schema 通过 + createTheme 的颜色解析得到变量值。
        let document = with(dark(), |object| {
            if let Some(Value::Object(vars)) = object.get_mut("vars") {
                vars.insert(long_s.to_string(), serde_json::json!("#123456"));
            }
            if let Some(Value::Object(colors)) = object.get_mut("colors") {
                colors.insert("accent".to_string(), serde_json::json!(long_s));
            }
        });
        let theme = validate_theme_json("custom", &document).expect("schema-valid");
        assert_eq!(
            resolve_theme_colors_for_create(&theme.raw)
                .expect("resolves the variable")
                .get(&ThemeToken::Accent),
            Some(&ThemeColorValue::Str("#123456".to_string()))
        );
    }

    /// 回归（gate 评审 8）：typebox 的 `Type.Record(Type.String(), …)` 是
    /// `patternProperties: {"^.*$": …}`；JS 的 `.` 不匹配行终止符，因此含 `\n`/`\r`/
    /// U+2028/U+2029 的 vars 键完全不参与校验。
    #[test]
    fn vars_keys_with_line_terminators_are_not_validated() {
        let document_with_key = |key: &str| {
            with(dark(), |object| {
                object.insert(
                    "vars".to_string(),
                    Value::Object(serde_json::Map::from_iter([(
                        key.to_string(),
                        serde_json::json!(true),
                    )])),
                );
            })
        };
        for key in ["a\rb", "a\nb", "a\u{2028}b", "a\u{2029}b"] {
            assert!(
                validate_theme_json("ok", &document_with_key(key)).is_ok(),
                "key: {key:?}"
            );
        }
        // 不含行终止符的键照常校验（bool 既不是 string 也不是 integer）。
        let message = validate_theme_json("invalid", &document_with_key("ab"))
            .expect_err("validated")
            .to_string();
        assert_eq!(
            message,
            format!("Invalid theme \"invalid\":\n  - vars.ab: invalid color true. {COLOR_FORMATS}")
        );
    }

    #[test]
    fn validates_radiance_builtin_documents_and_optional_radiance_tokens() {
        for (name, content, expected_appearance) in [
            (
                "daylight",
                crate::theme::assets::DAYLIGHT_JSON,
                TerminalColorScheme::Light,
            ),
            (
                "aurora",
                crate::theme::assets::AURORA_JSON,
                TerminalColorScheme::Dark,
            ),
        ] {
            let value = kiana_json::js_parse::parse(content).expect("radiance JSON parses");
            let parsed = validate_theme_json(name, &value).expect("radiance JSON validates");
            assert_eq!(parsed.name.as_deref(), Some(name));
            assert_eq!(parsed.appearance, Some(expected_appearance));
            assert_eq!(parsed.colors.len(), ThemeToken::ALL.len());
        }

        // Legacy 56-token document omits all 22 extension tokens (8 cockpit + 14 radiance) and still validates.
        let legacy = dark();
        for token in ThemeToken::ALL
            .into_iter()
            .filter(|token| token.is_extension())
        {
            assert!(
                legacy["colors"].get(token.as_str()).is_none(),
                "dark.json should omit extension token {token}"
            );
        }
        assert!(validate_theme_json("legacy", &legacy).is_ok());
    }
}
