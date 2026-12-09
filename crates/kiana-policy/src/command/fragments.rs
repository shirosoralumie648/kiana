use super::{
    command_segments,
    heredoc::strip_heredoc_bodies,
    lexing::{backtick_end, scan_paren_end, strip_shell_comments},
    script_arguments::{
        eval_script_argument, herestring_script_argument, script_shell_kind, shell_script_argument,
        trap_script_argument, wrapper_script_argument,
    },
    wrappers::analyze_words,
};
use crate::shell::{ShellKind, powershell_segments, powershell_words, strip_powershell_comments};

pub(super) struct ShellFragment {
    pub(super) text: String,
    pub(super) kind: ShellKind,
}

/// 带方言的片段让嵌套解释器按自己的词法参加 Deny/Ask 匹配。
pub(super) fn collect_shell_fragments(
    command: &str,
    kind: ShellKind,
    depth: u8,
    out: &mut Vec<ShellFragment>,
) -> bool {
    if depth > MAX_ANALYSIS_DEPTH {
        return false;
    }
    out.push(ShellFragment {
        text: command.to_owned(),
        kind,
    });
    match kind {
        ShellKind::Posix => collect_posix_children(command, depth, out),
        ShellKind::PowerShell => collect_powershell_children(command, depth, out),
    }
}

/// PowerShell 的命令片段：命令本身 + `$(…)` 子表达式里的脚本 + `pwsh -Command` 内层。
///
/// 返回 `false` 表示嵌套超过上限，调用方按命中处理（fail-closed）。
fn collect_powershell_children(command: &str, depth: u8, out: &mut Vec<ShellFragment>) -> bool {
    let mut complete = true;
    for inner in powershell_command_substitutions(&strip_powershell_comments(command).0) {
        complete &= collect_shell_fragments(&inner, ShellKind::PowerShell, depth + 1, out);
    }
    for segment in powershell_segments(command) {
        let words = analyze_words(&powershell_words(&segment));
        if let Some(script) = shell_script_argument(&words) {
            complete &= collect_shell_fragments(&script, script_shell_kind(&words), depth + 1, out);
        }
    }
    complete
}

/// 提取 PowerShell `$(…)` 子表达式内容（单引号内不展开，双引号内仍可展开）。
pub(super) fn powershell_command_substitutions(command: &str) -> Vec<String> {
    let characters: Vec<char> = command.chars().collect();
    let mut substitutions = Vec::new();
    let mut index = 0usize;
    let mut quote: Option<char> = None;
    while index < characters.len() {
        let character = characters[index];
        if let Some(active) = quote {
            if active == '\'' {
                if character == '\'' {
                    if characters.get(index + 1) == Some(&'\'') {
                        index += 2;
                        continue;
                    }
                    quote = None;
                }
            } else if character == '"' {
                if characters.get(index + 1) == Some(&'"') {
                    index += 2;
                    continue;
                }
                quote = None;
            } else if character == '`' {
                index += 2;
                continue;
            } else if character == '$'
                && characters.get(index + 1) == Some(&'(')
                && let Some((inner, next)) = powershell_parenthesized(&characters, index + 2)
            {
                substitutions.push(inner);
                index = next;
                continue;
            }
            index += 1;
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            '`' => {
                index += 2;
                continue;
            }
            '$' if characters.get(index + 1) == Some(&'(') => {
                if let Some((inner, next)) = powershell_parenthesized(&characters, index + 2) {
                    substitutions.push(inner);
                    index = next;
                    continue;
                }
            }
            _ => {}
        }
        index += 1;
    }
    substitutions
}

/// 从 `$(` 之后的位置读取到配对 `)`，返回（内部文本，右括号之后的索引）。
fn powershell_parenthesized(characters: &[char], start: usize) -> Option<(String, usize)> {
    let mut depth = 1usize;
    let mut index = start;
    let mut inner = String::new();
    let mut quote: Option<char> = None;
    while index < characters.len() {
        let character = characters[index];
        if let Some(active) = quote {
            inner.push(character);
            if active == '\'' {
                if character == '\'' {
                    if characters.get(index + 1) == Some(&'\'') {
                        inner.push('\'');
                        index += 2;
                        continue;
                    }
                    quote = None;
                }
            } else if character == '"' {
                if characters.get(index + 1) == Some(&'"') {
                    inner.push('"');
                    index += 2;
                    continue;
                }
                quote = None;
            } else if character == '`'
                && let Some(next) = characters.get(index + 1)
            {
                inner.push(*next);
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                inner.push(character);
            }
            '`' => {
                inner.push(character);
                if let Some(next) = characters.get(index + 1) {
                    inner.push(*next);
                    index += 2;
                    continue;
                }
            }
            '(' => {
                depth += 1;
                inner.push(character);
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((inner, index + 1));
                }
                inner.push(character);
            }
            _ => inner.push(character),
        }
        index += 1;
    }
    None
}

/// 收集命令本身、它的 `$(…)`/反引号替换内容，以及 `shell -c` 的内层脚本。
///
/// 返回 `false` 表示嵌套超过分析上限：调用方应保守处理（不能当成「没有内层命令」）。
pub(super) fn collect_command_fragments(command: &str, depth: u8, out: &mut Vec<String>) -> bool {
    let mut fragments = Vec::new();
    let complete = collect_shell_fragments(command, ShellKind::Posix, depth, &mut fragments);
    out.extend(
        fragments
            .into_iter()
            .filter_map(|fragment| (fragment.kind == ShellKind::Posix).then_some(fragment.text)),
    );
    complete
}

fn collect_posix_children(command: &str, depth: u8, out: &mut Vec<ShellFragment>) -> bool {
    // 与灾难性分析保持一致：注释与 heredoc 正文不是命令，不能拿来匹配 Deny/Ask 规则。
    // 分段仍用原文交给 `command_segments`（避免二次剥离误吞后续命令）。
    let cleaned = strip_shell_comments(&strip_heredoc_bodies(command));
    let mut complete = true;
    for inner in command_substitutions(&cleaned) {
        complete &= collect_shell_fragments(&inner, ShellKind::Posix, depth + 1, out);
    }
    for segment in command_segments(command) {
        let words = analyze_words(&segment);
        if let Some(script) = shell_script_argument(&words) {
            complete &= collect_shell_fragments(&script, script_shell_kind(&words), depth + 1, out);
        }
        if let Some(script) = eval_script_argument(&words) {
            complete &= collect_shell_fragments(&script, ShellKind::Posix, depth + 1, out);
        }
        if let Some(script) = herestring_script_argument(&words) {
            complete &= collect_shell_fragments(script, ShellKind::Posix, depth + 1, out);
        }
        if let Some(script) = wrapper_script_argument(&words) {
            complete &= collect_shell_fragments(script, ShellKind::Posix, depth + 1, out);
        }
        if let Some(script) = trap_script_argument(&words) {
            complete &= collect_shell_fragments(script, ShellKind::Posix, depth + 1, out);
        }
    }
    complete
}

/// 嵌套分析的最大深度；超过后按「无法可靠分析」保守处理。
pub(super) const MAX_ANALYSIS_DEPTH: u8 = 32;

/// 提取 `$(…)`、`<(…)`/`>(…)` 与反引号里的命令（单引号内不展开）。
pub(super) fn command_substitutions(command: &str) -> Vec<String> {
    let characters: Vec<char> = command.chars().collect();
    let mut substitutions = Vec::new();
    let mut index = 0;
    let mut quote: Option<char> = None;
    let mut ansi_c = false;
    while index < characters.len() {
        let character = characters[index];
        if let Some(active) = quote {
            // `$'…'` 内的替换不展开，`\'` 也不结束引用。
            if ansi_c {
                if character == '\\' {
                    index += 2;
                } else {
                    if character == '\'' {
                        quote = None;
                        ansi_c = false;
                    }
                    index += 1;
                }
                continue;
            }
            if character == active {
                quote = None;
                index += 1;
                continue;
            }
            if active == '\'' {
                index += 1;
                continue;
            }
            // 双引号内仍有替换，但反斜杠转义不构成替换。
            if character == '\\' {
                index += 2;
                continue;
            }
        } else {
            match character {
                '$' if characters.get(index + 1) == Some(&'\'') => {
                    quote = Some('\'');
                    ansi_c = true;
                    index += 2;
                    continue;
                }
                '\'' | '"' => {
                    quote = Some(character);
                    index += 1;
                    continue;
                }
                '\\' => {
                    index += 2;
                    continue;
                }
                _ => {}
            }
        }
        if character == '$'
            && characters.get(index + 1) == Some(&'(')
            && let Some(end) = scan_paren_end(&characters, index + 1)
        {
            substitutions.push(characters[index + 2..end].iter().collect());
            index = end + 1;
            continue;
        }
        // 进程替换 `<(cmd)` / `>(cmd)`（包括 Zsh 的 `=(cmd)`）只在引号外成立。
        if quote.is_none()
            && matches!(character, '<' | '>' | '=')
            && characters.get(index + 1) == Some(&'(')
            && let Some(end) = scan_paren_end(&characters, index + 1)
        {
            substitutions.push(characters[index + 2..end].iter().collect());
            index = end + 1;
            continue;
        }
        if character == '`'
            && let Some(end) = backtick_end(&characters, index)
        {
            let mut inner = String::new();
            let mut body = characters[index + 1..end].iter().copied().peekable();
            while let Some(c) = body.next() {
                if c == '\\' && matches!(body.peek(), Some('`' | '$' | '\\' | '\n')) {
                    if let Some(escaped) = body.next()
                        && escaped != '\n'
                    {
                        inner.push(escaped);
                    }
                } else {
                    inner.push(c);
                }
            }
            substitutions.push(inner);
            index = end + 1;
            continue;
        }
        index += 1;
    }
    substitutions
}
