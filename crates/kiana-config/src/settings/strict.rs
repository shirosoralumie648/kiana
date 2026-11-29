//! 严格配置诊断：未知字段 / 类型错误指到文件、行、列与 key path。
//!
//! `SettingsManager` 的旧读取路径是**宽松**的：任何字段类型不符都被保留在 `extra` 里，
//! 不会让整份 `settings.json` 失败。这对用户手写的旧 settings 是正确取舍，但管理员下发
//! 的 `managed-settings.json` / system / enterprise 文件如果有拼写错误，静默忽略会让
//! “策略明明配了却没生效”变得不可诊断。本模块因此提供一条**可选**的严格路径：
//!
//! - [`strict_settings_schema`]：settings + managed policy 的已知字段表；
//! - [`parse_strict_settings`]：解析 JSON（语法错误带行/列），再按 schema 校验；
//! - [`validate_strict_settings`]：对已有 [`Value`] 做校验；
//! - [`StrictDiagnostic`]：`file:line:column` + `key_path` + 人话消息。
//!
//! 设计参考：
//! - Claude Code `utils/settings/validation.ts` 对 managed settings 的严格校验（策略文件
//!   配错不能静默失效）；
//! - Codex `config/src/fingerprint.rs` 的路径式元数据（本模块用同样风格的 dotted path）。
//!
//! # 位置信息从哪里来
//!
//! `serde_json` 只在**语法错误**上给出行/列；字段级错误需要自己找位置。这里用一个
//! 与 `serde_json` 结果解耦的轻量扫描器 [`JsonSpanIndex`] 记录每个 key path 的 key
//! 与 value 起点。它不重复解析值语义，只做结构扫描；扫描失败（理论上不会发生在
//! `serde_json` 已接受的文件上）时退化为 `1:1`，诊断本身仍然有效。
//!
//! # 严格范围
//!
//! 顶层已知键来自发布 schema 共用的设置元数据表，涵盖旧版输入和管理员策略。
//! 对权限策略、沙箱和 IDE、Git、审查设置启用嵌套未知字段检查；
//! 其它嵌套对象（例如 `hooks` 的事件名）保持开放，避免把合法的自定义键当成错误。
//!
//! 分层加载使用此校验；`SettingsManager` 仍保留宽松的反序列化行为。

use std::collections::{BTreeMap, HashSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use kiana_permissions::PermissionMode;
use serde_json::{Map, Value};

use crate::settings::deprecated;
use crate::settings::diagnostics::{
    HOOK_TRUST_INVALID, PLANNING_INVALID_VALUE, PLANNING_UNKNOWN_KEY,
};
use crate::settings::key_path::{child_key_path, index_key_path};
use crate::settings::planning::planning_schema;
use crate::settings::schema::{
    CredentialsSettings, FieldTypeSchema, HttpSettings, MAX_SAFE_INTEGER, is_hook_trust_hash,
};
use crate::settings::schema_meta::settings_schema_fields;
use crate::settings::validation_tips;

/// Diagnostic severity assigned by layer source, or warning for standalone validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    Warning,
    Error,
}

impl Severity {
    /// 稳定字符串（协议/报告用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// 诊断类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StrictDiagnosticKind {
    /// JSON 语法错误。
    ParseError,
    /// schema 里没有这个字段。
    UnknownField,
    /// 已弃用的键或值形状。
    DeprecatedKey,
    /// The environment selected a name absent from the profile catalog.
    UnknownProfile,
    /// A reserved key was ignored while resolving a profile.
    ProfileForbiddenKey,
    /// 字段类型不对（例如 `permissions` 写成数组）。
    InvalidType,
    /// 类型对但值不在允许集合里（例如 `transport: "ws"`）。
    InvalidValue,
    /// A policy layer contains field errors and was skipped during merging.
    LayerRejected,
}

impl StrictDiagnosticKind {
    /// 稳定字符串（事件/日志用）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ParseError => "parse-error",
            Self::UnknownField => "unknown-field",
            Self::DeprecatedKey => "deprecated-key",
            Self::UnknownProfile => "unknown-profile",
            Self::ProfileForbiddenKey => "profile-forbidden-key",
            Self::InvalidType => "invalid-type",
            Self::InvalidValue => "invalid-value",
            Self::LayerRejected => "layer-rejected",
        }
    }
}

/// 1-based source position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextPosition {
    pub line: usize,
    pub column: usize,
}

impl Default for TextPosition {
    fn default() -> Self {
        Self { line: 1, column: 1 }
    }
}

/// Inclusive source range. Identical endpoints mark a single position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextRange {
    pub start: TextPosition,
    pub end: TextPosition,
}

/// 一条严格诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrictDiagnostic {
    /// 出问题的文件。
    pub file: PathBuf,
    /// 1-based 行号；无法定位时为 1。
    pub line: usize,
    /// 1-based 列号；无法定位时为 1。
    pub column: usize,
    /// dotted key path；根/语法错误时为空。
    pub key_path: String,
    /// 诊断类别。
    pub kind: StrictDiagnosticKind,
    /// 面向用户的说明（不含 file/line 前缀）。
    pub message: String,
    pub severity: Severity,
    pub code: &'static str,
    pub suggestion: Option<String>,
    pub doc_link: Option<String>,
    pub range: Option<TextRange>,
}

impl StrictDiagnostic {
    pub(super) fn new(
        file: PathBuf,
        key_path: String,
        kind: StrictDiagnosticKind,
        message: String,
    ) -> Self {
        let tip = validation_tips::for_diagnostic(&key_path, kind);
        Self {
            file,
            line: 1,
            column: 1,
            key_path,
            kind,
            message,
            severity: Severity::Warning,
            code: kind.as_str(),
            suggestion: tip.suggestion.map(str::to_owned),
            doc_link: tip.doc_link.map(str::to_owned),
            range: None,
        }
    }

    pub(super) fn at(mut self, position: TextPosition) -> Self {
        self.line = position.line;
        self.column = position.column;
        self.range = Some(TextRange {
            start: position,
            end: position,
        });
        self
    }

    /// Render the diagnostic with its source line and a caret, when a range is available.
    pub fn format_with_source(&self, source: &str) -> String {
        let summary = self.to_string();
        let Some(range) = self.range else {
            return summary;
        };
        let TextPosition { line, column } = range.start;
        let Some(source_line) = source.lines().nth(line.saturating_sub(1)) else {
            return summary;
        };
        let gutter = line.to_string().len();
        let spaces = " ".repeat(column.saturating_sub(1));
        let width = if range.end.line == line {
            range.end.column.saturating_sub(column) + 1
        } else {
            1
        };
        let carets = "^".repeat(width);
        format!(
            "{summary}\n{:gutter$} |\n{line:>gutter$} | {source_line}\n{:gutter$} | {spaces}{carets}",
            "", ""
        )
    }
}

impl std::fmt::Display for StrictDiagnostic {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}:{}:{}: {}",
            self.file.display(),
            self.line,
            self.column,
            self.message
        )?;
        if !self.key_path.is_empty() {
            write!(formatter, " (at {})", self.key_path)?;
        }
        Ok(())
    }
}

/// 字段的 JSON 类型/取值约束。
#[derive(Debug, Clone, PartialEq)]
pub enum FieldKind {
    /// 任意值。
    Any,
    /// JSON 布尔。
    Bool,
    /// JSON 字符串。
    String,
    /// JSON 数字。
    Number,
    /// JSON 对象；配合 [`FieldSchema::fields`] 做逐键校验。
    Object,
    /// JSON 数组；配合 [`FieldSchema::items`] 做逐项校验。
    Array,
    /// 字符串或字符串数组。
    StringOrArray,
    /// 字符串或布尔。
    StringOrBool,
    /// 布尔 `true` 或字符串 `"disable"`。
    DisableFlag,
    /// 允许的字符串集合。
    Enum(&'static [&'static str]),
    /// Parse the permission mode, accepting the runtime aliases.
    PermissionMode,
    /// An object whose named fields are required.
    RequiredObject(&'static [&'static str]),
    /// A string-keyed record with a shared value schema.
    Record {
        items: Box<FieldSchema>,
        bracketed: bool,
    },
    /// An optional top-level settings map with per-entry validation.
    SettingsRecord(SettingsRecord),
    /// Alternatives for settings with more than one JSON shape.
    Union(Vec<FieldSchema>),
    /// Non-negative numbers.
    NonNegativeNumber,
    /// 非负整数。
    NonNegativeInteger,
    /// Non-negative integers representable exactly as JavaScript numbers.
    NonNegativeSafeInteger,
    /// A numeric literal or a set of numeric literals.
    NumberLiterals(&'static [f64]),
    /// A boolean literal.
    BoolLiteral(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsRecord {
    Env,
    Profiles,
}

impl SettingsRecord {
    const ALL: [Self; 2] = [Self::Env, Self::Profiles];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Env => "env",
            Self::Profiles => "profiles",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|record| record.key() == key)
    }

    fn entry_issue(self, key: &str, value: &Value) -> Option<ValidationIssue> {
        let expected = match self {
            Self::Env if key.is_empty() || key.contains(['=', '\0']) => {
                return Some(ValidationIssue::new(
                    StrictDiagnosticKind::InvalidValue,
                    "invalid environment variable name".to_owned(),
                ));
            }
            Self::Env if value.is_string() || value.is_boolean() || value.as_f64().is_some() => {
                return None;
            }
            Self::Profiles if value.is_object() => return None,
            Self::Env => "a string, number, or boolean",
            Self::Profiles => "an object",
        };
        Some(ValidationIssue::new(
            StrictDiagnosticKind::InvalidType,
            format!(
                "expected {expected}, but received {}",
                describe_value(value)
            ),
        ))
    }

    pub(super) fn normalize(self, value: Value) -> Option<Map<String, Value>> {
        let Value::Object(mut entries) = value else {
            return None;
        };
        entries.retain(|key, value| self.entry_issue(key, value).is_none());
        if self == Self::Env {
            for value in entries.values_mut() {
                if let Some(number) = value.as_f64() {
                    *value = Value::String(kiana_json::js_num::format_js_number(number));
                } else if let Some(boolean) = value.as_bool() {
                    *value = Value::String(boolean.to_string());
                }
            }
        }
        Some(entries)
    }
}

pub(super) fn is_settings_record_path(path: &str) -> bool {
    SettingsRecord::from_key(path.split('.').next().unwrap_or_default()).is_some()
}

/// 一个字段的 schema。
#[derive(Debug, Clone, PartialEq)]
pub struct FieldSchema {
    /// 类型约束。
    pub kind: FieldKind,
    /// 对象字段表（`FieldKind::Object` 时使用）。
    pub fields: BTreeMap<String, FieldSchema>,
    /// 数组元素 schema（`FieldKind::Array` 时使用）。
    pub items: Option<Box<FieldSchema>>,
    /// 对象是否允许 schema 之外的键。
    pub allow_unknown: bool,
    pub(super) constraint: Option<FieldConstraint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FieldConstraint {
    Nullable,
    IntegerRange(u64, u64),
}

impl FieldSchema {
    /// 接受任意值。
    pub fn any() -> Self {
        Self::leaf(FieldKind::Any)
    }

    /// JSON 布尔。
    pub fn boolean() -> Self {
        Self::leaf(FieldKind::Bool)
    }

    /// JSON 字符串。
    pub fn string() -> Self {
        Self::leaf(FieldKind::String)
    }

    pub(super) fn nullable_string() -> Self {
        Self {
            constraint: Some(FieldConstraint::Nullable),
            ..Self::string()
        }
    }

    /// JSON 数字。
    pub fn number() -> Self {
        Self::leaf(FieldKind::Number)
    }

    pub fn number_at_least_zero() -> Self {
        Self::leaf(FieldKind::NonNegativeNumber)
    }

    pub(super) fn non_negative_integer() -> Self {
        Self::leaf(FieldKind::NonNegativeInteger)
    }

    pub(super) fn bounded_integer((min, max): (u32, u32)) -> Self {
        Self {
            constraint: Some(FieldConstraint::IntegerRange(
                u64::from(min),
                u64::from(max),
            )),
            ..Self::number()
        }
    }

    pub(super) fn unsigned_integer(min: u64, max: u64) -> Self {
        Self {
            constraint: Some(FieldConstraint::IntegerRange(min, max)),
            ..Self::non_negative_integer()
        }
    }

    pub fn non_negative_safe_integer() -> Self {
        Self::leaf(FieldKind::NonNegativeSafeInteger)
    }

    pub fn number_literals(values: &'static [f64]) -> Self {
        Self::leaf(FieldKind::NumberLiterals(values))
    }

    pub fn bool_literal(value: bool) -> Self {
        Self::leaf(FieldKind::BoolLiteral(value))
    }

    /// 字符串或字符串数组。
    pub fn string_or_array() -> Self {
        Self::leaf(FieldKind::StringOrArray)
    }

    /// 字符串或布尔。
    pub fn string_or_bool() -> Self {
        Self::leaf(FieldKind::StringOrBool)
    }

    /// 布尔 `true` 或字符串 `"disable"`。
    pub fn disable_flag() -> Self {
        Self::leaf(FieldKind::DisableFlag)
    }

    /// 字符串枚举。
    pub fn enum_of(values: &'static [&'static str]) -> Self {
        Self::leaf(FieldKind::Enum(values))
    }

    pub fn union(alternatives: impl IntoIterator<Item = FieldSchema>) -> Self {
        Self::leaf(FieldKind::Union(alternatives.into_iter().collect()))
    }

    pub fn record(items: FieldSchema) -> Self {
        Self::leaf(FieldKind::Record {
            items: Box::new(items),
            bracketed: false,
        })
    }

    pub fn bracketed_record(items: FieldSchema) -> Self {
        Self::leaf(FieldKind::Record {
            items: Box::new(items),
            bracketed: true,
        })
    }

    pub(super) fn settings_record(record: SettingsRecord) -> Self {
        Self::leaf(FieldKind::SettingsRecord(record))
    }

    /// 对象；`fields` 之外出现未知键会被报告。
    pub fn object(fields: impl IntoIterator<Item = (&'static str, FieldSchema)>) -> Self {
        Self {
            kind: FieldKind::Object,
            fields: fields
                .into_iter()
                .map(|(key, schema)| (key.to_string(), schema))
                .collect(),
            items: None,
            allow_unknown: false,
            constraint: None,
        }
    }

    pub fn object_open(fields: impl IntoIterator<Item = (&'static str, FieldSchema)>) -> Self {
        Self {
            allow_unknown: true,
            ..Self::object(fields)
        }
    }

    pub fn object_with_required(
        fields: impl IntoIterator<Item = (&'static str, FieldSchema)>,
        required: &'static [&'static str],
    ) -> Self {
        Self {
            kind: FieldKind::RequiredObject(required),
            ..Self::object_open(fields)
        }
    }

    /// 对象，但接受任意未知键（例如 `hooks` 的事件名）。
    pub fn object_any() -> Self {
        Self::leaf(FieldKind::Object)
    }

    /// 数组。
    pub fn array(items: FieldSchema) -> Self {
        Self {
            kind: FieldKind::Array,
            fields: BTreeMap::new(),
            items: Some(Box::new(items)),
            allow_unknown: true,
            constraint: None,
        }
    }

    fn leaf(kind: FieldKind) -> Self {
        Self {
            kind,
            fields: BTreeMap::new(),
            items: None,
            allow_unknown: true,
            constraint: None,
        }
    }
}

/// settings + managed policy 的严格 schema。
///
/// 顶层键与发布 schema 共用设置元数据表。嵌套对象沿用各自的类型定义，
/// 权限和沙箱对象也会报告未知字段。
pub fn strict_settings_schema() -> FieldSchema {
    FieldSchema::object(
        settings_schema_fields()
            .iter()
            .map(|field| (field.key, field.strict_schema())),
    )
}

/// 渲染类型化设置使用的 JSON Schema。
pub(super) fn typed_field_json_schema(schema: &FieldSchema) -> Value {
    use serde_json::json;

    match schema.constraint {
        Some(FieldConstraint::Nullable) => return json!({"type": ["string", "null"]}),
        Some(FieldConstraint::IntegerRange(min, max)) => {
            return json!({"type": "integer", "minimum": min, "maximum": max});
        }
        None => {}
    }
    match &schema.kind {
        FieldKind::Bool => json!({"type": "boolean"}),
        FieldKind::String => json!({"type": "string"}),
        FieldKind::NonNegativeSafeInteger => {
            json!({"type": "integer", "minimum": 0, "maximum": MAX_SAFE_INTEGER})
        }
        FieldKind::Enum(values) => json!({"type": "string", "enum": values}),
        FieldKind::Array => json!({
            "type": "array",
            "items": typed_field_json_schema(schema.items.as_deref().expect("array items")),
        }),
        FieldKind::Object => {
            let mut object =
                json!({"type": "object", "additionalProperties": schema.allow_unknown});
            if !schema.fields.is_empty() {
                object["properties"] = Value::Object(
                    schema
                        .fields
                        .iter()
                        .map(|(key, child)| (key.clone(), typed_field_json_schema(child)))
                        .collect(),
                );
            }
            object
        }
        FieldKind::Record {
            items,
            bracketed: false,
        } => json!({
            "type": "object",
            "additionalProperties": typed_field_json_schema(items),
        }),
        FieldKind::Union(alternatives) => json!({
            "anyOf": alternatives.iter().map(typed_field_json_schema).collect::<Vec<_>>(),
        }),
        kind => unreachable!("unsupported schema kind for model and tool settings: {kind:?}"),
    }
}

pub(super) fn credentials_schema() -> FieldSchema {
    let mut schema = CredentialsSettings::schema();
    schema.allow_unknown = false;
    schema
}

pub(super) fn http_schema() -> FieldSchema {
    let mut schema = HttpSettings::schema();
    schema.allow_unknown = false;
    schema
}

pub(super) const PERMISSION_MODES: [PermissionMode; 5] = [
    PermissionMode::ReadOnly,
    PermissionMode::Workspace,
    PermissionMode::Default,
    PermissionMode::AcceptEdits,
    PermissionMode::BypassPermissions,
];

pub(super) fn permissions_schema(rule: FieldSchema) -> FieldSchema {
    FieldSchema::object([
        ("mode", FieldSchema::leaf(FieldKind::PermissionMode)),
        ("defaultMode", FieldSchema::leaf(FieldKind::PermissionMode)),
        ("rules", FieldSchema::array(rule)),
        ("allow", FieldSchema::array(FieldSchema::any())),
        ("deny", FieldSchema::array(FieldSchema::any())),
        ("ask", FieldSchema::array(FieldSchema::any())),
        ("addDirs", FieldSchema::array(FieldSchema::string())),
        ("workspaceRoots", FieldSchema::array(FieldSchema::string())),
        ("disableBypassPermissionsMode", FieldSchema::disable_flag()),
        (
            "disable_bypass_permissions_mode",
            FieldSchema::disable_flag(),
        ),
        (
            "additionalDirectories",
            FieldSchema::array(FieldSchema::string()),
        ),
        (
            "enabledMcpjsonServers",
            FieldSchema::array(FieldSchema::string()),
        ),
        (
            "disabledMcpjsonServers",
            FieldSchema::array(FieldSchema::string()),
        ),
        // managed policy 键同样可以写在 `permissions` 里（`layers.rs` 的
        // `PolicySettings::from_value` 会同时查两处）。
        ("allowedMcpServers", FieldSchema::array(FieldSchema::any())),
        (
            "allowed_mcp_servers",
            FieldSchema::array(FieldSchema::any()),
        ),
        ("deniedMcpServers", FieldSchema::array(FieldSchema::any())),
        ("denied_mcp_servers", FieldSchema::array(FieldSchema::any())),
        (
            "allowManagedPermissionRulesOnly",
            FieldSchema::disable_flag(),
        ),
        (
            "allow_managed_permission_rules_only",
            FieldSchema::disable_flag(),
        ),
        ("allowManagedHooksOnly", FieldSchema::disable_flag()),
        ("allow_managed_hooks_only", FieldSchema::disable_flag()),
    ])
}

/// 管理员策略的严格校验需要识别工作区边界键，同时保持发布 schema 的字节稳定。
pub(super) fn strict_permissions_schema() -> FieldSchema {
    let mut schema = permissions_schema(permission_rule_schema());
    schema.fields.insert(
        "enableAllProjectMcpServers".to_owned(),
        FieldSchema::boolean(),
    );
    for key in [
        "blockReadsOutsideWorkingDirectories",
        "block_reads_outside_working_directories",
        "blockWritesOutsideWorkingDirectories",
        "block_writes_outside_working_directories",
        "denyInsteadOfPrompting",
        "deny_instead_of_prompting",
    ] {
        schema
            .fields
            .insert(key.to_owned(), FieldSchema::string_or_bool());
    }
    schema
}

pub(super) fn continuity_schema() -> FieldSchema {
    FieldSchema::union([
        FieldSchema::boolean(),
        FieldSchema::object_open([
            ("enabled", FieldSchema::boolean()),
            ("dir", FieldSchema::string()),
            ("execution", FieldSchema::boolean()),
            ("checkpoints", FieldSchema::boolean()),
            ("checkpointRetention", checkpoint_retention_schema()),
            ("background", FieldSchema::boolean()),
            ("work", FieldSchema::boolean()),
            ("acceptance", FieldSchema::boolean()),
        ]),
    ])
}

pub(super) fn checkpoint_retention_schema() -> FieldSchema {
    FieldSchema::object_open([
        (
            "retentionDays",
            FieldSchema::unsigned_integer(0, u64::from(u32::MAX)),
        ),
        ("maxBytes", FieldSchema::unsigned_integer(1, u64::MAX)),
        (
            "maxCheckpointsPerSession",
            FieldSchema::unsigned_integer(0, u64::from(u32::MAX)),
        ),
    ])
}

pub(super) fn cron_schema() -> FieldSchema {
    FieldSchema::union([
        FieldSchema::boolean(),
        FieldSchema::object_open([
            ("enabled", FieldSchema::boolean()),
            ("dir", FieldSchema::string()),
            ("intervalSecs", FieldSchema::number()),
        ]),
    ])
}

pub(super) fn permission_rule_schema() -> FieldSchema {
    FieldSchema::object([
        ("tool", FieldSchema::string()),
        ("command", FieldSchema::string_or_array()),
        ("path", FieldSchema::string()),
        ("glob", FieldSchema::string()),
        ("domain", FieldSchema::string()),
        // 「总是允许这条精确命令」：完整 argv（可执行文件 + 全部参数）。
        ("argv", FieldSchema::array(FieldSchema::string())),
        // 与 `rule_from_settings_value` 保持一致：路径规则可以限定动作。
        ("actions", FieldSchema::array(FieldSchema::string())),
        ("pattern", FieldSchema::string()),
        ("decision", FieldSchema::enum_of(&["allow", "ask", "deny"])),
        ("reason", FieldSchema::string()),
        ("exact", FieldSchema::boolean()),
        ("wildcard", FieldSchema::boolean()),
        // 审批生成的规则：`approved` 标记来源，`origin` 区分内建/自定义工具。
        ("approved", FieldSchema::boolean()),
        ("origin", FieldSchema::enum_of(&["builtin", "custom"])),
    ])
}

/// 对已经解析好的 settings 值做严格校验。
pub fn validate_strict_settings(
    file: &Path,
    text: &str,
    value: &Value,
    schema: &FieldSchema,
) -> Vec<StrictDiagnostic> {
    let spans = JsonSpanIndex::build(text);
    let mut diagnostics = Vec::new();
    let mut planning_keys = HashSet::new();
    let _: ControlFlow<()> = visit_issues(
        value,
        schema,
        "",
        ValidationMode::Strict,
        &mut |path, issue| {
            let diagnostic = diagnostic_at(file, &spans, path, issue);
            if !matches!(
                diagnostic.code,
                PLANNING_INVALID_VALUE | PLANNING_UNKNOWN_KEY
            ) || planning_keys.insert(diagnostic.key_path.clone())
            {
                diagnostics.push(diagnostic);
            }
            ControlFlow::Continue(())
        },
    );
    if schema.fields.contains_key("tools")
        && let Some(tools) = value.get("tools")
        && let Some((key, patch)) = ["apply_patch", "applyPatch"]
            .into_iter()
            .find_map(|key| tools.get(key).map(|patch| (key, patch)))
        && patch.get("freeform").and_then(Value::as_bool) == Some(true)
    {
        let path = format!("tools.{key}.freeform");
        let issue = ValidationIssue::new(
            StrictDiagnosticKind::InvalidValue,
            "freeform is not yet supported for apply_patch".into(),
        );
        let mut diagnostic = diagnostic_at(file, &spans, &path, issue);
        diagnostic.code = APPLY_PATCH_FREEFORM_UNSUPPORTED;
        diagnostics.push(diagnostic);
    }
    diagnostics
}

/// Check typed model and tool settings in layers that otherwise accept arbitrary keys.
pub(super) fn validate_model_and_tool_settings(
    file: &Path,
    text: &str,
    value: &Value,
) -> Vec<StrictDiagnostic> {
    use super::schema::schema_meta::MODEL_AND_TOOL_SETTINGS;

    let fields = MODEL_AND_TOOL_SETTINGS
        .iter()
        .filter(|field| value.get(field.key).is_some())
        .map(|field| (field.key, field.strict_schema()))
        .collect::<Vec<_>>();
    if fields.is_empty() {
        return Vec::new();
    }
    validate_strict_settings(file, text, value, &FieldSchema::object_open(fields))
}

pub(super) const APPLY_PATCH_FREEFORM_UNSUPPORTED: &str = "apply-patch-freeform-unsupported";

/// 宽松层也检查计划设置，保留同一份 schema 和诊断文案。
pub(super) fn validate_planning_settings(
    file: &Path,
    text: &str,
    value: &Value,
) -> Vec<StrictDiagnostic> {
    if value.get("planning").is_none() {
        return Vec::new();
    }
    let schema = FieldSchema::object_open([("planning", planning_schema())]);
    validate_strict_settings(file, text, value, &schema)
}

/// 宽松层同样检查信任数组，保留非法条目的位置。
pub(super) fn validate_hook_trust(file: &Path, text: &str, value: &Value) -> Vec<StrictDiagnostic> {
    if value.get("hookTrust").is_none() {
        return Vec::new();
    }
    let schema =
        FieldSchema::object_open([("hookTrust", FieldSchema::array(FieldSchema::string()))]);
    validate_strict_settings(file, text, value, &schema)
}

/// Validate the settings records even on otherwise lenient layer entry points.
pub(super) fn validate_settings_records(
    file: &Path,
    text: &str,
    value: &Value,
) -> Vec<StrictDiagnostic> {
    let mut diagnostics = Vec::new();
    let mut spans = None;
    for record in SettingsRecord::ALL {
        let key = record.key();
        let Some(value) = value.get(key) else {
            continue;
        };
        let spans = spans.get_or_insert_with(|| JsonSpanIndex::build(text));
        let _: ControlFlow<()> = visit_issues(
            value,
            &FieldSchema::settings_record(record),
            key,
            ValidationMode::Strict,
            &mut |path, issue| {
                diagnostics.push(diagnostic_at(file, spans, path, issue));
                ControlFlow::Continue(())
            },
        );
    }
    diagnostics
}

/// 从原始 JSON 文本解析并校验 settings。
///
/// 语法错误返回 `Err`（带 `serde_json` 的 1-based 行列）；语法正确但字段有问题时返回
/// `Ok((value, diagnostics))`，调用方决定是警告还是拒绝加载。
pub fn parse_strict_settings(
    file: &Path,
    text: &str,
    schema: &FieldSchema,
) -> Result<(Value, Vec<StrictDiagnostic>), Box<StrictDiagnostic>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value = serde_json::from_str(text).map_err(|error| {
        let diagnostic = StrictDiagnostic::new(
            file.to_path_buf(),
            String::new(),
            StrictDiagnosticKind::ParseError,
            format!("invalid JSON: {error}"),
        )
        .at(TextPosition {
            line: error.line().max(1),
            column: error.column().max(1),
        });
        Box::new(diagnostic)
    })?;
    let diagnostics = validate_strict_settings(file, text, &value, schema);
    Ok((value, diagnostics))
}

pub(super) fn validate_known_schema(
    value: &Value,
    schema: &FieldSchema,
) -> Result<(), (String, String)> {
    validate_schema(value, schema, "", ValidationMode::Known)
}

pub(super) fn validate_closed_schema(
    value: &Value,
    schema: &FieldSchema,
    path: &str,
) -> Result<(), (String, String)> {
    validate_schema(value, schema, path, ValidationMode::Strict)
}

fn validate_schema(
    value: &Value,
    schema: &FieldSchema,
    path: &str,
    mode: ValidationMode,
) -> Result<(), (String, String)> {
    match visit_issues(value, schema, path, mode, &mut |path, issue| {
        ControlFlow::Break((path.to_owned(), issue.message))
    }) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(error) => Err(error),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ValidationMode {
    Known,
    Strict,
}

impl ValidationMode {
    fn child(self, parent: &str, key: &str) -> String {
        match self {
            Self::Strict => child_key_path(parent, key),
            Self::Known if parent.is_empty() => key.to_owned(),
            Self::Known => format!("{parent}.{key}"),
        }
    }

    fn index(self, parent: &str, index: usize) -> String {
        match self {
            Self::Strict => index_key_path(parent, index),
            Self::Known => format!("{parent}[{index}]"),
        }
    }

    fn record_key(self, parent: &str, key: &str, bracketed: bool) -> String {
        if self == Self::Known && bracketed {
            format!(r#"{parent}["{key}"]"#)
        } else {
            self.child(parent, key)
        }
    }
}

struct ValidationIssue {
    kind: StrictDiagnosticKind,
    message: String,
    suggestion: Option<String>,
}

impl ValidationIssue {
    fn new(kind: StrictDiagnosticKind, message: String) -> Self {
        Self {
            kind,
            message,
            suggestion: None,
        }
    }

    fn enum_value(allowed: &[&str]) -> Self {
        let options = allowed
            .iter()
            .map(|candidate| format!(r#""{candidate}""#))
            .collect::<Vec<_>>()
            .join(", ");
        Self {
            kind: StrictDiagnosticKind::InvalidValue,
            message: format!("invalid value, expected one of {options}"),
            suggestion: Some(format!("expected one of {options}")),
        }
    }

    fn deprecated_key(key: &deprecated::DeprecatedKey) -> Self {
        Self {
            kind: StrictDiagnosticKind::DeprecatedKey,
            message: format!("`{}` is deprecated. {}", key.path, key.note),
            suggestion: Some(key.replacement.to_owned()),
        }
    }
}

fn visit_issues<B>(
    value: &Value,
    schema: &FieldSchema,
    path: &str,
    mode: ValidationMode,
    report: &mut dyn FnMut(&str, ValidationIssue) -> ControlFlow<B>,
) -> ControlFlow<B> {
    if !matches_kind(schema, value) {
        return report(
            path,
            ValidationIssue::new(
                StrictDiagnosticKind::InvalidType,
                format!(
                    "expected {}, but received {}",
                    expected_type(schema),
                    describe_value(value)
                ),
            ),
        );
    }

    match (&schema.kind, value) {
        (FieldKind::Object | FieldKind::RequiredObject(_), Value::Object(object)) => {
            if let FieldKind::RequiredObject(required) = schema.kind {
                for key in required.iter().filter(|key| !object.contains_key(**key)) {
                    report(
                        path,
                        ValidationIssue::new(
                            StrictDiagnosticKind::InvalidValue,
                            format!(r#"missing "{key}""#),
                        ),
                    )?;
                }
            }
            for (key, child_value) in object {
                let child_path = mode.child(path, key);
                if mode == ValidationMode::Strict
                    && let Some(deprecated_key) = deprecated::lookup(&child_path, child_value)
                {
                    report(&child_path, ValidationIssue::deprecated_key(deprecated_key))?;
                    visit_issues(
                        child_value,
                        &deprecated_key.input_schema(),
                        &child_path,
                        mode,
                        report,
                    )?;
                } else if let Some(child_schema) = schema.fields.get(key) {
                    visit_issues(child_value, child_schema, &child_path, mode, report)?;
                } else if !schema.allow_unknown && mode == ValidationMode::Strict {
                    report(
                        &child_path,
                        ValidationIssue {
                            kind: StrictDiagnosticKind::UnknownField,
                            message: format!(r#"unknown field "{key}""#),
                            suggestion: suggest_nearest_key(
                                key,
                                schema.fields.keys().map(String::as_str),
                            )
                            .map(str::to_owned),
                        },
                    )?;
                }
            }
        }
        (FieldKind::Record { items, bracketed }, Value::Object(object)) => {
            for (key, item) in object {
                // TypeBox matches record keys with `^.*$`. Line terminators are outside
                // that pattern and their values remain unconstrained.
                if key
                    .chars()
                    .any(|character| matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
                {
                    continue;
                }
                visit_issues(
                    item,
                    items,
                    &mode.record_key(path, key, *bracketed),
                    mode,
                    report,
                )?;
            }
        }
        (FieldKind::SettingsRecord(record), Value::Object(object)) => {
            for (key, value) in object {
                let entry_path = mode.child(path, key);
                if let Some(issue) = record.entry_issue(key, value) {
                    report(&entry_path, issue)?;
                } else if *record == SettingsRecord::Profiles && mode == ValidationMode::Strict {
                    visit_profile_deprecated_keys(value, &entry_path, report)?;
                }
            }
        }
        (FieldKind::Array, Value::Array(items)) => {
            if let Some(item_schema) = &schema.items {
                for (index, item) in items.iter().enumerate() {
                    let item_path = mode.index(path, index);
                    if path == "hookTrust"
                        && item.as_str().is_some_and(|hash| !is_hook_trust_hash(hash))
                    {
                        report(
                            &item_path,
                            ValidationIssue::new(
                                StrictDiagnosticKind::InvalidValue,
                                "expected a 64-character lowercase SHA-256 hash".to_owned(),
                            ),
                        )?;
                    } else {
                        visit_issues(item, item_schema, &item_path, mode, report)?;
                    }
                }
            }
        }
        (FieldKind::Union(alternatives), _) => {
            let mut matching = alternatives
                .iter()
                .filter(|alternative| matches_kind(alternative, value));
            let first = matching
                .next()
                .expect("the union matches at least one type");
            if matching.clone().next().is_some() {
                let valid = std::iter::once(first).chain(matching).any(|alternative| {
                    visit_issues(value, alternative, path, mode, &mut |_, _| {
                        ControlFlow::Break(())
                    })
                    .is_continue()
                });
                if valid {
                    return ControlFlow::Continue(());
                }
            }
            return visit_issues(value, first, path, mode, report);
        }
        (FieldKind::Enum(allowed), Value::String(text)) if !allowed.contains(&text.as_str()) => {
            return report(path, ValidationIssue::enum_value(allowed));
        }
        (FieldKind::PermissionMode, Value::String(text))
            if PermissionMode::parse(text).is_none() =>
        {
            let allowed = PERMISSION_MODES.map(PermissionMode::as_str);
            return report(path, ValidationIssue::enum_value(&allowed));
        }
        _ => {
            if let Some(expected) = invalid_value_expectation(schema, value) {
                return report(
                    path,
                    ValidationIssue::new(StrictDiagnosticKind::InvalidValue, expected),
                );
            }
        }
    }
    ControlFlow::Continue(())
}

fn visit_profile_deprecated_keys<B>(
    profile: &Value,
    path: &str,
    report: &mut dyn FnMut(&str, ValidationIssue) -> ControlFlow<B>,
) -> ControlFlow<B> {
    // Profiles retain open setting bodies. Check the legacy registry paths without
    // enabling unknown-field validation for other entries.
    for key in deprecated::DEPRECATED_KEYS {
        let relative_path = key.path;
        let value = relative_path
            .split('.')
            .try_fold(profile, |value, segment| value.get(segment));
        if let Some(value) = value
            && let Some(key) = deprecated::lookup(relative_path, value)
        {
            report(
                &format!("{path}.{relative_path}"),
                ValidationIssue::deprecated_key(key),
            )?;
        }
    }
    ControlFlow::Continue(())
}

fn matches_kind(schema: &FieldSchema, value: &Value) -> bool {
    if schema.constraint == Some(FieldConstraint::Nullable) && value.is_null() {
        return true;
    }
    match &schema.kind {
        FieldKind::Any => true,
        FieldKind::Bool | FieldKind::BoolLiteral(_) => value.is_boolean(),
        FieldKind::String | FieldKind::Enum(_) | FieldKind::PermissionMode => value.is_string(),
        FieldKind::Number
        | FieldKind::NonNegativeNumber
        | FieldKind::NonNegativeInteger
        | FieldKind::NonNegativeSafeInteger
        | FieldKind::NumberLiterals(_) => value.is_number(),
        FieldKind::Object | FieldKind::RequiredObject(_) | FieldKind::Record { .. } => {
            value.is_object()
        }
        FieldKind::SettingsRecord(_) => value.is_object() || value.is_null(),
        FieldKind::Array => value.is_array(),
        FieldKind::StringOrArray => match value {
            Value::String(_) => true,
            Value::Array(items) => items.iter().all(Value::is_string),
            _ => false,
        },
        FieldKind::StringOrBool => value.is_string() || value.is_boolean(),
        FieldKind::DisableFlag => {
            value.is_boolean()
                || value.as_str().is_some_and(|text| {
                    text.eq_ignore_ascii_case("disable") || text.eq_ignore_ascii_case("true")
                })
        }
        FieldKind::Union(alternatives) => alternatives
            .iter()
            .any(|alternative| matches_kind(alternative, value)),
    }
}

fn invalid_value_expectation(schema: &FieldSchema, value: &Value) -> Option<String> {
    if let Some(FieldConstraint::IntegerRange(min, max)) = schema.constraint {
        let in_range = if schema.kind == FieldKind::NonNegativeInteger {
            value
                .as_u64()
                .is_some_and(|number| (min..=max).contains(&number))
        } else {
            value.as_f64().is_some_and(|number| {
                number.fract() == 0.0 && (min as f64..=max as f64).contains(&number)
            })
        };
        return (!in_range).then(|| format!("expected an integer between {min} and {max}"));
    }
    match &schema.kind {
        FieldKind::NonNegativeNumber if value.as_f64().is_some_and(|number| number < 0.0) => {
            Some("expected a number >= 0".to_owned())
        }
        FieldKind::NonNegativeInteger
            if !value
                .as_f64()
                .is_some_and(|number| number >= 0.0 && number.fract() == 0.0) =>
        {
            Some("expected a non-negative integer".to_owned())
        }
        FieldKind::NonNegativeSafeInteger
            if !value.as_f64().is_some_and(|number| {
                number.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER).contains(&number)
            }) =>
        {
            Some("expected a non-negative safe integer".to_owned())
        }
        FieldKind::NumberLiterals(allowed)
            if !value
                .as_f64()
                .is_some_and(|number| allowed.contains(&number)) =>
        {
            let literals = allowed
                .iter()
                .map(|number| number.to_string())
                .collect::<Vec<_>>()
                .join(" or ");
            Some(format!("expected {literals}"))
        }
        FieldKind::BoolLiteral(allowed) if value.as_bool() != Some(*allowed) => {
            Some(format!("expected {allowed}"))
        }
        _ => None,
    }
}

fn expected_type(schema: &FieldSchema) -> String {
    if schema.constraint == Some(FieldConstraint::Nullable) {
        return "string or null".to_owned();
    }
    match &schema.kind {
        FieldKind::Any => "any value".to_owned(),
        FieldKind::Bool | FieldKind::BoolLiteral(_) => "boolean".to_owned(),
        FieldKind::String | FieldKind::Enum(_) | FieldKind::PermissionMode => "String".to_owned(),
        FieldKind::Number
        | FieldKind::NonNegativeNumber
        | FieldKind::NonNegativeInteger
        | FieldKind::NonNegativeSafeInteger
        | FieldKind::NumberLiterals(_) => "number".to_owned(),
        FieldKind::Object
        | FieldKind::RequiredObject(_)
        | FieldKind::Record { .. }
        | FieldKind::SettingsRecord(_) => "object".to_owned(),
        FieldKind::Array => "array".to_owned(),
        FieldKind::StringOrArray => "string or array of strings".to_owned(),
        FieldKind::StringOrBool => "string or boolean".to_owned(),
        FieldKind::DisableFlag => "boolean, \"true\", or \"disable\"".to_owned(),
        FieldKind::Union(alternatives) => alternatives
            .iter()
            .map(expected_type)
            .collect::<Vec<_>>()
            .join(" or "),
    }
}

fn describe_value(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Find the closest key after ASCII case folding, with bytewise ties broken by key.
pub fn suggest_nearest_key<'a>(
    key: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let key: Vec<_> = key
        .chars()
        .map(|character| character.to_ascii_lowercase())
        .collect();
    candidates
        .into_iter()
        .filter(|candidate| key.len().abs_diff(candidate.chars().count()) <= 2)
        .map(|candidate| (levenshtein(&key, candidate), candidate))
        .filter(|(distance, _)| *distance <= 2)
        .min()
        .map(|(_, candidate)| candidate)
}

fn levenshtein(key: &[char], candidate: &str) -> usize {
    let mut row: Vec<_> = (0..=key.len()).collect();
    for (index, character) in candidate.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = index + 1;
        for (column, key_character) in key.iter().enumerate() {
            let above = row[column + 1];
            let substitution = usize::from(*key_character != character.to_ascii_lowercase());
            row[column + 1] = (row[column] + 1)
                .min(above + 1)
                .min(diagonal + substitution);
            diagonal = above;
        }
    }
    row[key.len()]
}

fn diagnostic_at(
    file: &Path,
    spans: &JsonSpanIndex,
    path: &str,
    issue: ValidationIssue,
) -> StrictDiagnostic {
    let mut diagnostic = StrictDiagnostic::new(
        file.to_path_buf(),
        path.to_owned(),
        issue.kind,
        issue.message,
    );
    if let Some(span) = spans.location(path) {
        let position = if matches!(
            issue.kind,
            StrictDiagnosticKind::UnknownField | StrictDiagnosticKind::DeprecatedKey
        ) || (issue.kind == StrictDiagnosticKind::InvalidValue
            && path.starts_with("env."))
        {
            span.key
        } else {
            span.value
        };
        diagnostic = diagnostic.at(position);
    }
    if issue.suggestion.is_some() {
        diagnostic.suggestion = issue.suggestion;
    }
    if is_hook_trust_path(path) {
        diagnostic.code = HOOK_TRUST_INVALID;
    }
    if path == "planning" || path.starts_with("planning.") {
        match issue.kind {
            StrictDiagnosticKind::UnknownField => diagnostic.code = PLANNING_UNKNOWN_KEY,
            StrictDiagnosticKind::InvalidType | StrictDiagnosticKind::InvalidValue => {
                diagnostic.code = PLANNING_INVALID_VALUE;
                // 列表整体回退，多个非法元素只报告一次，保留首个元素的定位。
                if let Some((key, _)) = path.rsplit_once('.')
                    && matches!(
                        key,
                        "planning.readOnlyShell.allow" | "planning.readOnlyShell.deny"
                    )
                {
                    diagnostic.key_path = key.to_owned();
                }
            }
            _ => return diagnostic,
        }
        diagnostic.message = format!("{}: {}", diagnostic.key_path, diagnostic.message);
    }
    diagnostic
}

pub(super) fn is_hook_trust_path(path: &str) -> bool {
    path == "hookTrust" || path.starts_with("hookTrust.")
}

/// 一个 key path 的 key 起点与 value 起点。
#[derive(Debug, Clone, Copy, Default)]
struct Span {
    key: TextPosition,
    value: TextPosition,
}

/// 轻量 JSON 结构扫描：只记录每个 key path 的 key 与 value 起点，不理解值语义。
struct JsonSpanIndex {
    spans: BTreeMap<String, Span>,
}

impl JsonSpanIndex {
    fn build(text: &str) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut scanner = Scanner::new(text);
        let mut spans = BTreeMap::new();
        if scanner.skip_value("", &mut spans, 0).is_none() {
            // serde_json 已经接受这份文本，理论上不会走到这里；退化为 1:1 而不是丢诊断。
            return Self {
                spans: BTreeMap::new(),
            };
        }
        Self { spans }
    }

    fn location(&self, path: &str) -> Option<Span> {
        self.spans.get(path).copied()
    }
}

struct Scanner {
    characters: Vec<char>,
    index: usize,
    line: usize,
    column: usize,
}

impl Scanner {
    fn new(text: &str) -> Self {
        Self {
            characters: text.chars().collect(),
            index: 0,
            line: 1,
            column: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.characters.get(self.index).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.index += 1;
        if character == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(character)
    }

    fn location(&self) -> TextPosition {
        TextPosition {
            line: self.line,
            column: self.column,
        }
    }

    fn skip_whitespace(&mut self) {
        while self
            .peek()
            .is_some_and(|character| character.is_whitespace())
        {
            self.bump();
        }
    }

    /// 跳过任意 JSON 值，同时记录 `path` 的 value 起点和所有子路径的起点。
    fn skip_value(
        &mut self,
        path: &str,
        spans: &mut BTreeMap<String, Span>,
        depth: usize,
    ) -> Option<()> {
        self.skip_whitespace();
        spans.entry(path.to_string()).or_default().value = self.location();
        match self.peek()? {
            // The lenient parser accepts deeper values than serde_json. Skip deeply
            // nested containers iteratively so they do not exhaust the diagnostic stack.
            '{' | '[' if depth >= 128 => self.skip_deep_container(),
            '"' => {
                self.parse_string()?;
                Some(())
            }
            '{' => {
                self.bump();
                self.skip_whitespace();
                if self.peek() == Some('}') {
                    self.bump();
                    return Some(());
                }
                loop {
                    self.skip_whitespace();
                    let key_location = self.location();
                    let key = self.parse_string()?;
                    self.skip_whitespace();
                    if self.bump()? != ':' {
                        return None;
                    }
                    let child = child_key_path(path, &key);
                    spans.entry(child.clone()).or_default().key = key_location;
                    self.skip_value(&child, spans, depth + 1)?;
                    self.skip_whitespace();
                    match self.bump()? {
                        ',' => continue,
                        '}' => return Some(()),
                        _ => return None,
                    }
                }
            }
            '[' => {
                self.bump();
                self.skip_whitespace();
                if self.peek() == Some(']') {
                    self.bump();
                    return Some(());
                }
                let mut index = 0usize;
                loop {
                    let child = index_key_path(path, index);
                    self.skip_value(&child, spans, depth + 1)?;
                    index += 1;
                    self.skip_whitespace();
                    match self.bump()? {
                        ',' => continue,
                        ']' => return Some(()),
                        _ => return None,
                    }
                }
            }
            't' => self.skip_literal("true"),
            'f' => self.skip_literal("false"),
            'n' => self.skip_literal("null"),
            _ => {
                while self.peek().is_some_and(|character| {
                    character.is_ascii_digit() || "+-.eE".contains(character)
                }) {
                    self.bump();
                }
                Some(())
            }
        }
    }

    fn skip_deep_container(&mut self) -> Option<()> {
        let mut depth = 0;
        loop {
            match self.bump()? {
                '{' | '[' => depth += 1,
                '}' | ']' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(());
                    }
                }
                '"' => loop {
                    match self.bump()? {
                        '"' => break,
                        '\\' => {
                            self.bump()?;
                        }
                        _ => {}
                    }
                },
                _ => {}
            }
        }
    }

    fn skip_literal(&mut self, literal: &str) -> Option<()> {
        for expected in literal.chars() {
            if self.bump()? != expected {
                return None;
            }
        }
        Some(())
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.peek()? != '"' {
            return None;
        }
        self.bump();
        let mut output = String::new();
        loop {
            match self.bump()? {
                '"' => return Some(output),
                '\\' => match self.bump()? {
                    '"' => output.push('"'),
                    '\\' => output.push('\\'),
                    '/' => output.push('/'),
                    'b' => output.push('\u{0008}'),
                    'f' => output.push('\u{000C}'),
                    'n' => output.push('\n'),
                    'r' => output.push('\r'),
                    't' => output.push('\t'),
                    'u' => {
                        let first = self.read_hex4()?;
                        let code = if (0xD800..=0xDBFF).contains(&first) {
                            // 配对代理项；不配对时用 U+FFFD 占位（只需定位，不需要逐字还原）。
                            if self.peek() == Some('\\')
                                && self.characters.get(self.index + 1) == Some(&'u')
                            {
                                self.bump();
                                self.bump();
                                let second = self.read_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&second) {
                                    0x1_0000
                                        + ((first as u32 - 0xD800) << 10)
                                        + (second as u32 - 0xDC00)
                                } else {
                                    0xFFFD
                                }
                            } else {
                                0xFFFD
                            }
                        } else if (0xDC00..=0xDFFF).contains(&first) {
                            0xFFFD
                        } else {
                            first as u32
                        };
                        output.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                    }
                    _ => return None,
                },
                character => output.push(character),
            }
        }
    }

    fn read_hex4(&mut self) -> Option<u16> {
        let mut value = 0u16;
        for _ in 0..4 {
            let digit = self.bump()?.to_digit(16)?;
            value = value.checked_mul(16)?.checked_add(digit as u16)?;
        }
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn diagnostics(text: &str) -> Vec<StrictDiagnostic> {
        let schema = strict_settings_schema();
        let (_, diagnostics) =
            parse_strict_settings(Path::new("managed.json"), text, &schema).expect("valid JSON");
        diagnostics
    }

    #[test]
    fn reports_unknown_field_with_line_column_and_key_path() {
        let text =
            "{\n  \"permissions\": {\n    \"mode\": \"default\",\n    \"allowed\": []\n  }\n}";
        let diagnostics = diagnostics(text);
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.kind, StrictDiagnosticKind::UnknownField);
        assert_eq!(diagnostic.key_path, "permissions.allowed");
        assert_eq!(diagnostic.line, 4);
        assert_eq!(diagnostic.column, 5);
        assert!(diagnostic.message.contains("allowed"));
    }

    #[test]
    fn reports_type_error_at_the_value_position() {
        let text = "{\n  \"permissions\": []\n}";
        let diagnostics = diagnostics(text);
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        assert_eq!(diagnostic.kind, StrictDiagnosticKind::InvalidType);
        assert_eq!(diagnostic.key_path, "permissions");
        assert_eq!(diagnostic.line, 2);
        assert_eq!(diagnostic.column, 18);
        assert_eq!(diagnostic.message, "expected object, but received array");
    }

    #[test]
    fn locates_fields_after_deep_lenient_values() {
        let text = format!(
            r#"{{"unknown":{}"escaped\" ] }} ["{}, "theme":7}}"#,
            "[{\"nested\":".repeat(512),
            "}]".repeat(512),
        );
        let value = kiana_json::js_parse::parse(&text).expect("valid lenient JSON");
        let diagnostics = validate_strict_settings(
            Path::new("settings.json"),
            &text,
            &value,
            &strict_settings_schema(),
        );
        assert_eq!(diagnostics.len(), 2);
        let type_error = &diagnostics[1];
        assert_eq!(type_error.key_path, "theme");
        assert_eq!(type_error.column, text.find('7').unwrap() + 1);
    }

    #[test]
    fn reports_invalid_enum_value_and_nested_unknown_rule_field() {
        let text = r#"{
  "permissions": {
    "rules": [
      {"tool": "bash", "decision": "sometimes", "exactt": true}
    ]
  }
}"#;
        let diagnostics = diagnostics(text);
        assert_eq!(diagnostics.len(), 2);
        assert!(diagnostics.iter().any(|diagnostic| diagnostic.kind
            == StrictDiagnosticKind::UnknownField
            && diagnostic.key_path == "permissions.rules.0.exactt"));
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic.kind == StrictDiagnosticKind::InvalidValue
                && diagnostic.key_path == "permissions.rules.0.decision"
        }));
    }

    #[test]
    fn policy_keys_are_type_checked() {
        let text = r#"{"allowManagedPermissionRulesOnly": "yes"}"#;
        let diagnostics = diagnostics(text);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].kind, StrictDiagnosticKind::InvalidType);
        assert_eq!(diagnostics[0].key_path, "allowManagedPermissionRulesOnly");
    }

    #[test]
    fn legacy_settings_fields_are_not_unknown() {
        let text = r#"{
  "theme": "dark",
  "lastChangelogVersion": "1.0.0",
  "compaction": {"enabled": true, "reserveTokens": 100},
  "hooks": {"PreToolUse": [{"matcher": "bash", "hooks": [{"type": "command"}]}]}
}"#;
        assert!(diagnostics(text).is_empty());
    }

    #[test]
    fn syntax_errors_carry_one_based_line_and_column() {
        let schema = strict_settings_schema();
        let error = parse_strict_settings(Path::new("managed.json"), "{\n  \"x\": }", &schema)
            .expect_err("syntax error");
        assert_eq!(error.kind, StrictDiagnosticKind::ParseError);
        assert_eq!(error.line, 2);
        assert!(error.column > 1);
    }

    #[test]
    fn escaped_keys_are_located_through_the_escaped_path() {
        let text = r#"{"a.b": 1}"#;
        let schema = FieldSchema::object([]);
        let value: Value = serde_json::from_str(text).expect("json");
        let diagnostics =
            validate_strict_settings(Path::new("managed.json"), text, &value, &schema);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].key_path, "a\\.b");
        assert_eq!(diagnostics[0].column, 2);
    }

    #[test]
    fn nested_policy_keys_and_extra_sections_are_not_unknown_fields() {
        let value = json!({
            "permissions": {
                "allowedMcpServers": ["docs"],
                "deniedMcpServers": [{"server_name": "evil"}],
                "allowManagedPermissionRulesOnly": true,
                "allow_managed_hooks_only": "disable",
                "disableBypassPermissionsMode": "true"
            },
            "allowedMcpServers": ["docs"],
            "disableBypassPermissionsMode": "disable",
            "continuity": {"enabled": true},
            "cron": {"enabled": true, "intervalSecs": 30}
        });
        let text = serde_json::to_string(&value).expect("json");
        let schema = strict_settings_schema();
        let (_, diagnostics) =
            parse_strict_settings(Path::new("managed.json"), &text, &schema).expect("valid");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn valid_policy_document_has_no_diagnostics() {
        let value = json!({
            "permissions": {
                "mode": "default",
                "rules": [{"tool": "bash", "decision": "deny"}],
                "disableBypassPermissionsMode": "disable"
            },
            "allowManagedPermissionRulesOnly": true,
            "allowedMcpServers": [{"serverName": "docs"}],
            "deniedMcpServers": [{"serverUrl": "https://*.example.com/*"}]
        });
        let text = serde_json::to_string(&value).expect("json");
        let schema = strict_settings_schema();
        let (_, diagnostics) =
            parse_strict_settings(Path::new("managed.json"), &text, &schema).expect("valid");
        assert!(diagnostics.is_empty());
    }
}
