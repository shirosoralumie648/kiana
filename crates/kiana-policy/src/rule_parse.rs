//! CLI 和设置简写共用的权限规则文本解析。

use std::fmt;

use crate::domain::normalize_domain_host;
use crate::path_glob::{PathGlobPattern, parse_glob};
use crate::policy::{PermissionRule, RuleDecision};
use crate::request::ActionKind;

pub(crate) const ACTION_ORDER: [ActionKind; 6] = [
    ActionKind::Read,
    ActionKind::Write,
    ActionKind::Execute,
    ActionKind::Network,
    ActionKind::Mcp,
    ActionKind::Other,
];
pub(crate) const RULE_DIAGNOSTIC_RAW_LIMIT: usize = 200;

/// 权限规则文本的解析诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleDiagnostic {
    /// 设置里的点号路径。单独解析文本时为空。
    pub key_path: String,
    /// 原始输入，最多 200 个字符。
    pub raw: String,
    /// 稳定的诊断代码。
    pub code: String,
    /// 用户可读的诊断说明。
    pub message: String,
    /// 严重度。
    pub severity: RuleSeverity,
    /// 规则的处置结果。
    pub disposition: RuleDisposition,
}

impl RuleDiagnostic {
    /// 供会话和命令行汇总的单行摘要，包含诊断代码及可用的设置路径。
    pub fn summary(&self) -> String {
        if self.key_path.is_empty() {
            format!("{}: {}", self.code, self.message)
        } else {
            format!("{}: {}: {}", self.key_path, self.code, self.message)
        }
    }
}

impl fmt::Display for RuleDiagnostic {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.key_path, self.message)
    }
}

/// 权限规则诊断的严重度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleSeverity {
    /// 警告。
    Warning,
    /// 错误。
    Error,
}

/// 诊断对应的规则处置结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleDisposition {
    /// 接受规则。
    Accepted,
    /// 收紧为工具级规则。
    DowngradedToToolWide,
    /// 收紧为全局规则。
    DowngradedToGlobal,
    /// 丢弃规则。
    Dropped,
}

impl RuleDisposition {
    /// 稳定的处置结果文本。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::DowngradedToToolWide => "downgraded-to-tool-wide",
            Self::DowngradedToGlobal => "downgraded-to-global",
            Self::Dropped => "dropped",
        }
    }
}

/// 解析出的权限规则及其诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleParseOutcome {
    /// 可用的规则，包括 fail-closed 恢复生成的规则。
    pub rule: Option<PermissionRule>,
    /// 解析诊断。
    pub diagnostics: Vec<RuleDiagnostic>,
}

impl RuleParseOutcome {
    fn parsed(rule: impl Into<Option<PermissionRule>>) -> Self {
        Self {
            rule: rule.into(),
            diagnostics: Vec::new(),
        }
    }
}

struct RuleParser<'a> {
    raw: &'a str,
    decision: RuleDecision,
}

/// 解析一条带外部决策的权限规则文本。
pub fn parse_rule_spec(spec: &str, decision: RuleDecision) -> RuleParseOutcome {
    RuleParser {
        raw: spec,
        decision,
    }
    .parse(spec.trim())
}

impl RuleParser<'_> {
    fn parse(&self, spec: &str) -> RuleParseOutcome {
        if spec.is_empty() {
            return RuleParseOutcome::parsed(None);
        }
        if let Some((prefix, value)) = spec.split_once([':', '=']) {
            let value = value.trim();
            let rule = match prefix.to_ascii_lowercase().as_str() {
                "path" => return self.parse_path(value),
                "command" => nonempty(value).map(|text| legacy_command(text, self.decision)),
                "tool" => {
                    nonempty(value).map(|pattern| PermissionRule::tool(pattern, self.decision))
                }
                "exact" => nonempty(value)
                    .map(|command| PermissionRule::exact_command(command, self.decision)),
                "wildcard" => nonempty(value)
                    .map(|pattern| PermissionRule::wildcard_command(pattern, self.decision)),
                "argv" => nonempty(value)
                    .map(|text| PermissionRule::exact_argv(command_words(text), self.decision)),
                "glob" => return self.parse_glob(value),
                "domain" => return self.parse_domain(value, None),
                "approved" => {
                    return self.dropped("approved-not-creatable", "审批规则不能通过文本创建");
                }
                _ => return self.parse_unprefixed(spec),
            };
            return RuleParseOutcome::parsed(rule);
        }
        self.parse_unprefixed(spec)
    }

    fn parse_path(&self, value: &str) -> RuleParseOutcome {
        if let Some((list, prefix)) = action_spec(value) {
            let (Some(actions), Some(prefix)) = (parse_actions(list), nonempty(prefix.trim()))
            else {
                return self.dropped("invalid-entry-type", "路径规则的动作列表或前缀无效");
            };
            return RuleParseOutcome::parsed(PermissionRule::PathPrefix {
                prefix: prefix.into(),
                actions: Some(actions),
                decision: self.decision,
                reason: None,
            });
        }
        RuleParseOutcome::parsed(
            nonempty(value).map(|path| PermissionRule::path(path, self.decision)),
        )
    }

    fn parse_glob(&self, value: &str) -> RuleParseOutcome {
        // 保留 S1 对缺失动作或模式的处置。只有完整规则的非法模式才能按动作收紧。
        if let Some((list, glob)) = action_spec(value)
            && let Some(actions) = parse_actions(list)
            && !actions.is_empty()
            && nonempty(glob.trim()).is_some()
        {
            return self.parse_path_glob(glob, actions, None);
        }
        self.dropped("invalid-glob", "路径 glob 规则需要有效的动作列表和非空模式")
    }

    fn parse_path_glob(
        &self,
        source: &str,
        actions: Vec<ActionKind>,
        tool: Option<&str>,
    ) -> RuleParseOutcome {
        match parse_glob(source, actions.clone()) {
            Ok(pattern) => {
                let diagnostics = pattern
                    .unsupported_actions_diagnostic()
                    .into_iter()
                    .collect();
                RuleParseOutcome {
                    rule: Some(PermissionRule::PathGlob {
                        pattern,
                        decision: self.decision,
                        reason: None,
                    }),
                    diagnostics,
                }
            }
            Err(diagnostic) if let Some(tool) = tool => self.recover(
                Some(tool),
                &diagnostic.code,
                &diagnostic.message,
                self.error_severity(),
            ),
            Err(diagnostic) if self.decision == RuleDecision::Allow => {
                self.dropped(&diagnostic.code, &diagnostic.message)
            }
            Err(diagnostic) => self.diagnostic(
                Some(PermissionRule::PathGlob {
                    pattern: PathGlobPattern::unparsed(source.to_owned(), actions),
                    decision: self.decision,
                    reason: None,
                }),
                &diagnostic.code,
                &diagnostic.message,
                RuleSeverity::Error,
                RuleDisposition::DowngradedToToolWide,
            ),
        }
    }

    fn parse_domain(&self, host: &str, tool: Option<&str>) -> RuleParseOutcome {
        match normalize_domain_host(host) {
            Ok(host) => RuleParseOutcome::parsed(PermissionRule::Domain {
                host,
                decision: self.decision,
                reason: None,
            }),
            Err(error) => self.recover(
                Some(tool.unwrap_or("web_fetch")),
                "invalid-domain",
                error.message(),
                self.error_severity(),
            ),
        }
    }

    fn parse_unprefixed(&self, spec: &str) -> RuleParseOutcome {
        if looks_like_path(spec) {
            return RuleParseOutcome::parsed(PermissionRule::path(spec, self.decision));
        }
        if let Some(outcome) = self.parse_brackets(spec) {
            return outcome;
        }
        let rule = if spec.contains(char::is_whitespace) {
            legacy_command(spec, self.decision)
        } else {
            PermissionRule::tool(normalize_tool(spec), self.decision)
        };
        RuleParseOutcome::parsed(rule)
    }

    fn parse_brackets(&self, spec: &str) -> Option<RuleParseOutcome> {
        let mut brackets = unescaped_chars(spec).filter(|(_, ch)| matches!(ch, '(' | ')'));
        let (open, delimiter) = brackets.next()?;
        let name = &spec[..open];
        // 裸命令的参数可以带括号，工具名位置有空白时继续按旧命令规则解析。
        if name.contains(char::is_whitespace) {
            return None;
        }
        let tool = (!name.is_empty()
            && name
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || b"_.*-".contains(&ch)))
        .then(|| normalize_tool(name));
        let close = if delimiter == '(' {
            outer_close(brackets)
        } else {
            None
        };
        if let (Some(tool), Some(close)) = (tool.as_deref(), close)
            && close == spec.len() - 1
        {
            return Some(self.parse_tool_content(tool, &spec[open + 1..close]));
        }
        Some(self.recover(
            tool.as_deref(),
            "unbalanced-bracket",
            "规则的工具名或括号不完整",
            self.error_severity(),
        ))
    }

    fn parse_tool_content(&self, tool: &str, content: &str) -> RuleParseOutcome {
        let rule = match (tool, content) {
            (_, "" | "*") => PermissionRule::tool(tool, self.decision),
            ("bash", content) => bash_rule(&unescape_content(content), self.decision),
            ("read" | "grep" | "find" | "ls", content) => {
                return self.parse_path_glob(content, vec![ActionKind::Read], Some(tool));
            }
            ("edit" | "write" | "apply_patch", content) => {
                return self.parse_path_glob(content, vec![ActionKind::Write], Some(tool));
            }
            ("web_fetch", content) if let Some(host) = content.strip_prefix("domain:") => {
                return self.parse_domain(host, Some(tool));
            }
            (tool, _) => {
                return self.recover(
                    Some(tool),
                    "unknown-tool-content",
                    "此工具不支持这种规则内容",
                    RuleSeverity::Warning,
                );
            }
        };
        RuleParseOutcome::parsed(rule)
    }

    fn recover(
        &self,
        tool: Option<&str>,
        code: &str,
        message: &str,
        severity: RuleSeverity,
    ) -> RuleParseOutcome {
        let (rule, disposition) = match (self.decision, tool) {
            (RuleDecision::Allow, _) => (None, RuleDisposition::Dropped),
            (RuleDecision::Ask | RuleDecision::Deny, Some(tool)) => (
                Some(PermissionRule::tool(tool, self.decision)),
                RuleDisposition::DowngradedToToolWide,
            ),
            (RuleDecision::Ask | RuleDecision::Deny, None) => (
                Some(PermissionRule::tool("*", self.decision)),
                RuleDisposition::DowngradedToGlobal,
            ),
        };
        self.diagnostic(rule, code, message, severity, disposition)
    }

    fn error_severity(&self) -> RuleSeverity {
        match self.decision {
            RuleDecision::Allow => RuleSeverity::Warning,
            RuleDecision::Ask | RuleDecision::Deny => RuleSeverity::Error,
        }
    }

    fn dropped(&self, code: &str, message: &str) -> RuleParseOutcome {
        self.diagnostic(
            None,
            code,
            message,
            self.error_severity(),
            RuleDisposition::Dropped,
        )
    }

    fn diagnostic(
        &self,
        rule: Option<PermissionRule>,
        code: &str,
        message: &str,
        severity: RuleSeverity,
        disposition: RuleDisposition,
    ) -> RuleParseOutcome {
        RuleParseOutcome {
            rule,
            diagnostics: vec![RuleDiagnostic {
                key_path: String::new(),
                raw: self.raw.chars().take(RULE_DIAGNOSTIC_RAW_LIMIT).collect(),
                code: code.to_owned(),
                message: message.to_owned(),
                severity,
                disposition,
            }],
        }
    }
}

fn nonempty(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

fn action_spec(text: &str) -> Option<(&str, &str)> {
    strip_prefix_any(text, &["actions="])?.split_once(':')
}

fn strip_prefix_any<'a>(value: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|prefix| {
        let (head, rest) = value.split_at_checked(prefix.len())?;
        head.eq_ignore_ascii_case(prefix).then_some(rest)
    })
}

fn parse_actions(list: &str) -> Option<Vec<ActionKind>> {
    if list.trim().is_empty() {
        return Some(Vec::new());
    }
    list.split(',')
        .map(|action| {
            ACTION_ORDER
                .iter()
                .copied()
                .find(|kind| kind.as_str() == action.trim())
        })
        .collect()
}

fn normalize_tool(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    // 其它 D3 别名的小写拼写与内建工具名相同。
    match lower.as_str() {
        "glob" => "find".into(),
        "webfetch" => "web_fetch".into(),
        "websearch" => "web_search".into(),
        _ if lower.starts_with("mcp__") => name.to_owned(),
        _ => lower,
    }
}

fn command_words(command: &str) -> Vec<String> {
    command.split_whitespace().map(str::to_owned).collect()
}

fn legacy_command(text: &str, decision: RuleDecision) -> PermissionRule {
    if text.ends_with('*') {
        PermissionRule::wildcard_command(text, decision)
    } else {
        PermissionRule::command(command_words(text), decision)
    }
}

fn bash_rule(command: &str, decision: RuleDecision) -> PermissionRule {
    if let Some(prefix) = command.strip_suffix(":*").filter(|prefix| {
        !prefix.trim().is_empty() && !prefix.contains(['\r', '\n', '\u{2028}', '\u{2029}'])
    }) {
        return PermissionRule::command(command_words(prefix), decision);
    }
    if !command.ends_with(":*") && unescaped_chars(command).any(|(_, ch)| ch == '*') {
        return PermissionRule::wildcard_command(command, decision);
    }
    PermissionRule::exact_command(command, decision)
}

fn unescaped_chars(text: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut escaped = false;
    text.char_indices().filter(move |&(_, ch)| {
        let unescaped = !escaped;
        escaped = unescaped && ch == '\\';
        unescaped
    })
}

fn outer_close(brackets: impl Iterator<Item = (usize, char)>) -> Option<usize> {
    let mut depth = 1;
    for (index, ch) in brackets {
        if ch == '(' {
            depth += 1;
        } else {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

fn unescape_content(content: &str) -> String {
    let mut chars = content.chars().peekable();
    let mut result = String::with_capacity(content.len());
    while let Some(ch) = chars.next() {
        let ch = if ch == '\\' {
            chars
                .next_if(|next| matches!(next, '(' | ')' | '\\'))
                .unwrap_or(ch)
        } else {
            ch
        };
        result.push(ch);
    }
    result
}

/// 裸规则文本是否是路径。包括 Windows 盘符绝对路径与 UNC 路径。
fn looks_like_path(spec: &str) -> bool {
    if spec.starts_with(['/', '~', '$', '.']) || spec.starts_with("\\\\") {
        return true;
    }
    matches!(spec.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}
