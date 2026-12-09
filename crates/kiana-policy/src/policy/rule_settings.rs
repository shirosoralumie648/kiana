use std::path::PathBuf;

use kiana_core::json::stringify_js_value;
use serde_json::{Map, Value};

use crate::domain::normalize_domain_host;
use crate::path_glob::{PathGlobPattern, parse_glob};
use crate::request::ActionKind;
use crate::rule_parse::{
    RULE_DIAGNOSTIC_RAW_LIMIT, RuleDiagnostic, RuleDisposition, RuleParseOutcome, RuleSeverity,
    parse_rule_spec,
};

use super::rule_domain::{is_web_fetch_tool, validate_domain_pattern};
use super::{PermissionRule, RuleDecision};

fn rule_decision(value: Option<&serde_json::Value>) -> Option<RuleDecision> {
    match value?.as_str()?.trim().to_ascii_lowercase().as_str() {
        "allow" => Some(RuleDecision::Allow),
        "ask" => Some(RuleDecision::Ask),
        "deny" => Some(RuleDecision::Deny),
        _ => None,
    }
}

/// settings 规则里的可选 `actions` 列表（`["read","write"]` 等）。
///
/// 形状错误（不是数组）或没有可识别的动作时返回空列表：规则不作用于任何动作。
/// 不能退化成 `None`——那会让规则作用于全部动作，把作者写错的限制变成授权。
fn parse_rule_actions(value: Option<&serde_json::Value>) -> Option<Vec<ActionKind>> {
    let value = value?;
    let Some(items) = value.as_array() else {
        return Some(Vec::new());
    };
    Some(
        items
            .iter()
            .filter_map(serde_json::Value::as_str)
            .filter_map(|raw| {
                serde_json::from_value(serde_json::Value::String(raw.to_string())).ok()
            })
            .collect::<Vec<ActionKind>>(),
    )
}

pub(super) fn synthesized_diagnostic(
    code: &str,
    message: &str,
    severity: RuleSeverity,
    disposition: RuleDisposition,
    raw: &str,
    key_path: &str,
) -> RuleDiagnostic {
    RuleDiagnostic {
        code: code.to_owned(),
        message: message.to_owned(),
        severity,
        disposition,
        raw: raw.chars().take(RULE_DIAGNOSTIC_RAW_LIMIT).collect(),
        key_path: key_path.to_owned(),
    }
}

fn invalid_rule_severity(decision: Option<RuleDecision>) -> RuleSeverity {
    if decision == Some(RuleDecision::Allow) {
        RuleSeverity::Warning
    } else {
        RuleSeverity::Error
    }
}

fn recover_malformed_rule(
    raw: &str,
    key_path: &str,
    decision: Option<RuleDecision>,
    tool: Option<&str>,
    code: &str,
    message: &str,
) -> RuleParseOutcome {
    let (rule, disposition) = match (decision, tool) {
        (Some(decision @ (RuleDecision::Ask | RuleDecision::Deny)), Some(tool)) => (
            Some(PermissionRule::tool(tool, decision)),
            RuleDisposition::DowngradedToToolWide,
        ),
        (Some(decision @ (RuleDecision::Ask | RuleDecision::Deny)), None) => (
            Some(PermissionRule::tool("*", decision)),
            RuleDisposition::DowngradedToGlobal,
        ),
        (Some(RuleDecision::Allow) | None, _) => (None, RuleDisposition::Dropped),
    };
    RuleParseOutcome {
        rule,
        diagnostics: vec![synthesized_diagnostic(
            code,
            message,
            invalid_rule_severity(decision),
            disposition,
            raw,
            key_path,
        )],
    }
}

pub(super) fn invalid_rule_entry(
    raw: &str,
    key_path: &str,
    decision: Option<RuleDecision>,
    tool: Option<&str>,
    message: &str,
) -> RuleParseOutcome {
    recover_malformed_rule(raw, key_path, decision, tool, "invalid-entry-type", message)
}

pub(super) fn parse_text_rule(
    spec: &str,
    decision: RuleDecision,
    key_path: &str,
) -> RuleParseOutcome {
    let mut outcome = parse_policy_rule_spec(spec, decision);
    if outcome.rule.is_none() && outcome.diagnostics.is_empty() {
        return invalid_rule_entry(spec, key_path, Some(decision), None, "规则文本需要有效的值");
    }
    for diagnostic in &mut outcome.diagnostics {
        diagnostic.key_path = key_path.to_owned();
    }
    outcome
}

pub(super) fn parse_policy_rule_spec(spec: &str, decision: RuleDecision) -> RuleParseOutcome {
    let text = spec.trim_start();
    let domain = if let Some((tool, content)) = text.split_once('(')
        && is_web_fetch_tool(tool)
        && let Some(pattern) = content.strip_prefix("domain:")
    {
        pattern
            .trim_end()
            .strip_suffix(')')
            .ok_or("域名规则需要完整的 WebFetch(domain:主机名) 括号")
    } else if let Some((prefix, pattern)) = text.split_once([':', '='])
        && prefix.eq_ignore_ascii_case("domain")
    {
        Ok(pattern)
    } else {
        return parse_rule_spec(spec, decision);
    };
    match domain.and_then(validate_domain_pattern) {
        Ok(host) => RuleParseOutcome {
            rule: Some(PermissionRule::Domain {
                host,
                decision,
                reason: None,
            }),
            diagnostics: Vec::new(),
        },
        Err(message) => recover_malformed_rule(
            spec,
            "",
            Some(decision),
            Some("web_fetch"),
            "invalid-domain",
            message,
        ),
    }
}

pub(super) fn rule_from_settings_value_with_diagnostics(
    value: &Value,
    context: Option<RuleDecision>,
    key_path: &str,
) -> RuleParseOutcome {
    if let Some(spec) = value.as_str()
        && let Some(decision) = context
    {
        return parse_text_rule(spec, decision, key_path);
    }
    let Some(object) = value.as_object() else {
        return invalid_rule_entry(
            &setting_rule_raw(value),
            key_path,
            context,
            None,
            "权限规则条目的类型无效",
        );
    };
    if ![
        "argv", "glob", "domain", "tool", "command", "path", "pattern",
    ]
    .iter()
    .any(|key| object.contains_key(*key))
    {
        let mut outcome = invalid_rule_entry(
            &stringify_js_value(value),
            key_path,
            context,
            None,
            "权限规则对象缺少可识别的规则字段",
        );
        outcome.diagnostics[0].severity = RuleSeverity::Error;
        return outcome;
    }

    let scoped_domain = object.contains_key("domain") && object.contains_key("tool");
    let declared = rule_decision(object.get("decision"));
    let Some(decision) = context.or(declared) else {
        return recover_malformed_rule(
            &stringify_js_value(value),
            key_path,
            None,
            None,
            if scoped_domain {
                "invalid-domain"
            } else {
                "invalid-rule-decision"
            },
            "规则对象需要有效的 decision",
        );
    };
    let rule = match settings_rule_shape(object, decision) {
        Ok(rule) => rule,
        Err(shape) => return invalid_rule_shape_outcome(shape, value, decision, key_path),
    };
    let conflicting_decision =
        declared != Some(decision) && (!scoped_domain || object.contains_key("decision"));
    let diagnostics = if context.is_some() && conflicting_decision {
        let severity = match (declared, decision) {
            (Some(RuleDecision::Allow), RuleDecision::Ask | RuleDecision::Deny)
            | (Some(RuleDecision::Ask), RuleDecision::Deny) => RuleSeverity::Error,
            _ => RuleSeverity::Warning,
        };
        // 处置针对对象中无效或冲突的 decision，规则继续采用数组决策。
        vec![synthesized_diagnostic(
            "invalid-rule-decision",
            &format!(
                "规则对象的 decision 缺失、无效或冲突，已采用数组决策 {}",
                decision.as_str()
            ),
            severity,
            RuleDisposition::Dropped,
            &stringify_js_value(value),
            key_path,
        )]
    } else {
        Vec::new()
    };
    RuleParseOutcome {
        rule: Some(rule),
        diagnostics,
    }
}

fn invalid_rule_shape_outcome(
    shape: InvalidRuleShape<'_>,
    value: &Value,
    decision: RuleDecision,
    key_path: &str,
) -> RuleParseOutcome {
    match shape {
        InvalidRuleShape::EntryType { tool, message } => {
            if let Some(tool) = tool {
                return invalid_rule_entry(
                    &stringify_js_value(value),
                    key_path,
                    Some(decision),
                    Some(tool),
                    message,
                );
            }
            RuleParseOutcome {
                rule: None,
                diagnostics: vec![synthesized_diagnostic(
                    "invalid-entry-type",
                    message,
                    invalid_rule_severity(Some(decision)),
                    RuleDisposition::Dropped,
                    &stringify_js_value(value),
                    key_path,
                )],
            }
        }
        InvalidRuleShape::Domain { code, message } => recover_malformed_rule(
            &stringify_js_value(value),
            key_path,
            Some(decision),
            Some("web_fetch"),
            code,
            message,
        ),
        InvalidRuleShape::Glob {
            source,
            actions,
            message,
        } => {
            let (rule, disposition) = if decision == RuleDecision::Allow {
                (None, RuleDisposition::Dropped)
            } else {
                (
                    Some(PermissionRule::PathGlob {
                        pattern: PathGlobPattern::unparsed(source.to_owned(), actions),
                        decision,
                        reason: None,
                    }),
                    RuleDisposition::DowngradedToToolWide,
                )
            };
            RuleParseOutcome {
                rule,
                diagnostics: vec![synthesized_diagnostic(
                    "invalid-glob",
                    &message,
                    invalid_rule_severity(Some(decision)),
                    disposition,
                    &stringify_js_value(value),
                    key_path,
                )],
            }
        }
    }
}

pub(super) fn setting_rule_raw(value: &Value) -> std::borrow::Cow<'_, str> {
    match value.as_str() {
        Some(text) => std::borrow::Cow::Borrowed(text),
        None => std::borrow::Cow::Owned(stringify_js_value(value)),
    }
}

enum InvalidRuleShape<'a> {
    EntryType {
        tool: Option<&'a str>,
        message: &'static str,
    },
    Glob {
        source: &'a str,
        actions: Vec<ActionKind>,
        message: String,
    },
    Domain {
        code: &'static str,
        message: &'static str,
    },
}

fn settings_rule_shape(
    object: &Map<String, Value>,
    decision: RuleDecision,
) -> Result<PermissionRule, InvalidRuleShape<'_>> {
    let tool = object
        .get("tool")
        .and_then(Value::as_str)
        .filter(|tool| !tool.trim().is_empty());
    let invalid_entry = |message| InvalidRuleShape::EntryType { tool, message };
    if object.contains_key("tool") && tool.is_none() && !object.contains_key("domain") {
        return Err(invalid_entry("tool 需要非空字符串"));
    }
    let rule = if let Some(argv) = object.get("argv") {
        // argv 优先于 command，保留精确匹配语义。
        let invalid_argv = || invalid_entry("argv 需要由非空字符串组成的非空数组");
        let argv = argv
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(invalid_argv)?;
        if argv.is_empty() || argv.iter().any(String::is_empty) {
            return Err(invalid_argv());
        }
        PermissionRule::exact_argv(argv, decision)
    } else if let Some(glob) = object.get("glob") {
        let source = glob
            .as_str()
            .ok_or_else(|| invalid_entry("glob 需要字符串"))?;
        let actions = object
            .get("actions")
            .and_then(Value::as_array)
            .and_then(|items| {
                items
                    .iter()
                    .map(|action| serde_json::from_value(action.clone()).ok())
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| invalid_entry("glob 需要有效的 actions 数组"))?;
        let pattern =
            parse_glob(source, actions.clone()).map_err(|diagnostic| InvalidRuleShape::Glob {
                source,
                actions,
                message: diagnostic.message,
            })?;
        PermissionRule::PathGlob {
            pattern,
            decision,
            reason: None,
        }
    } else if let Some(host) = object.get("domain") {
        settings_domain_rule(object, host, tool, decision)?
    } else if let Some(tool) = tool {
        PermissionRule::tool(tool, decision)
    } else if let Some(command) = object.get("command") {
        settings_command_rule(object, command, decision).ok_or(InvalidRuleShape::EntryType {
            tool: Some("bash"),
            message: "command 需要非空命令文本或字符串数组",
        })?
    } else if let Some(path) = object.get("path") {
        let path = path
            .as_str()
            .filter(|path| !path.trim().is_empty())
            .ok_or_else(|| invalid_entry("path 需要非空字符串"))?;
        PermissionRule::PathPrefix {
            prefix: PathBuf::from(path),
            actions: parse_rule_actions(object.get("actions")),
            decision,
            reason: None,
        }
    } else {
        let pattern = object
            .get("pattern")
            .and_then(Value::as_str)
            .filter(|pattern| !pattern.trim().is_empty())
            .ok_or_else(|| invalid_entry("pattern 需要非空字符串"))?;
        PermissionRule::tool(pattern, decision)
    };
    let rule = match object.get("reason").and_then(Value::as_str) {
        Some(reason) => rule.with_reason(reason),
        None => rule,
    };
    if object.get("approved").and_then(Value::as_bool) == Some(true) {
        let builtin = match object.get("origin").and_then(Value::as_str) {
            Some("builtin") => true,
            Some("custom") => false,
            _ => return Err(invalid_entry("approved 需要有效的 origin")),
        };
        return Ok(PermissionRule::Approved {
            rule: Box::new(rule),
            builtin,
        });
    }
    Ok(rule)
}

fn settings_domain_rule<'a>(
    object: &Map<String, Value>,
    host: &Value,
    tool: Option<&'a str>,
    decision: RuleDecision,
) -> Result<PermissionRule, InvalidRuleShape<'a>> {
    let invalid_domain = |message| InvalidRuleShape::Domain {
        code: "invalid-domain",
        message,
    };
    let host = if object.contains_key("tool") {
        if !tool.is_some_and(is_web_fetch_tool) {
            return Err(invalid_domain("域名规则的 tool 必须是 web_fetch"));
        }
        validate_domain_pattern(
            host.as_str()
                .ok_or_else(|| invalid_domain("domain 需要字符串"))?,
        )
        .map_err(invalid_domain)?
    } else {
        let host = host.as_str().ok_or(InvalidRuleShape::EntryType {
            tool,
            message: "domain 需要字符串",
        })?;
        // 保留 WP04 无 tool 对象的精确域语义。通配规则落盘时显式写入 tool。
        if host.starts_with("*.") && validate_domain_pattern(host).is_ok() {
            return Err(InvalidRuleShape::Domain {
                code: "unsupported-domain-pattern",
                message: "域名通配规则需要显式声明 tool 为 web_fetch",
            });
        }
        normalize_domain_host(host).map_err(|error| invalid_domain(error.message()))?
    };
    Ok(PermissionRule::Domain {
        host,
        decision,
        reason: None,
    })
}

fn settings_command_rule(
    object: &Map<String, Value>,
    command: &Value,
    decision: RuleDecision,
) -> Option<PermissionRule> {
    let words = match command {
        Value::String(text) => text.split_whitespace().collect::<Vec<_>>(),
        Value::Array(items) => items
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()?,
        _ => return None,
    };
    let text = command
        .as_str()
        .map_or_else(|| words.join(" "), str::to_owned);
    if text.trim().is_empty() {
        return None;
    }
    let rule = if object.get("exact").and_then(Value::as_bool) == Some(true) {
        PermissionRule::exact_command(text, decision)
    } else if object.get("wildcard").and_then(Value::as_bool) == Some(true) {
        PermissionRule::wildcard_command(text, decision)
    } else {
        PermissionRule::command(words.into_iter().map(str::to_owned).collect(), decision)
    };
    Some(rule)
}
