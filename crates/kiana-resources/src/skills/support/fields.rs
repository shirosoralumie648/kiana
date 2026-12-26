//! 技能 frontmatter 中路径、参数、版本与依赖等字段的支持检查。

use super::*;
use kiana_extensions::builtins::mcp::tools::report_basis::ReportBasis;

pub(super) fn check_paths(
    value: Option<&Value>,
    metadata: &SkillMetadata,
    report: &mut SkillSupportReport,
) {
    let Some(value) = value else {
        return;
    };
    match value {
        Value::String(text) => {
            if text.trim().is_empty() {
                report.issues.push(SkillSupportIssue::new(
                    "paths",
                    "为空，技能不会因文件路径变为可见",
                ));
            }
        }
        Value::Array(items) => {
            for item in items {
                match item.as_str() {
                    Some(text) if !text.trim().is_empty() => {}
                    _ => report.issues.push(SkillSupportIssue::new(
                        "paths",
                        format!("条目 {} 不是非空字符串，已忽略", describe(item)),
                    )),
                }
            }
        }
        other => {
            report.issues.push(SkillSupportIssue::new(
                "paths",
                format!(
                    "必须是 glob 字符串或字符串数组，当前是 {}，不会生效",
                    type_name(other)
                ),
            ));
        }
    }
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
}

pub(super) fn check_bool_flag(
    field: &str,
    value: Option<&Value>,
    default: bool,
    report: &mut SkillSupportReport,
) {
    let Some(value) = value else {
        return;
    };
    if !value.is_boolean() {
        report.issues.push(SkillSupportIssue::new(
            field,
            format!(
                "必须是布尔值 true/false，当前是 {}，按默认 {} 处理",
                type_name(value),
                default
            ),
        ));
    }
}

pub(super) fn check_arguments(value: Option<&Value>, report: &mut SkillSupportReport) {
    let Some(value) = value else {
        return;
    };
    match value {
        Value::Array(items) => {
            let mut names = Vec::new();
            for item in items {
                match item {
                    Value::String(name) => {
                        let name = name.trim();
                        if name.is_empty() {
                            report.issues.push(SkillSupportIssue::new(
                                "arguments",
                                "数组里的空参数名会被忽略",
                            ));
                        } else {
                            record_argument_name(name, &mut names, report);
                        }
                    }
                    Value::Object(object) => {
                        let name = object.get("name").and_then(Value::as_str).map(str::trim);
                        let Some(name) = name.filter(|name| !name.is_empty()) else {
                            report.issues.push(SkillSupportIssue::new(
                                "arguments",
                                format!("条目 {} 缺少非空 name，会被忽略", describe(item)),
                            ));
                            continue;
                        };
                        record_argument_name(name, &mut names, report);
                        if let Some(required) = object.get("required")
                            && !required.is_boolean()
                        {
                            report.issues.push(SkillSupportIssue::new(
                                "arguments",
                                format!("参数 `{name}` 的 required 不是布尔值，按非必填处理"),
                            ));
                        }
                        if let Some(description) = object.get("description")
                            && !description.is_string()
                        {
                            report.issues.push(SkillSupportIssue::new(
                                "arguments",
                                format!("参数 `{name}` 的 description 不是字符串，已忽略"),
                            ));
                        }
                        for key in object.keys() {
                            if !matches!(key.as_str(), "name" | "required" | "description") {
                                report.issues.push(SkillSupportIssue::new(
                                    "arguments",
                                    format!("参数 `{name}` 的未知键 `{key}` 会被忽略"),
                                ));
                            }
                        }
                    }
                    other => report.issues.push(SkillSupportIssue::new(
                        "arguments",
                        format!("条目 {} 无法识别，会被忽略", describe(other)),
                    )),
                }
            }
        }
        Value::Object(object) => {
            for (name, spec) in object {
                if name.trim().is_empty() {
                    report
                        .issues
                        .push(SkillSupportIssue::new("arguments", "参数名为空，会被忽略"));
                    continue;
                }
                match spec {
                    Value::String(_) | Value::Bool(true) => {}
                    Value::Object(object) => {
                        if let Some(required) = object.get("required")
                            && !required.is_boolean()
                        {
                            report.issues.push(SkillSupportIssue::new(
                                "arguments",
                                format!("参数 `{name}` 的 required 不是布尔值，按非必填处理"),
                            ));
                        }
                        if let Some(description) = object.get("description")
                            && !description.is_string()
                        {
                            report.issues.push(SkillSupportIssue::new(
                                "arguments",
                                format!("参数 `{name}` 的 description 不是字符串，已忽略"),
                            ));
                        }
                        for key in object.keys() {
                            if !matches!(key.as_str(), "required" | "description") {
                                report.issues.push(SkillSupportIssue::new(
                                    "arguments",
                                    format!("参数 `{name}` 的未知键 `{key}` 会被忽略"),
                                ));
                            }
                        }
                    }
                    other => report.issues.push(SkillSupportIssue::new(
                        "arguments",
                        format!(
                            "参数 `{name}` 的声明 {} 不是字符串、对象或 true，按非必填无说明处理",
                            describe(other)
                        ),
                    )),
                }
            }
        }
        other => report.issues.push(SkillSupportIssue::new(
            "arguments",
            format!(
                "必须是数组或对象，当前是 {}，不会声明参数",
                type_name(other)
            ),
        )),
    }
}

fn record_argument_name(name: &str, names: &mut Vec<String>, report: &mut SkillSupportReport) {
    if names.iter().any(|existing| existing == name) {
        report.issues.push(SkillSupportIssue::new(
            "arguments",
            format!("参数 `{name}` 重复声明"),
        ));
    } else {
        names.push(name.to_string());
    }
}

pub(super) fn check_argument_hint(value: Option<&Value>, report: &mut SkillSupportReport) {
    let Some(value) = value else {
        return;
    };
    if non_empty_string(value).is_none() {
        report.issues.push(SkillSupportIssue::new(
            "argument-hint",
            format!("必须是非空字符串，当前是 {}，不会显示", type_name(value)),
        ));
        return;
    }
    report.issues.push(SkillSupportIssue::new(
        "argument-hint",
        "当前不会显示在命令列表或补全里",
    ));
}

pub(super) fn check_version(value: Option<&Value>, report: &mut SkillSupportReport) {
    let Some(value) = value else {
        return;
    };
    if non_empty_string(value).is_none() {
        report.issues.push(SkillSupportIssue::new(
            "version",
            format!("必须是非空字符串，当前是 {}，会被忽略", type_name(value)),
        ));
    }
}

pub(super) fn check_requires(value: Option<&Value>, report: &mut SkillSupportReport) {
    let Some(value) = value else {
        return;
    };
    let Value::Object(object) = value else {
        report.issues.push(SkillSupportIssue::new(
            "requires",
            format!(
                "必须是映射（mcp/commands/tools），当前是 {}，不会检查依赖",
                type_name(value)
            ),
        ));
        return;
    };
    for (key, value) in object {
        let recognized = matches!(
            key.as_str(),
            "mcp"
                | "mcp_servers"
                | "mcp-servers"
                | "mcpServers"
                | "commands"
                | "command"
                | "bins"
                | "cli"
                | "tools"
                | "kiana_tools"
                | "kiana-tools"
                | "kianaTools"
        );
        if !recognized {
            report.issues.push(SkillSupportIssue::new(
                "requires",
                format!("未知键 `{key}`，会被忽略"),
            ));
            continue;
        }
        match value {
            Value::String(text) => {
                if text.trim().is_empty() {
                    report.issues.push(SkillSupportIssue::new(
                        "requires",
                        format!("`{key}` 为空，不会检查依赖"),
                    ));
                }
            }
            Value::Array(items) => {
                for item in items {
                    match item.as_str() {
                        Some(text) if !text.trim().is_empty() => {}
                        _ => report.issues.push(SkillSupportIssue::new(
                            "requires",
                            format!("`{key}` 里的条目 {} 不是非空字符串，已忽略", describe(item)),
                        )),
                    }
                }
            }
            other => report.issues.push(SkillSupportIssue::new(
                "requires",
                format!(
                    "`{key}` 必须是字符串或字符串数组，当前是 {}，不会生效",
                    type_name(other)
                ),
            )),
        }
    }
}

pub(super) fn check_report_basis(frontmatter: &SkillFrontmatter, report: &mut SkillSupportReport) {
    let Some(value) = frontmatter.extra.get("report-basis") else {
        return;
    };
    if ReportBasis::from_value(value).is_none() {
        report.issues.push(SkillSupportIssue::new(
            "report-basis",
            "无法解析，已忽略（需要 tool、excludes: shipping、unit: cents）",
        ));
    }
}

pub(super) fn check_unknown_fields(
    frontmatter: &SkillFrontmatter,
    report: &mut SkillSupportReport,
) {
    for key in frontmatter.extra.keys() {
        if key == "report-basis" {
            continue;
        }
        report.ignored_fields.push(key.clone());
        report
            .notes
            .push(format!("未知字段 `{key}` 会被忽略，不会生效"));
    }
}
