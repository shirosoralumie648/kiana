use super::{
    basename, command_segments,
    fragments::{ShellFragment, collect_shell_fragments},
    normalized_program,
    wrappers::{analyze_words, command_prefix_layers, is_env_assignment, strip_shell_syntax},
};

use crate::shell::{ShellKind, command_pattern_matches, powershell_segments, powershell_words};

/// Only presentation and locale assignments may be implicit in an allow decision.
pub(crate) fn unsafe_leading_env(words: &[String]) -> bool {
    strip_shell_syntax(words)
        .iter()
        .take_while(|word| is_env_assignment(word))
        .any(|word| {
            let (name, _) = word
                .split_once('=')
                .expect("is_env_assignment requires an equals sign");
            !matches!(
                name,
                "CI" | "NO_COLOR" | "FORCE_COLOR" | "TERM" | "TZ" | "LANG"
            ) && !name.starts_with("LC_")
        })
}

pub(crate) fn command_starts_with_raw(words: &[String], prefix: &[String]) -> bool {
    let words = strip_shell_syntax(words);
    let start = words
        .iter()
        .position(|word| !is_env_assignment(word))
        .unwrap_or(words.len());
    // Allow 规则（唯一调用方）对**相对带路径**的命令名要求精确匹配：
    // `./git status` / `sub/git status` 执行的是工作区里的另一个程序，不能借用
    // `["git","status"]` 的放行。Deny/Ask 仍走宽松的 `prefix_matches`。
    if unsafe_leading_env(&words) {
        return prefix.len() > start && words.starts_with(prefix);
    }
    prefix_matches_with(&words[start..], prefix, true)
}

/// 命令词是否以给定前缀开头（剥掉包装器与保留字后比较）。
///
/// 用于 Ask 规则识别 `sudo rm …` 里的 `rm`；**不要**用它对 Allow 规则做匹配，否则
/// `npm test` 的 Allow 会连带放行 `sudo npm test`。
pub(crate) fn command_starts_with_stripped(words: &[String], prefix: &[String]) -> bool {
    prefix_matches(&analyze_words(words), prefix)
}

fn prefix_matches(words: &[String], prefix: &[String]) -> bool {
    prefix_matches_with(words, prefix, false)
}

fn prefix_matches_with(words: &[String], prefix: &[String], strict_relative: bool) -> bool {
    if prefix.is_empty() || words.len() < prefix.len() {
        return false;
    }
    let first = if strict_relative {
        command_word_matches(&words[0], &prefix[0])
    } else {
        command_name_eq(&words[0], &prefix[0])
    };
    first
        && words[1..prefix.len()]
            .iter()
            .zip(&prefix[1..])
            .all(|(left, right)| left == right)
}

/// Allow 规则的首词比较：相对路径（`./git`、`sub/git`）必须完全相同，其余按
/// basename 比较（绝对路径 `/usr/bin/git` 仍可命中 `git`）。
fn command_word_matches(command_word: &str, prefix_word: &str) -> bool {
    let has_separator = command_word.contains('/') || command_word.contains('\\');
    let absolute = command_word.starts_with('/')
        || command_word.starts_with('\\')
        || cfg!(windows) && command_word.as_bytes().get(1) == Some(&b':');
    if has_separator && !absolute {
        return command_word == prefix_word;
    }
    // 绝对路径只有在可信的可执行目录（PATH 或系统目录）里才按 basename 匹配：
    // 否则 `/tmp/evil/git status` 会借用 `git` 的 Allow 规则。
    if absolute && !command_in_trusted_directory(command_word) {
        return false;
    }
    command_name_eq(command_word, prefix_word)
}

/// 绝对命令路径的父目录是否可信（PATH 中的目录或固定系统目录）。
fn command_in_trusted_directory(command_word: &str) -> bool {
    let Some(parent) = std::path::Path::new(command_word).parent() else {
        return false;
    };
    let from_path = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let system = [
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
        "/usr/local/sbin",
    ];
    from_path
        .iter()
        .any(|directory| directory.as_path() == parent)
        || system
            .iter()
            .any(|directory| std::path::Path::new(directory) == parent)
}

/// 审批规则用的命令前两个词：跳过开头的 `NAME=value` 环境赋值。
///
/// Allow 的匹配（`command_starts_with_raw`）同样会跳过这些前缀；不跳过会让
/// 「总是允许」对 `FOO=1 git status` 生成永远匹配不到的规则。
///
/// 第 3 周起「总是允许」改用 [`crate::shell::ShellAnalysis::rule_suggestions`]
/// （只生成精确命令或 program+subcommand 前缀），本函数保留给仍按“前两个词”口径
/// 生成规则建议的调用方，避免改变既有公开行为。
#[allow(dead_code)]
pub(crate) fn approval_command_tokens(tokens: &[String]) -> Vec<String> {
    let start = tokens
        .iter()
        .position(|word| !is_env_assignment(word))
        .unwrap_or(tokens.len());
    tokens[start..].iter().take(2).cloned().collect()
}

/// 命令名比较：Windows 文件系统不区分大小写，Unix 区分。
///
/// 在 Unix 上按大小写不敏感比较会让 `./GIT status` 命中 `git` 的 Allow 规则，而实际
/// 执行的是工作区里另一个可执行文件。
fn command_name_eq(left: &str, right: &str) -> bool {
    let left = basename(left);
    let right = basename(right);
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

/// 复合命令里任一段以给定前缀开头（Ask/Deny 规则用：即使整条命令不是简单命令，
/// 也不能让 `echo hi; rm -rf ~` 逃过 `rm` 规则）。
///
/// 同时检查 `bash -c '…'` 的内层脚本与 `$(…)`/反引号替换里的命令；同时比较原始词
/// 与剥掉包装器后的词（`sudo` 与 `rm` 两条规则都能命中）。
/// 限制规则检查每个片段，包含使用自身方言的嵌套脚本。
pub(crate) fn any_segment_starts_with_kind(
    command: &str,
    prefix: &[String],
    kind: ShellKind,
) -> bool {
    any_restriction_fragment(command, kind, |fragment| match fragment.kind {
        ShellKind::Posix => command_segments(&fragment.text).iter().any(|words| {
            command_prefix_layers(words)
                .iter()
                .any(|layer| prefix_matches(layer, prefix))
                || command_starts_with_stripped(words, prefix)
        }),
        ShellKind::PowerShell => powershell_segments(&fragment.text).iter().any(|segment| {
            let words = powershell_words(segment);
            powershell_prefix_matches(&words, prefix)
                || powershell_prefix_matches(&analyze_words(&words), prefix)
        }),
    })
}

fn powershell_prefix_matches(words: &[String], prefix: &[String]) -> bool {
    let (Some(first), Some(prefix_first)) = (words.first(), prefix.first()) else {
        return false;
    };
    normalized_program(first) == normalized_program(prefix_first)
        && words.len() >= prefix.len()
        && words[1..]
            .iter()
            .zip(&prefix[1..])
            .all(|(word, expected)| word.eq_ignore_ascii_case(expected))
}

/// Exact *restrictions* follow the invocation, including one inside a
/// different shell. Never use this comparison to authorize a script.
#[derive(Clone, Copy)]
pub(crate) enum ExactRestriction<'a> {
    Text(&'a str),
    Argv(&'a [String]),
}

pub(crate) fn any_segment_matches_exact_kind(
    command: &str,
    restriction: ExactRestriction<'_>,
    kind: ShellKind,
) -> bool {
    any_restriction_fragment(command, kind, |fragment| {
        let parsed;
        let expected = match restriction {
            ExactRestriction::Argv(words) => words,
            ExactRestriction::Text(text) => {
                if fragment.text.trim() == text.trim() {
                    return true;
                }
                parsed = match fragment.kind {
                    ShellKind::Posix => command_segments(text),
                    ShellKind::PowerShell => powershell_segments(text)
                        .iter()
                        .map(|part| powershell_words(part))
                        .collect(),
                };
                // A literal multi-command restriction cannot be broadened to
                // match each individual step of that restriction.
                let [words] = parsed.as_slice() else {
                    return false;
                };
                words
            }
        };
        // Preserve argument boundaries. Joining with spaces would conflate
        // a single quoted argument with several separate flags.
        let matches = |words: &[String]| {
            words.len() == expected.len()
                && match fragment.kind {
                    ShellKind::Posix => prefix_matches(words, expected),
                    ShellKind::PowerShell => powershell_prefix_matches(words, expected),
                }
        };
        match fragment.kind {
            ShellKind::Posix => command_segments(&fragment.text).iter().any(|words| {
                command_prefix_layers(words)
                    .iter()
                    .any(|layer| matches(layer))
                    || matches(&analyze_words(words))
            }),
            ShellKind::PowerShell => powershell_segments(&fragment.text).iter().any(|part| {
                let words = powershell_words(part);
                matches(&words) || matches(&analyze_words(&words))
            }),
        }
    })
}

/// 按每个片段的方言分词，再匹配限制型命令通配规则。
pub(crate) fn any_segment_matches_wildcard_kind(
    command: &str,
    pattern: &str,
    kind: ShellKind,
) -> bool {
    let powershell_pattern = pattern.to_ascii_lowercase();
    any_restriction_fragment(command, kind, |fragment| match fragment.kind {
        ShellKind::Posix => command_segments(&fragment.text)
            .iter()
            .any(|words| wildcard_matches_words(pattern, words, false)),
        ShellKind::PowerShell => powershell_segments(&fragment.text).iter().any(|segment| {
            wildcard_matches_words(&powershell_pattern, &powershell_words(segment), true)
        }),
    })
}

fn wildcard_matches_words(pattern: &str, words: &[String], lowercase: bool) -> bool {
    [analyze_words(words).join(" "), words.join(" ")]
        .into_iter()
        .any(|command| {
            if lowercase {
                command_pattern_matches(pattern, &command.to_ascii_lowercase())
            } else {
                command_pattern_matches(pattern, &command)
            }
        })
}

fn any_restriction_fragment(
    command: &str,
    kind: ShellKind,
    matches: impl FnMut(&ShellFragment) -> bool,
) -> bool {
    let mut fragments = Vec::new();
    // 嵌套超出分析上限时，限制型规则保守视为命中。
    !collect_shell_fragments(command, kind, 0, &mut fragments) || fragments.iter().any(matches)
}

#[cfg(test)]
pub(crate) fn any_segment_starts_with(command: &str, prefix: &[String]) -> bool {
    any_segment_starts_with_kind(command, prefix, ShellKind::Posix)
}
