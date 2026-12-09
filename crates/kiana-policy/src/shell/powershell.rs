use crate::command::{has_opaque_powershell_script, normalized_program};

/// 将注释替换为空白，使扫描、匹配和分词共享同一个注释边界。
pub(crate) fn strip_powershell_comments(command: &str) -> (String, bool) {
    let mut output = String::with_capacity(command.len());
    let mut chars = command.chars().peekable();
    let mut quote = None;
    let mut word_start = true;
    while let Some(character) = chars.next() {
        match (quote, character) {
            (None, '<') if chars.next_if_eq(&'#').is_some() => {
                if !skip_block_comment(&mut chars) {
                    return (output, true);
                }
                output.push(' ');
                word_start = true;
            }
            (None, '#') if word_start => {
                while chars.next_if(|next| !matches!(next, '\n' | '\r')).is_some() {}
            }
            (None, '`') if matches!(chars.peek(), Some('\n' | '\r')) => {
                if chars.next() == Some('\r') {
                    chars.next_if_eq(&'\n');
                }
            }
            (None | Some('"'), '`') => {
                output.push(character);
                output.extend(chars.next());
                word_start = false;
            }
            (Some(active), character) if active == character => {
                output.push(character);
                if chars.next_if_eq(&character).is_some() {
                    output.push(character);
                } else {
                    quote = None;
                }
            }
            (None, '\'' | '"') => {
                quote = Some(character);
                output.push(character);
                word_start = false;
            }
            _ => {
                output.push(character);
                word_start = quote.is_none()
                    && (character.is_whitespace()
                        || matches!(character, ';' | '|' | '&' | '(' | ')' | '{' | '}'));
            }
        }
    }
    (output, false)
}

fn skip_block_comment(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    while let Some(character) = chars.next() {
        if character == '#' && chars.next_if_eq(&'>').is_some() {
            return true;
        }
    }
    false
}

/// PowerShell 语句的粗分词：反引号转义、反斜杠字面量、`''`/`""` 引号转义。
///
/// 运算符（`;`/`|`/`&`/括号/花括号/重定向）在这里作为词边界处理；调用方
/// （`PermissionRule` 的 Deny/Ask 匹配）只关心每段开头的程序名。
pub(crate) fn powershell_words(command: &str) -> Vec<String> {
    let (command, _) = strip_powershell_comments(command);
    words(&command)
}

fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();
    let mut quote: Option<char> = None;

    while let Some(character) = chars.next() {
        match quote {
            Some(active) => {
                if active == '\'' {
                    if character == '\'' {
                        if chars.peek() == Some(&'\'') {
                            chars.next();
                            current.push('\'');
                        } else {
                            quote = None;
                        }
                    } else {
                        current.push(character);
                    }
                } else if character == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        current.push('"');
                    } else {
                        quote = None;
                    }
                } else if character == '`' {
                    // 双引号内反引号仍是转义符。
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                } else {
                    current.push(character);
                }
            }
            None => match character {
                '\'' | '"' => quote = Some(character),
                '`' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                // 反斜杠不是转义符：Windows 路径保持原样。
                '\\' => current.push(character),
                character if character.is_whitespace() => {
                    if !current.is_empty() {
                        words.push(std::mem::take(&mut current));
                    }
                }
                ';' | '|' | '&' | '(' | ')' | '{' | '}' | '<' | '>' => {
                    if !current.is_empty() {
                        words.push(std::mem::take(&mut current));
                    }
                }
                _ => current.push(character),
            },
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// PowerShell 命令段是否是“单一简单命令”（无管道/串联/子表达式/重定向/脚本块）。
pub(super) fn powershell_command_is_simple(command: &str) -> bool {
    let mut chars = command.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(character) = chars.next() {
        match quote {
            Some(active) => {
                if active == '\'' {
                    if character == '\'' {
                        if chars.peek() == Some(&'\'') {
                            chars.next();
                        } else {
                            quote = None;
                        }
                    }
                } else if character == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                    } else {
                        quote = None;
                    }
                } else if character == '`' {
                    chars.next();
                }
            }
            None => match character {
                '\'' | '"' => quote = Some(character),
                // 反引号转义的下一个字符本身不是运算符；末尾反引号不构成简单命令。
                '`' => {
                    if chars.next().is_none() {
                        return false;
                    }
                }
                // 反斜杠是普通字符（`.\src`、`C:\x` 都不是运算符）。
                '\\' => {}
                ';' | '|' | '&' | '(' | ')' | '{' | '}' | '>' | '<' => return false,
                '$' if chars.peek() == Some(&'(') => return false,
                _ => {}
            },
        }
    }
    true
}

#[derive(Debug, Default)]
pub(super) struct PowerShellScan {
    pub(super) has_unclosed_quote: bool,
    pub(super) unclosed_substitution: bool,
    pub(super) trailing_backtick: bool,
    pub(super) has_command_substitution: bool,
    pub(super) has_redirection: bool,
    pub(super) has_here_string: bool,
    pub(super) has_newline: bool,
    pub(super) has_opaque_syntax: bool,
}

/// 扫描 PowerShell 命令的引号/子表达式/here-string/换行状态。
pub(super) fn scan_power_shell(command: &str) -> PowerShellScan {
    let characters: Vec<char> = command.chars().collect();
    let mut scan = PowerShellScan {
        has_here_string: has_here_string(&characters),
        ..PowerShellScan::default()
    };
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
                if characters.get(index + 1).is_some() {
                    index += 2;
                    continue;
                }
                scan.trailing_backtick = true;
            } else if character == '$' && characters.get(index + 1) == Some(&'(') {
                scan.has_command_substitution = true;
                if !skip_balanced_parens_power_shell(&characters, index + 2) {
                    scan.unclosed_substitution = true;
                }
            }
            index += 1;
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            '`' => {
                if characters.get(index + 1).is_some() {
                    index += 2;
                    continue;
                }
                scan.trailing_backtick = true;
            }
            '\n' | '\r' => scan.has_newline = true,
            '<' | '>' => scan.has_redirection = true,
            '&' | '(' | ')' | '{' | '}' | '@' | ',' | '‘' | '’' | '“' | '”' | '–' | '—' | '―' =>
            {
                scan.has_opaque_syntax = true;
            }
            '$' if characters.get(index + 1) == Some(&'(') => {
                scan.has_command_substitution = true;
                if !skip_balanced_parens_power_shell(&characters, index + 2) {
                    scan.unclosed_substitution = true;
                }
                index += 1;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    if quote.is_some() {
        scan.has_unclosed_quote = true;
    }
    scan
}

pub(super) fn is_indirect_powershell_command(words: &[String]) -> bool {
    let Some(program) = words.first() else {
        return false;
    };
    let lowercase = program.to_ascii_lowercase();
    matches!(
        normalized_program(program).as_str(),
        "." | "invoke-expression"
            | "iex"
            | "invoke-command"
            | "icm"
            | "start-process"
            | "saps"
            | "start"
            | "cmd"
            | "add-type"
            | "new-object"
            | "import-module"
            | "ipmo"
            | "start-job"
            | "start-threadjob"
            | "set-location"
            | "push-location"
            | "pop-location"
            | "sl"
            | "cd"
            | "chdir"
            | "pushd"
            | "popd"
            | "set-alias"
            | "new-alias"
            | "sal"
            | "nal"
            | "set-item"
            | "copy-item"
            | "cpi"
            | "move-item"
            | "mi"
            | "rename-item"
            | "rni"
            | "new-item"
            | "ni"
    ) || [".ps1", ".cmd", ".bat"]
        .iter()
        .any(|suffix| lowercase.ends_with(suffix))
        || has_opaque_powershell_script(words)
        || words
            .iter()
            .any(|word| word == "--%" || word.contains("::"))
}

/// 字符位置是否是 PowerShell 的“词首”（`#` 只有词首才开启注释）。
fn powershell_word_start(characters: &[char], index: usize) -> bool {
    index == 0
        || characters
            .get(index.wrapping_sub(1))
            .is_some_and(|previous| {
                previous.is_whitespace()
                    || matches!(previous, ';' | '|' | '&' | '(' | ')' | '{' | '}')
            })
}

/// 是否存在 PowerShell here-string 头（`@"`/`@'` 必须紧跟换行）。
fn has_here_string(characters: &[char]) -> bool {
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
                index += 1;
            }
            index += 1;
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            '`' => index += 1,
            '@' if matches!(characters.get(index + 1), Some('"') | Some('\''))
                && powershell_word_start(characters, index)
                && matches!(characters.get(index + 2), Some('\n') | Some('\r')) =>
            {
                return true;
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// 跳过 `$(` 的配对括号；PowerShell 的反引号转义与 `""`/`''` 引号转义都要遵守。
fn skip_balanced_parens_power_shell(characters: &[char], start: usize) -> bool {
    let mut depth = 1usize;
    let mut index = start;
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
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return true;
                }
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// PowerShell 语句分段：`;`/CR/LF/`|`/`&` 与括号/脚本块都视为语句边界。
///
/// 与 POSIX 的关键差异：
/// - `\` 是普通字符，`\;` 里的 `;` **仍然**是语句分隔符；
/// - 反引号 `` ` `` 转义下一个字符，`` `; `` 不是分隔符；
/// - `''`/`""` 是引号内的字面量引号。
pub(crate) fn powershell_segments(command: &str) -> Vec<String> {
    split_raw_segments_power_shell(&strip_powershell_comments(command).0)
}

pub(super) fn split_raw_segments_power_shell(command: &str) -> Vec<String> {
    let characters: Vec<char> = command.chars().collect();
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut index = 0usize;

    let flush = |current: &mut String, segments: &mut Vec<String>| {
        if !current.trim().is_empty() {
            segments.push(current.trim().to_string());
        }
        current.clear();
    };

    while index < characters.len() {
        let character = characters[index];
        if let Some(active) = quote {
            current.push(character);
            if active == '\'' {
                if character == '\'' {
                    if characters.get(index + 1) == Some(&'\'') {
                        current.push('\'');
                        index += 2;
                        continue;
                    }
                    quote = None;
                }
            } else if character == '"' {
                if characters.get(index + 1) == Some(&'"') {
                    current.push('"');
                    index += 2;
                    continue;
                }
                quote = None;
            } else if character == '`'
                && let Some(next) = characters.get(index + 1)
            {
                current.push(*next);
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        match character {
            '\'' | '"' => {
                quote = Some(character);
                current.push(character);
            }
            // 反引号转义：`` `; `` 是字面量分号，不是语句分隔符。
            '`' => {
                current.push(character);
                if let Some(next) = characters.get(index + 1) {
                    current.push(*next);
                    index += 1;
                }
            }
            // 反斜杠是普通字符：`\;` 的 `;` 必须触发分段（审计中的绕过点）。
            '\\' => current.push(character),
            ';' | '\n' | '\r' => flush(&mut current, &mut segments),
            '|' => {
                flush(&mut current, &mut segments);
                if characters.get(index + 1) == Some(&'|') {
                    index += 1;
                }
            }
            '&' => {
                flush(&mut current, &mut segments);
                if characters.get(index + 1) == Some(&'&') {
                    index += 1;
                }
            }
            // 子表达式/脚本块的内部语句同样是可执行的；拆开让 Deny/Ask 能看到。
            '(' | ')' | '{' | '}' => flush(&mut current, &mut segments),
            _ => current.push(character),
        }
        index += 1;
    }
    flush(&mut current, &mut segments);
    segments
}
