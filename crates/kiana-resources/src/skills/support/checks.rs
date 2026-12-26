//! 技能 frontmatter 中模型、强度、执行方式与 hooks 的支持检查。

use super::*;
use crate::skills::definition::SkillContext;
use kiana_policy::hooks::HooksConfig;

pub(super) fn check_allowed_tools(
    value: Option<&Value>,
    metadata: &SkillMetadata,
    report: &mut SkillSupportReport,
) {
    let Some(value) = value else {
        return;
    };
    let mut malformed = false;
    match value {
        Value::String(text) => {
            if text.trim().is_empty() {
                malformed = true;
            }
        }
        Value::Array(items) => {
            for item in items {
                match item.as_str() {
                    Some(text) if !text.trim().is_empty() => {}
                    _ => {
                        report.issues.push(SkillSupportIssue::new(
                            "allowed-tools",
                            format!("条目 {} 不是非空字符串，已忽略", describe(item)),
                        ));
                    }
                }
            }
        }
        other => {
            report.issues.push(SkillSupportIssue::new(
                "allowed-tools",
                format!(
                    "必须是字符串或字符串数组，当前是 {}，不会生效",
                    type_name(other)
                ),
            ));
            malformed = true;
        }
    }
    if malformed {
        report.issues.push(SkillSupportIssue::new(
            "allowed-tools",
            "为空或格式不对，不会授予任何权限",
        ));
    }
    for entry in parse_allowed_tools(&metadata.allowed_tools).invalid {
        report.issues.push(SkillSupportIssue::new(
            "allowed-tools",
            format!("无法识别的规则 `{entry}`，不会授予权限"),
        ));
    }
}

pub(super) fn check_model(
    value: Option<&Value>,
    context: &SkillSupportContext<'_>,
    report: &mut SkillSupportReport,
) {
    let Some(value) = value else {
        return;
    };
    let Some(model) = non_empty_string(value) else {
        report.issues.push(SkillSupportIssue::new(
            "model",
            format!(
                "必须是模型名或 ID（非空字符串），当前是 {}，不会生效",
                type_name(value)
            ),
        ));
        return;
    };
    check_model_reference(model, context, report);
}

pub(super) fn check_model_reference(
    model: &str,
    context: &SkillSupportContext<'_>,
    report: &mut SkillSupportReport,
) {
    let Some(available) = context.available_models else {
        return;
    };
    if available.iter().any(|item| item == model) {
        return;
    }
    let list = if available.is_empty() {
        "（当前没有可用模型）".to_string()
    } else {
        available.join("、")
    };
    report.issues.push(SkillSupportIssue::new(
        "model",
        format!("找不到模型 `{model}`；可用模型：{list}"),
    ));
}

pub(super) fn check_effort(value: Option<&Value>, report: &mut SkillSupportReport) {
    let Some(value) = value else {
        return;
    };
    let Some(effort) = non_empty_string(value) else {
        report.issues.push(SkillSupportIssue::new(
            "effort",
            format!(
                "必须是字符串（{}），当前是 {}，不会生效",
                SKILL_EFFORT_VALUES.join("、"),
                type_name(value)
            ),
        ));
        return;
    };
    if normalize_skill_effort(effort).is_none() {
        report.issues.push(SkillSupportIssue::new(
            "effort",
            format!(
                "不认识的 effort `{effort}`；支持：{}",
                SKILL_EFFORT_VALUES.join("、")
            ),
        ));
    }
}

pub(super) fn check_context_and_agent(
    frontmatter: &SkillFrontmatter,
    metadata: &SkillMetadata,
    context: &SkillSupportContext<'_>,
    report: &mut SkillSupportReport,
) {
    if let Some(value) = frontmatter.context.as_ref() {
        match value.as_str() {
            Some("inline") | Some("fork") => {}
            Some(other) => {
                report.issues.push(SkillSupportIssue::new(
                    "context",
                    format!("只支持 inline 或 fork，`{other}` 当前按 inline 处理"),
                ));
            }
            None => {
                report.issues.push(SkillSupportIssue::new(
                    "context",
                    format!(
                        "必须是字符串 inline 或 fork，当前是 {}，按 inline 处理",
                        type_name(value)
                    ),
                ));
            }
        }
    }

    let agent_value = frontmatter.agent.as_ref();
    let agent_name = match agent_value {
        Some(value) => match non_empty_string(value) {
            Some(agent) => Some(agent),
            None => {
                report.issues.push(SkillSupportIssue::new(
                    "agent",
                    format!("必须是子代理名（非空字符串），当前是 {}", type_name(value)),
                ));
                None
            }
        },
        None => None,
    };

    if metadata.context == SkillContext::Fork {
        if let Some(agent) = agent_name {
            if let Some(available) = context.available_agents
                && !available.iter().any(|item| item == agent)
            {
                let list = if available.is_empty() {
                    "（当前没有可用助手）".to_string()
                } else {
                    available.join("、")
                };
                report.issues.push(SkillSupportIssue::new(
                    "agent",
                    format!("找不到助手 `{agent}`；可用助手：{list}"),
                ));
            }
        } else if agent_value.is_none() {
            report.notes.push(format!(
                "context: fork 未指定 agent，将使用默认助手 {DEFAULT_SKILL_FORK_AGENT}"
            ));
        }
    } else if agent_value.is_some() {
        report.issues.push(SkillSupportIssue::new(
            "agent",
            "只在 context: fork 时生效；当前是 inline，助手不会被使用",
        ));
    }
}

pub(super) fn check_context_metadata(
    metadata: &SkillMetadata,
    context: &SkillSupportContext<'_>,
    report: &mut SkillSupportReport,
) {
    if metadata.context == SkillContext::Fork {
        match metadata.agent.as_deref() {
            Some(agent) => {
                if let Some(available) = context.available_agents
                    && !available.iter().any(|item| item == agent)
                {
                    let list = if available.is_empty() {
                        "（当前没有可用助手）".to_string()
                    } else {
                        available.join("、")
                    };
                    report.issues.push(SkillSupportIssue::new(
                        "agent",
                        format!("找不到助手 `{agent}`；可用助手：{list}"),
                    ));
                }
            }
            None => report.notes.push(format!(
                "context: fork 未指定 agent，将使用默认助手 {DEFAULT_SKILL_FORK_AGENT}"
            )),
        }
    } else if metadata.agent.is_some() {
        report.issues.push(SkillSupportIssue::new(
            "agent",
            "只在 context: fork 时生效；当前是 inline，助手不会被使用",
        ));
    }
}

pub(super) fn check_fork_combinations(
    frontmatter: &SkillFrontmatter,
    metadata: &SkillMetadata,
    report: &mut SkillSupportReport,
) {
    if metadata.context != SkillContext::Fork {
        return;
    }
    if frontmatter
        .hooks
        .as_ref()
        .is_some_and(|value| !value.is_null())
    {
        report.issues.push(SkillSupportIssue::new(
            "hooks",
            "context: fork 单独执行时不运行技能 hooks（子代理不支持）；hooks 不会生效",
        ));
    }
    if let Some(effort) = frontmatter.effort.as_ref().and_then(non_empty_string) {
        check_fork_effort(effort, report);
    }
}

pub(super) fn check_fork_combinations_metadata(
    metadata: &SkillMetadata,
    report: &mut SkillSupportReport,
) {
    if metadata.context != SkillContext::Fork {
        return;
    }
    if metadata
        .hooks
        .as_ref()
        .is_some_and(|value| !value.is_null())
    {
        report.issues.push(SkillSupportIssue::new(
            "hooks",
            "context: fork 单独执行时不运行技能 hooks（子代理不支持）；hooks 不会生效",
        ));
    }
    if let Some(effort) = metadata.effort.as_deref() {
        check_fork_effort(effort, report);
    }
}

pub(super) fn check_fork_effort(effort: &str, report: &mut SkillSupportReport) {
    if matches!(
        normalize_skill_effort(effort),
        Some("off") | Some("minimal")
    ) {
        report.issues.push(SkillSupportIssue::new(
            "effort",
            format!(
                "context: fork 的助手不支持 effort `{effort}`；可用：low、medium、high、xhigh、max"
            ),
        ));
    }
}

pub(super) fn check_hooks(
    value: Option<&Value>,
    context: &SkillSupportContext<'_>,
    report: &mut SkillSupportReport,
) {
    let Some(value) = value else {
        return;
    };
    if value.is_null() {
        report.issues.push(SkillSupportIssue::new(
            "hooks",
            "配置为空，不会安装任何钩子",
        ));
        return;
    }
    let load = HooksConfig::from_value(value);
    for diagnostic in &load.diagnostics {
        let detail = if diagnostic.path.is_empty() {
            diagnostic.message.clone()
        } else {
            format!("{}：{}", diagnostic.path, diagnostic.message)
        };
        report.issues.push(SkillSupportIssue::new("hooks", detail));
    }
    if load.config.is_empty() && load.diagnostics.is_empty() {
        report.issues.push(SkillSupportIssue::new(
            "hooks",
            "配置为空，不会安装任何钩子",
        ));
        return;
    }
    match context.hooks_approved {
        Some(false) => report.issues.push(SkillSupportIssue::new(
            "hooks",
            "尚未获得用户同意，批准前不会运行；可在 /hooks 面板查看脚本并同意",
        )),
        Some(true) => report
            .notes
            .push("hooks 已获用户同意，只在技能执行期间运行".to_string()),
        None => report
            .notes
            .push("hooks 需要用户同意后才会运行".to_string()),
    }
}

pub(super) fn check_hooks_metadata(
    value: Option<&Value>,
    context: &SkillSupportContext<'_>,
    report: &mut SkillSupportReport,
) {
    let Some(value) = value else {
        return;
    };
    let load = HooksConfig::from_value(value);
    for diagnostic in &load.diagnostics {
        let detail = if diagnostic.path.is_empty() {
            diagnostic.message.clone()
        } else {
            format!("{}：{}", diagnostic.path, diagnostic.message)
        };
        report.issues.push(SkillSupportIssue::new("hooks", detail));
    }
    if load.config.is_empty() && load.diagnostics.is_empty() {
        report.issues.push(SkillSupportIssue::new(
            "hooks",
            "配置为空，不会安装任何钩子",
        ));
        return;
    }
    match context.hooks_approved {
        Some(false) => report.issues.push(SkillSupportIssue::new(
            "hooks",
            "尚未获得用户同意，批准前不会运行；可在 /hooks 面板查看脚本并同意",
        )),
        Some(true) => report
            .notes
            .push("hooks 已获用户同意，只在技能执行期间运行".to_string()),
        None => report
            .notes
            .push("hooks 需要用户同意后才会运行".to_string()),
    }
}
