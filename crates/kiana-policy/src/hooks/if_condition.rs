//! Hook `if` 条件的解析与匹配，支持 `ToolName` 和 `ToolName(content)`。
//!
//! 内容里的括号用 `\(` 和 `\)` 转义，闭合的 `)` 必须在末尾。空内容或 `*` 等价于
//! 纯工具名条件。内置工具名归一化为 Kiana 线格式（大小写不敏感，`Glob` → `find`，
//! `ApplyPatch` → `apply_patch`），`mcp__<server>__<tool>` 保留原样。
//!
//! Bash 和 PowerShell 的 `:*` 前缀规则匹配子命令，通配规则直接匹配命令文本。
//! Edit、Write、Read 和 ApplyPatch 按路径 glob 匹配。

use std::path::{Component, Path, PathBuf};

use crate::path_glob::{GlobRoots, compile, parse_glob};
use crate::{ActionKind, ShellAnalysis, ShellKind};
use serde_json::Value;

use crate::hooks::event::HookEvent;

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

/// 归一化后的名称排在每组别名的首位，供 `if` 和工具名 matcher 共用。
pub(crate) fn tool_name_aliases(name: &str) -> &'static [&'static str] {
    const ALIASES: &[&[&str]] = &[
        &["find", "glob"],
        &["apply_patch", "applypatch"],
        &["web_fetch", "webfetch"],
        &["multi_edit", "multiedit"],
        &["notebook_edit", "notebookedit"],
    ];

    ALIASES
        .iter()
        .copied()
        .find(|aliases| aliases.iter().any(|alias| alias.eq_ignore_ascii_case(name)))
        .unwrap_or_default()
}

/// 把工具名归一化成 Kiana 线格式。未知工具返回 `None`。
pub fn normalize_tool_name(name: &str) -> Option<String> {
    let name = name.trim();
    if name.starts_with("mcp__") {
        return Some(name.to_owned());
    }
    if let Some(canonical) = tool_name_aliases(name).first() {
        return Some((*canonical).to_owned());
    }

    let normalized = name.to_ascii_lowercase();
    match normalized.as_str() {
        "read" | "bash" | "powershell" | "edit" | "write" | "grep" | "ls" | "task" => {
            Some(normalized)
        }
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

    pub(crate) fn supports_content(&self) -> bool {
        matches!(self.tool_name(), "bash" | "powershell") || self.is_path_tool()
    }

    fn is_path_tool(&self) -> bool {
        matches!(self.tool_name(), "edit" | "write" | "read" | "apply_patch")
    }

    /// 该条件是否命中一次工具调用。
    ///
    /// 此入口没有路径根，按路径匹配的内容条件一律不命中。runner 使用
    /// [`IfCondition::matches_with_roots`] 提供项目根和主目录。
    pub fn matches(&self, tool_name: &str, tool_input: &Value) -> bool {
        if self.is_path_tool() && self.content().is_some() {
            return false;
        }
        self.matches_with_roots(
            tool_name,
            tool_input,
            &GlobRoots {
                workspace_root: None,
                home: None,
            },
        )
    }

    /// 带路径根的匹配入口。
    pub fn matches_with_roots(
        &self,
        tool_name: &str,
        tool_input: &Value,
        roots: &GlobRoots<'_>,
    ) -> bool {
        if normalize_tool_name(tool_name).as_deref() != Some(self.tool_name()) {
            return false;
        }
        let Some(content) = self.content() else {
            return true;
        };

        match self.tool_name() {
            "bash" | "powershell" => tool_input
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|command| shell_rule_matches(content, command, self.tool_name())),
            "edit" | "write" | "read" => {
                let path = ["file_path", "path"]
                    .into_iter()
                    .find_map(|key| tool_input.get(key).and_then(Value::as_str));
                path_rule_matches(content, path.into_iter(), roots)
            }
            "apply_patch" => {
                let patch = ["patch", "input"]
                    .into_iter()
                    .find_map(|key| tool_input.get(key).and_then(Value::as_str));
                path_rule_matches(content, patch.into_iter().flat_map(patch_paths), roots)
            }
            _ => false,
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

fn shell_rule_matches(pattern: &str, command: &str, tool_name: &str) -> bool {
    if let Some(prefix) = pattern
        .strip_suffix(":*")
        .filter(|prefix| !prefix.trim().is_empty())
    {
        let analysis =
            ShellAnalysis::analyze_with_kind(command, ShellKind::from_tool_name(tool_name));
        let matches_prefix = |text: &str| {
            text.trim_start()
                .strip_prefix(prefix)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
        };
        return analysis
            .subcommands
            .iter()
            .any(|subcommand| matches_prefix(&subcommand.text))
            || ((analysis.subcommands.is_empty() || !analysis.is_trustworthy())
                && matches_prefix(command));
    }
    wildcard_matches(pattern, command)
}

fn patch_paths(patch: &str) -> impl Iterator<Item = &str> {
    let mut in_update = false;
    patch.lines().filter_map(move |line| {
        // 更新块中行首的空格标识上下文，保留它以区分正文和文件头。
        let line = if in_update { line } else { line.trim_start() };
        let (header, path) = line.split_once(':')?;
        match header {
            "*** Add File" | "*** Delete File" => in_update = false,
            "*** Update File" => in_update = true,
            "*** Move to" => {}
            _ => return None,
        }
        let path = path.trim();
        (!path.is_empty()).then_some(path)
    })
}

fn path_rule_matches<'a>(
    pattern: &str,
    mut paths: impl Iterator<Item = &'a str>,
    roots: &GlobRoots<'_>,
) -> bool {
    let Ok(parsed) = parse_glob(pattern, vec![ActionKind::Write]) else {
        return false;
    };
    let Ok(compiled) = compile(&parsed, roots) else {
        return false;
    };

    // 路径匹配器同时检查词法路径和可解析的真实路径。
    paths.any(|path| {
        normalize_tool_path(Path::new(path), roots).is_some_and(|path| compiled.matches_path(&path))
    })
}

/// 相对路径按工作区根拼接，`~` 按主目录展开，再词法消解 `.` 和 `..`。
fn normalize_tool_path(path: &Path, roots: &GlobRoots<'_>) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(rest) = path.strip_prefix("~") {
        roots.home?.join(rest)
    } else {
        roots.workspace_root?.join(path)
    };
    if !absolute.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            _ => normalized.push(component.as_os_str()),
        }
    }
    Some(normalized)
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
        assert!(condition.matches(
            "powershell",
            &serde_json::json!({ "command": "Get-Location; \tGet-Item\ta" })
        ));
        assert!(!condition.matches("powershell", &serde_json::json!({ "command": 42 })));
        assert!(!condition.matches("powershell", &Value::Null));
    }

    #[test]
    fn shell_prefix_rule_matches_subcommands_at_whitespace_boundaries() {
        let condition = IfCondition::parse("Bash(git commit:*)").expect("valid condition");
        for (command, expected) in [
            ("git commit -m x", true),
            (" git commit", true),
            ("git commit\t-m x", true),
            ("git commit\u{2003}-m x", true),
            ("git commit -m x && rm -rf /", true),
            ("git status; git commit -m x", true),
            ("git commit -m 'x", true),
            ("git status; git commitx", false),
            ("echo 'git commit -m x'", false),
        ] {
            assert_eq!(
                condition.matches("bash", &serde_json::json!({ "command": command })),
                expected,
                "command: {command}"
            );
        }
    }

    #[test]
    fn path_conditions_fail_closed_without_roots() {
        let condition = IfCondition::parse("Edit(**/src/**)").expect("valid condition");
        assert!(!condition.matches("edit", &serde_json::json!({ "file_path": "src/a.rs" })));
        assert!(!condition.matches("edit", &serde_json::json!({})));
        assert!(!condition.matches("write", &serde_json::json!({ "content": "x" })));
        let absolute = IfCondition::parse("Edit(//src/**)").expect("valid condition");
        assert!(!absolute.matches("edit", &serde_json::json!({ "file_path": "/src/a.rs" })));
        let read = IfCondition::parse("Read(**/src/**)").expect("valid condition");
        assert!(!read.matches("read", &serde_json::json!({ "file_path": "src/a.rs" })));
    }
}
