//! matcher 编译与匹配。
//!
//! 匹配语义：
//! - 空、`*`、`.*` → 匹配全部；
//! - 纯标识符（字母数字、`_`、`.`、`-`、`:`）与 `|` 分隔列表 → **精确名**匹配，
//!   不编译成正则（避免 `.` 被当成通配符）；
//! - 其它形式 → 正则（Rust `regex`，线性时间）；
//! - 匹配工具名时，精确匹配和正则默认不区分大小写，并识别常见工具别名；
//! - 事件没有可匹配字段时（`UserPromptSubmit` / `Stop`），任何 matcher 都视为匹配。

use regex::{Regex, RegexBuilder};

use crate::hooks::event::HookEvent;
use crate::hooks::if_condition::tool_name_aliases;

/// matcher 编译错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MatcherError {
    /// 正则语法错误。
    #[error("invalid hook matcher regex {pattern:?}: {message}")]
    InvalidRegex {
        /// 原始 matcher。
        pattern: String,
        /// 正则引擎的错误信息。
        message: String,
    },
}

#[derive(Debug, Clone)]
enum MatcherKind {
    All,
    Exact(Vec<String>),
    Regex(Regex),
}

/// 编译后的 matcher。`Clone` 代价低（`regex::Regex` 内部是 `Arc`）。
#[derive(Debug, Clone)]
pub struct HookMatcher {
    pattern: String,
    kind: MatcherKind,
    tool_names: bool,
}

impl HookMatcher {
    /// 编译区分大小写的文本 matcher。`None` / 空白 / `*` / `.*` 都匹配全部。
    pub fn compile(pattern: Option<&str>) -> Result<Self, MatcherError> {
        Self::compile_pattern(pattern, false)
    }

    /// 按事件的匹配字段编译 matcher。工具名匹配默认不区分大小写并识别别名。
    pub(crate) fn compile_for_event(
        pattern: Option<&str>,
        event: HookEvent,
    ) -> Result<Self, MatcherError> {
        Self::compile_pattern(pattern, event.matcher_field() == Some("tool_name"))
    }

    fn compile_pattern(pattern: Option<&str>, tool_names: bool) -> Result<Self, MatcherError> {
        let raw = pattern.unwrap_or("").trim();
        if raw.is_empty() || raw == "*" || raw == ".*" {
            return Ok(Self {
                pattern: raw.to_string(),
                kind: MatcherKind::All,
                tool_names,
            });
        }

        // 只含“名字字符”的 matcher 走精确匹配；`.` 允许出现，这样 `mcp.foo`
        // 不会因为正则的 `.` 通配而意外匹配 `mcpXfoo`。允许空白是为了
        // `bash | write` 这类带空格的列表；含 `*` 等字符时仍走正则。
        let simple = raw.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || ch.is_whitespace()
                || matches!(ch, '_' | '|' | '-' | '.' | ':')
        });
        if simple {
            let parts: Vec<String> = raw
                .split('|')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect();
            let kind = if parts.is_empty() {
                MatcherKind::All
            } else {
                MatcherKind::Exact(parts)
            };
            return Ok(Self {
                pattern: raw.to_string(),
                kind,
                tool_names,
            });
        }

        let regex = RegexBuilder::new(raw)
            .case_insensitive(tool_names)
            .build()
            .map_err(|error| MatcherError::InvalidRegex {
                pattern: raw.to_string(),
                message: error.to_string(),
            })?;
        Ok(Self {
            pattern: raw.to_string(),
            kind: MatcherKind::Regex(regex),
            tool_names,
        })
    }

    /// 原始 matcher 文本（审计 / 诊断用）。
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// 是否匹配。
    ///
    /// `subject` 为 `None` 表示事件没有可匹配字段，或者调用方没有提供该字段；
    /// 两种情况都按“匹配全部”处理，避免漏跑 hook。
    pub fn matches(&self, subject: Option<&str>) -> bool {
        let Some(subject) = subject else {
            return true;
        };
        let matches = |candidate: &str| match &self.kind {
            MatcherKind::All => true,
            MatcherKind::Exact(names) if self.tool_names => names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(candidate)),
            MatcherKind::Exact(names) => names.iter().any(|name| name == candidate),
            MatcherKind::Regex(regex) => regex.is_match(candidate),
        };
        matches(subject)
            || (self.tool_names && tool_name_aliases(subject).iter().copied().any(matches))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn matcher(pattern: Option<&str>) -> HookMatcher {
        HookMatcher::compile(pattern).expect("matcher compiles")
    }

    #[test]
    fn empty_and_star_match_everything() {
        for pattern in [None, Some(""), Some("  "), Some("*"), Some(".*")] {
            assert!(matcher(pattern).matches(Some("bash")));
            assert!(matcher(pattern).matches(None));
        }
    }

    #[test]
    fn exact_and_pipe_list_do_not_treat_dot_as_wildcard() {
        let mcp = matcher(Some("mcp.foo"));
        assert!(mcp.matches(Some("mcp.foo")));
        assert!(!mcp.matches(Some("mcpXfoo")));

        let list = matcher(Some("bash | write"));
        assert!(list.matches(Some("bash")));
        assert!(list.matches(Some("write")));
        assert!(!list.matches(Some("read")));
    }

    #[test]
    fn regex_patterns_compile_and_match() {
        let regex = matcher(Some("^(bash|powershell)$"));
        assert!(regex.matches(Some("bash")));
        assert!(regex.matches(Some("powershell")));
        assert!(!regex.matches(Some("read")));

        let prefix = matcher(Some("mcp__.*"));
        assert!(prefix.matches(Some("mcp__fs__read")));
        assert!(!prefix.matches(Some("bash")));
    }

    fn tool_matcher(pattern: &str) -> HookMatcher {
        HookMatcher::compile_for_event(Some(pattern), HookEvent::PreToolUse).expect("tool matcher")
    }

    #[test]
    fn tool_matchers_accept_the_quick_start_and_claude_code_names() {
        let quick_start = tool_matcher("Edit|Write");
        assert_eq!(quick_start.pattern(), "Edit|Write");
        assert!(quick_start.matches(Some("edit")));
        assert!(quick_start.matches(Some("write")));
        assert!(!quick_start.matches(Some("read")));

        for (matcher_name, tool_name) in [
            ("Bash", "bash"),
            ("Read", "read"),
            ("Grep", "grep"),
            ("Glob", "find"),
            ("WebFetch", "web_fetch"),
            ("MultiEdit", "multi_edit"),
            ("NotebookEdit", "notebook_edit"),
            ("ApplyPatch", "apply_patch"),
            ("Task", "task"),
        ] {
            assert!(tool_matcher(matcher_name).matches(Some(tool_name)));
            assert!(tool_matcher(tool_name).matches(Some(matcher_name)));
        }
    }

    #[test]
    fn tool_regexes_match_aliases_and_keep_regex_syntax() {
        let aliases = tool_matcher(r"^(WebFetch|NOTEBOOK_EDIT|Glob|\D+Patch)$");
        for tool in ["web_fetch", "NotebookEdit", "find", "apply_patch"] {
            assert!(aliases.matches(Some(tool)), "{tool}");
        }
        assert!(!aliases.matches(Some("read")));
        assert!(!aliases.matches(Some("123patch")));

        let prefix = tool_matcher("^MCP__.*$");
        assert!(prefix.matches(Some("mcp__fs__read")));
        assert!(!prefix.matches(Some("read")));
        assert!(tool_matcher("*").matches(Some("read")));
    }

    #[test]
    fn non_tool_matchers_preserve_case_and_do_not_expand_aliases() {
        for pattern in ["Glob", "^Glob$"] {
            let matcher = HookMatcher::compile_for_event(Some(pattern), HookEvent::SubagentStart)
                .expect("agent matcher");
            assert!(matcher.matches(Some("Glob")));
            assert!(!matcher.matches(Some("glob")));
            assert!(!matcher.matches(Some("find")));
        }
    }

    #[test]
    fn invalid_regex_is_a_typed_error() {
        let error = HookMatcher::compile(Some("([")).expect_err("invalid regex");
        match error {
            MatcherError::InvalidRegex { pattern, .. } => assert_eq!(pattern, "(["),
        }
    }

    #[test]
    fn missing_subject_matches_all() {
        assert!(matcher(Some("^bash$")).matches(None));
    }
}
