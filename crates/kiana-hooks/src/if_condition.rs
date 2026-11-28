//! Hook `if` 条件的解析与匹配，支持 `ToolName` 和 `ToolName(content)`。
//!
//! 内容里的括号用 `\(` 和 `\)` 转义，闭合的 `)` 必须在末尾。空内容或 `*` 等价于
//! 纯工具名条件。内置工具名归一化为 Kiana 线格式（大小写不敏感，`Glob` → `find`，
//! `ApplyPatch` → `apply_patch`），`mcp__<server>__<tool>` 保留原样。
//!
//! Bash 和 PowerShell 支持命令内容匹配。其余工具在工具名匹配时返回 `true`，
//! 内容匹配在 S3 补齐。

use serde_json::Value;

use crate::event::HookEvent;

/// 支持 `if` 条件的事件。
pub const IF_SUPPORTED_EVENTS: [HookEvent; 4] = [
    HookEvent::PreToolUse,
    HookEvent::PostToolUse,
    HookEvent::PostToolUseFailure,
    HookEvent::PermissionRequest,
];

/// 事件是否支持 `if` 条件。
pub fn event_supports_if(event: HookEvent) -> bool {
    IF_SUPPORTED_EVENTS.contains(&event)
}

/// 把工具名归一化成 Kiana 线格式。未知工具返回 `None`。
pub fn normalize_tool_name(name: &str) -> Option<String> {
    let name = name.trim();
    if name.starts_with("mcp__") {
        return Some(name.to_owned());
    }

    let normalized = name.to_ascii_lowercase();
    match normalized.as_str() {
        "glob" => Some("find".to_owned()),
        "applypatch" => Some("apply_patch".to_owned()),
        "read" | "bash" | "powershell" | "edit" | "write" | "grep" | "find" | "ls"
        | "apply_patch" => Some(normalized),
        _ => None,
    }
}

/// `if` 文本的解析错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IfConditionError {
    /// 条件为空。
    #[error("`if` condition must not be empty")]
    Empty,
    /// 括号前没有工具名。
    #[error("`if` condition {0:?} is missing a tool name")]
    MissingToolName(String),
    /// 缺右括号，或右括号不在末尾。
    #[error("malformed `if` condition {0:?}: missing closing `)` at the end")]
    UnbalancedParens(String),
    /// 工具名未知。
    #[error("unknown tool name {0:?} in `if` condition")]
    UnknownTool(String),
}

/// 编译后的 `if` 条件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfCondition {
    tool: String,
    content: Option<String>,
}

impl IfCondition {
    /// 解析 `if` 文本。
    pub fn parse(text: &str) -> Result<Self, IfConditionError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(IfConditionError::Empty);
        }

        let (tool_name, content) = if let Some(open) = find_first_unescaped(trimmed, '(') {
            let Some(close) = find_last_unescaped(trimmed, ')')
                .filter(|&close| close > open && close == trimmed.len() - 1)
            else {
                return Err(IfConditionError::UnbalancedParens(text.to_owned()));
            };
            (&trimmed[..open], Some(&trimmed[open + 1..close]))
        } else {
            (trimmed, None)
        };

        if tool_name.trim().is_empty() {
            return Err(IfConditionError::MissingToolName(text.to_owned()));
        }
        let tool = normalize_tool_name(tool_name)
            .ok_or_else(|| IfConditionError::UnknownTool(tool_name.to_owned()))?;
        let content = content.and_then(|content| match unescape_rule_content(content).trim() {
            "" | "*" => None,
            content => Some(content.to_owned()),
        });

        Ok(Self { tool, content })
    }

    /// 归一化后的工具名。
    pub fn tool_name(&self) -> &str {
        &self.tool
    }

    /// 已去转义并去除首尾空白的内容模式。`None` 表示只看工具名。
    pub fn content(&self) -> Option<&str> {
        self.content.as_deref()
    }

    /// 该条件是否命中一次工具调用。
    pub fn matches(&self, tool_name: &str, tool_input: &Value) -> bool {
        if normalize_tool_name(tool_name).as_deref() != Some(self.tool_name()) {
            return false;
        }
        let Some(content) = self.content() else {
            return true;
        };

        match self.tool_name() {
            "bash" | "powershell" => tool_input["command"]
                .as_str()
                .is_some_and(|command| shell_rule_matches(content, command)),
            _ => true,
        }
    }
}

fn find_first_unescaped(text: &str, delimiter: char) -> Option<usize> {
    text.match_indices(delimiter)
        .find(|&(index, _)| is_unescaped_at(text, index))
        .map(|(index, _)| index)
}

fn find_last_unescaped(text: &str, delimiter: char) -> Option<usize> {
    text.rmatch_indices(delimiter)
        .find(|&(index, _)| is_unescaped_at(text, index))
        .map(|(index, _)| index)
}

fn is_unescaped_at(text: &str, index: usize) -> bool {
    text.as_bytes()[..index]
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count()
        .is_multiple_of(2)
}

fn unescape_rule_content(content: &str) -> String {
    let mut chars = content.chars().peekable();
    let mut unescaped = String::with_capacity(content.len());
    while let Some(character) = chars.next() {
        let character = if character == '\\' {
            chars
                .next_if(|next| matches!(next, '(' | ')' | '\\'))
                .unwrap_or(character)
        } else {
            character
        };
        unescaped.push(character);
    }
    unescaped
}

fn shell_rule_matches(pattern: &str, command: &str) -> bool {
    if let Some(prefix) = pattern
        .strip_suffix(":*")
        .filter(|prefix| !prefix.trim().is_empty())
    {
        return command
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(' '));
    }
    wildcard_matches(pattern, command)
}

fn wildcard_matches(pattern: &str, command: &str) -> bool {
    let mut chars = pattern.chars().peekable();
    let mut segments = Vec::new();
    let mut literal = String::new();
    while let Some(character) = chars.next() {
        match character {
            '*' => segments.push(std::mem::take(&mut literal)),
            '\\' => literal.push(
                chars
                    .next_if(|next| matches!(next, '*' | '\\'))
                    .unwrap_or(character),
            ),
            _ => literal.push(character),
        }
    }

    let Some((first, middle)) = segments.split_first() else {
        return command == literal;
    };
    let Some(mut remaining) = command
        .strip_prefix(first.as_str())
        .and_then(|command| command.strip_suffix(literal.as_str()))
    else {
        return false;
    };

    for segment in middle {
        let Some(index) = remaining.find(segment.as_str()) else {
            return false;
        };
        remaining = &remaining[index + segment.len()..];
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn condition_delimiters_respect_escape_parity() {
        assert!(matches!(
            IfCondition::parse(r"Bash(echo \)"),
            Err(IfConditionError::UnbalancedParens(_))
        ));
        let condition = IfCondition::parse(r"Bash(echo \\)").expect("even number of backslashes");
        assert_eq!(condition.content(), Some(r"echo \"));
        let condition =
            IfCondition::parse(r"Bash(echo \\\))").expect("escaped parenthesis inside content");
        assert_eq!(condition.content(), Some(r"echo \)"));
    }

    #[test]
    fn wildcard_segments_match_in_order_without_overlapping() {
        assert!(wildcard_matches("a*b*c", "abc"));
        assert!(wildcard_matches("a*b*c", "a xx b yy c"));
        assert!(!wildcard_matches("a*b*c", "a cb"));
        assert!(!wildcard_matches("ab*bc", "abc"));
        assert!(wildcard_matches("a**b", "ab"));
        assert!(wildcard_matches(r"echo \* *", "echo * a"));
        assert!(!wildcard_matches(r"echo \* *", "echo a b"));
        assert!(wildcard_matches(r"echo \\*", r"echo \test"));
        assert!(wildcard_matches(r"echo \x", r"echo \x"));
    }

    #[test]
    fn powershell_conditions_require_a_matching_command() {
        let condition = IfCondition::parse("PowerShell(Get-Item:*)").expect("valid condition");
        assert!(condition.matches(
            "powershell",
            &serde_json::json!({ "command": "Get-Item a" })
        ));
        assert!(!condition.matches(
            "powershell",
            &serde_json::json!({ "command": "get-item a" })
        ));
        assert!(!condition.matches("powershell", &serde_json::json!({ "command": 42 })));
        assert!(!condition.matches("powershell", &Value::Null));
    }
}
