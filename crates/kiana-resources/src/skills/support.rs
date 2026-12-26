//! 技能 frontmatter 支持情况检查：列出不会生效或无法执行的写法。
//!
//! 技能加载本身对未知字段和非法类型是宽容的（见 [`super::frontmatter`] 与
//! [`super::definition`]）。这里在不改变加载行为的前提下，把“会被静默忽略或无法执行”
//! 的部分逐项报出来，供 `/skills` 面板、`/skill:<name>` 执行前提示与 `kiana skill lint`
//! 共用。
//!
//! 静态检查（`available_models` / `available_agents` / `hooks_approved` 均为 `None`）只
//! 判断写法本身；会话侧传入可用模型、可用助手与 hooks 审批状态后，还会检查引用的目标是否
//! 存在、hooks 是否已获同意。

use std::path::Path;

use globset::GlobBuilder;
use serde_json::Value;

use kiana_core::frontmatter::parse_frontmatter;
use kiana_policy::hooks::{HookSource, HookTrust};

use super::activation::parse_allowed_tools;
use super::definition::{SkillDefinition, SkillMetadata};
use super::frontmatter::SkillFrontmatter;

/// `context: fork` 且没有写 `agent` 时使用的默认子代理。
pub const DEFAULT_SKILL_FORK_AGENT: &str = "general-purpose";

/// 技能 `effort` 支持的值（归一化后的名字，对应 `ModelThinkingLevel`）。
pub const SKILL_EFFORT_VALUES: &[&str] =
    &["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// 把技能 `effort` 字符串归一化为模型思考级别名。
///
/// 支持 `off`、`minimal`、`low`、`medium`/`med`、`high`、`xhigh`/`x-high`、`max`
/// （大小写不敏感）。不认识的写法返回 `None`，由调用方显式报错，不静默回退。
pub fn normalize_skill_effort(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" => Some("off"),
        "minimal" | "min" => Some("minimal"),
        "low" => Some("low"),
        "medium" | "med" => Some("medium"),
        "high" => Some("high"),
        "xhigh" | "x-high" => Some("xhigh"),
        "max" => Some("max"),
        _ => None,
    }
}

/// 判断技能 `hooks` 是否已获用户同意（按内容哈希）；未配置或为空时返回 `None`。
pub fn skill_hooks_approval(hooks: Option<&Value>, approved_hashes: &[&str]) -> Option<bool> {
    let hooks = hooks.filter(|value| !value.is_null())?;
    let trust = HookTrust::new(true, approved_hashes.iter().copied());
    let load = trust.load(HookSource::User, hooks);
    Some(
        !load
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "pendingApproval"),
    )
}

/// 一条不会生效或无法执行的写法。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSupportIssue {
    /// 涉及的 frontmatter 字段（如 `model`、`hooks`）。
    pub field: String,
    /// 面向用户的说明。
    pub message: String,
}

impl SkillSupportIssue {
    fn new(field: &str, message: impl Into<String>) -> Self {
        SkillSupportIssue {
            field: field.to_string(),
            message: message.into(),
        }
    }

    /// 一行可读文本：`字段：说明`。
    pub fn line(&self) -> String {
        format!("{}：{}", self.field, self.message)
    }
}

/// 一个技能的写法检查结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillSupportReport {
    /// 不会生效或无法执行的写法。
    pub issues: Vec<SkillSupportIssue>,
    /// 已生效但用户需要知道的补充说明（例如缺省 fork 助手）。
    pub notes: Vec<String>,
    /// 未被识别的未知字段（保留、不报错，但不会被读取）。
    pub ignored_fields: Vec<String>,
}

impl SkillSupportReport {
    /// 没有不会生效的写法。
    pub fn is_clean(&self) -> bool {
        self.issues.is_empty()
    }

    /// 所有问题的可读行（`字段：说明`）。
    pub fn issue_lines(&self) -> Vec<String> {
        self.issues.iter().map(SkillSupportIssue::line).collect()
    }

    /// `/skills` 面板里的一行摘要；没有问题时返回 `None`。
    pub fn summary(&self) -> Option<String> {
        let mut parts = self.issue_lines();
        for field in &self.ignored_fields {
            parts.push(format!("未知字段 {field}（已忽略）"));
        }
        if parts.is_empty() {
            return None;
        }
        if parts.len() == 1 {
            Some(parts.remove(0))
        } else {
            let first = parts.remove(0);
            Some(format!("{first} 等 {} 项未生效", parts.len() + 1))
        }
    }

    /// `/skills` 详情里逐行展示的内容（问题、说明与未知字段）。
    pub fn detail_lines(&self) -> Vec<String> {
        let mut lines = self.issue_lines();
        for field in &self.ignored_fields {
            lines.push(format!("未知字段 `{field}` 会被忽略，不会生效"));
        }
        for note in &self.notes {
            if !lines.contains(note) {
                lines.push(note.clone());
            }
        }
        lines
    }
}

/// 会话侧检查所需的上下文；`None` 表示无法在静态检查里判断。
#[derive(Debug, Clone, Default)]
pub struct SkillSupportContext<'a> {
    /// 当前可接受的模型引用（id、`provider/id` 或显示名）。
    pub available_models: Option<&'a [String]>,
    /// 当前可用的子代理名。
    pub available_agents: Option<&'a [String]>,
    /// 技能 `hooks` 是否已获用户同意；`Some(false)` 表示尚未同意。
    pub hooks_approved: Option<bool>,
}

/// 从 frontmatter 原始字段检查支持情况。
pub fn analyze_skill_frontmatter(
    frontmatter: &SkillFrontmatter,
    context: &SkillSupportContext<'_>,
) -> SkillSupportReport {
    let metadata = SkillMetadata::from_frontmatter(frontmatter);
    let mut report = SkillSupportReport::default();

    check_allowed_tools(frontmatter.allowed_tools.as_ref(), &metadata, &mut report);
    check_model(frontmatter.model.as_ref(), context, &mut report);
    check_effort(frontmatter.effort.as_ref(), &mut report);
    check_context_and_agent(frontmatter, &metadata, context, &mut report);
    check_fork_combinations(frontmatter, &metadata, &mut report);
    check_hooks(frontmatter.hooks.as_ref(), context, &mut report);
    check_paths(frontmatter.paths.as_ref(), &metadata, &mut report);
    check_bool_flag(
        "user-invocable",
        frontmatter.user_invocable.as_ref(),
        true,
        &mut report,
    );
    check_bool_flag(
        "disable-model-invocation",
        frontmatter.disable_model_invocation.as_ref(),
        false,
        &mut report,
    );
    check_version(frontmatter.version.as_ref(), &mut report);
    check_arguments(frontmatter.arguments.as_ref(), &mut report);
    check_argument_hint(frontmatter.argument_hint.as_ref(), &mut report);
    check_requires(frontmatter.requires.as_ref(), &mut report);
    check_report_basis(frontmatter, &mut report);
    check_unknown_fields(frontmatter, &mut report);

    report
}

/// 只从类型化元数据检查（拿不到原始 frontmatter 时的兜底）。
pub fn analyze_skill_metadata(
    metadata: &SkillMetadata,
    context: &SkillSupportContext<'_>,
) -> SkillSupportReport {
    let mut report = SkillSupportReport::default();
    let invalid = parse_allowed_tools(&metadata.allowed_tools).invalid;
    for entry in invalid {
        report.issues.push(SkillSupportIssue::new(
            "allowed-tools",
            format!("无法识别的规则 `{entry}`，不会授予权限"),
        ));
    }
    if let Some(model) = metadata.model.as_deref() {
        check_model_reference(model, context, &mut report);
    }
    if let Some(effort) = metadata.effort.as_deref()
        && normalize_skill_effort(effort).is_none()
    {
        report.issues.push(SkillSupportIssue::new(
            "effort",
            format!(
                "不认识的 effort `{effort}`；支持：{}",
                SKILL_EFFORT_VALUES.join("、")
            ),
        ));
    }
    check_context_metadata(metadata, context, &mut report);
    check_fork_combinations_metadata(metadata, &mut report);
    check_hooks_metadata(metadata.hooks.as_ref(), context, &mut report);
    for pattern in &metadata.paths {
        if GlobBuilder::new(pattern)
            .literal_separator(false)
            .build()
            .is_err()
        {
            report.issues.push(SkillSupportIssue::new(
                "paths",
                format!("glob `{pattern}` 无法解析，已忽略"),
            ));
        }
    }
    if metadata.argument_hint.is_some() {
        report.issues.push(SkillSupportIssue::new(
            "argument-hint",
            "当前不会显示在命令列表或补全里",
        ));
    }
    report
}

/// 从技能文件读取 frontmatter 并检查；读不到或解析失败时返回空结果（加载器另有诊断）。
pub fn analyze_skill_file(path: &Path, context: &SkillSupportContext<'_>) -> SkillSupportReport {
    let Ok(bytes) = std::fs::read(path) else {
        return SkillSupportReport::default();
    };
    let raw = String::from_utf8_lossy(&bytes);
    let Ok(parsed) = parse_frontmatter(&raw) else {
        return SkillSupportReport::default();
    };
    let frontmatter = SkillFrontmatter::from_map(&parsed.frontmatter);
    analyze_skill_frontmatter(&frontmatter, context)
}

/// 从已加载的技能定义检查；优先读文件以拿到原始字段类型，读不到时退回元数据检查。
pub fn analyze_skill_definition(
    definition: &SkillDefinition,
    context: &SkillSupportContext<'_>,
) -> SkillSupportReport {
    let path = Path::new(definition.file_path());
    if path.is_file() {
        let report = analyze_skill_file(path, context);
        if !report.is_clean() || !report.notes.is_empty() || !report.ignored_fields.is_empty() {
            return report;
        }
    }
    analyze_skill_metadata(&definition.metadata, context)
}

pub(super) fn non_empty_string(value: &Value) -> Option<&str> {
    value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

pub(super) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "布尔值",
        Value::Number(_) => "数字",
        Value::String(_) => "字符串",
        Value::Array(_) => "数组",
        Value::Object(_) => "对象",
    }
}

pub(super) fn describe(value: &Value) -> String {
    let text = value.to_string();
    let mut chars = text.chars();
    let short: String = chars.by_ref().take(40).collect();
    if chars.next().is_some() {
        format!("`{short}…`")
    } else {
        format!("`{short}`")
    }
}

mod checks;
mod fields;
use checks::*;
use fields::*;
