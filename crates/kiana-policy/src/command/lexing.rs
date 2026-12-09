use super::heredoc::strip_heredoc_bodies;

/// 按 POSIX shell 的常见规则粗分词：处理单/双引号、反斜杠转义与空白。
///
/// 不做变量展开、通配符展开或运算符拆分。运算符由 [`command_is_simple`] 与
/// [`command_segments`] 单独处理。
pub(crate) fn shell_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = command.chars().peekable();
    let mut quote: Option<char> = None;

    while let Some(character) = chars.next() {
        match quote {
            Some(active) => {
                if character == active {
                    quote = None;
                } else if character == '\\'
                    && active == '"'
                    && let Some(next) = chars.next()
                {
                    current.push(next);
                } else {
                    current.push(character);
                }
            }
            None => match character {
                '\'' | '"' => quote = Some(character),
                // `$'…'`（ANSI-C 引用）与 `$"…"`（locale 引用）会真正展开出命令名：
                // `$'rm'` / `$'\x72\x6d'` 都是 `rm`。
                '$' if chars.peek() == Some(&'\'') => {
                    chars.next();
                    decode_ansi_c_quoted(&mut chars, &mut current);
                }
                '$' if chars.peek() == Some(&'"') => {
                    chars.next();
                    quote = Some('"');
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                character if character.is_whitespace() => {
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

/// 解码 `$'…'` 里的 C 风格转义（至少覆盖 `\n`、`\t`、`\r`、`\xHH` 与常见符号）。
///
/// 只影响分词结果，不是完整的 ANSI-C 实现；未识别的转义保留反斜杠与字符本身。
fn decode_ansi_c_quoted(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    current: &mut String,
) {
    while let Some(character) = chars.next() {
        match character {
            '\'' => return,
            '\\' => match chars.next() {
                Some('n') => current.push('\n'),
                Some('t') => current.push('\t'),
                Some('r') => current.push('\r'),
                Some('\\') => current.push('\\'),
                Some('\'') => current.push('\''),
                Some('"') => current.push('"'),
                Some(digit @ '0'..='7') => {
                    // 八进制：`\162\155` = `rm`。
                    let mut value = digit.to_digit(8).unwrap_or(0);
                    let mut digits = 1;
                    while digits < 3 {
                        let Some(next) = chars.peek().copied() else {
                            break;
                        };
                        let Some(next_digit) = next.to_digit(8) else {
                            break;
                        };
                        chars.next();
                        value = value * 8 + next_digit;
                        digits += 1;
                    }
                    if let Some(decoded) = char::from_u32(value) {
                        current.push(decoded);
                    }
                }
                Some('x') => {
                    let mut value = 0u32;
                    let mut digits = 0;
                    while digits < 2 {
                        let Some(next) = chars.peek().copied() else {
                            break;
                        };
                        let Some(digit) = next.to_digit(16) else {
                            break;
                        };
                        chars.next();
                        value = value * 16 + digit;
                        digits += 1;
                    }
                    if digits > 0 {
                        if let Some(decoded) = char::from_u32(value) {
                            current.push(decoded);
                        }
                    } else {
                        current.push('x');
                    }
                }
                Some(other) => {
                    current.push('\\');
                    current.push(other);
                }
                None => return,
            },
            other => current.push(other),
        }
    }
}

pub(super) fn backtick_end(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start + 1;
    while index < chars.len() {
        match chars[index] {
            '`' => return Some(index),
            '\\' => index += 2,
            _ => index += 1,
        }
    }
    None
}

/// `<<EOF`、`0<<EOF`、`<file`、`2>/dev/null`、`>&file` 这类重定向词（不是脚本文件
/// 操作数。`sh <<EOF 2>/dev/null` 的正文仍然从 stdin 执行）。
pub(super) fn is_redirection_word(word: &str) -> bool {
    let rest = word.trim_start_matches(|character: char| character.is_ascii_digit());
    rest.starts_with(['<', '>', '&'])
}

/// 跳过从 `start`（指向第一个 `(`）开始的 `((…))`，返回其后的下标。
pub(super) fn skip_arithmetic_expansion(characters: &[char], start: usize) -> usize {
    let mut depth = 0usize;
    let mut cursor = start;
    while cursor < characters.len() {
        match characters[cursor] {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return cursor + 1;
                }
            }
            _ => {}
        }
        cursor += 1;
    }
    characters.len()
}

/// 删除引号外的 `#` 注释（到行尾）。
///
/// 注释里出现的 `<<EOF`、`rm -rf /` 都不是命令；不剥离会把它们当成真实语法。
pub(crate) fn strip_shell_comments(command: &str) -> String {
    let mut quote = None;
    let mut ansi_c = false;
    strip_shell_comments_with_state(command, &mut quote, &mut ansi_c)
}

/// 携带引号状态的注释剥离：多行双引号/ANSI-C 引号跨行时，下一行开头的 `#`
/// 不是注释（`echo "begin\n# not a comment\nend"`）。
pub(super) fn strip_shell_comments_with_state(
    command: &str,
    quote_state: &mut Option<char>,
    ansi_c: &mut bool,
) -> String {
    let mut output = String::with_capacity(command.len());
    let mut chars = command.chars().peekable();
    let mut at_word_start = true;
    while let Some(character) = chars.next() {
        match *quote_state {
            Some(active) => {
                output.push(character);
                if *ansi_c {
                    // `$'…'` 内 `\'` 是转义引号，不结束引用。
                    if character == '\\' {
                        if let Some(next) = chars.next() {
                            output.push(next);
                        }
                    } else if character == '\'' {
                        *quote_state = None;
                        *ansi_c = false;
                    }
                } else if character == active {
                    *quote_state = None;
                } else if character == '\\'
                    && active == '"'
                    && let Some(next) = chars.next()
                {
                    output.push(next);
                }
                at_word_start = false;
            }
            None => {
                // `$'…'` 是 ANSI-C 引用，内部的 `\'` 不是结束引号。
                if character == '$' && chars.peek() == Some(&'\'') {
                    output.push(character);
                    if let Some(opening) = chars.next() {
                        output.push(opening);
                    }
                    *quote_state = Some('\'');
                    *ansi_c = true;
                    at_word_start = false;
                    continue;
                }
                if character == '#' && at_word_start {
                    while let Some(next) = chars.peek() {
                        if *next == '\n' {
                            break;
                        }
                        chars.next();
                    }
                    continue;
                }
                output.push(character);
                match character {
                    '\'' | '"' => {
                        *quote_state = Some(character);
                        at_word_start = false;
                    }
                    '\\' => {
                        if let Some(next) = chars.next() {
                            output.push(next);
                        }
                        at_word_start = false;
                    }
                    _ => {
                        at_word_start = character.is_whitespace()
                            || matches!(character, ';' | '|' | '&' | '(' | ')');
                    }
                }
            }
        }
    }
    output
}

/// 按 `;`、`|`、`&`、换行拆成独立命令段（引号内不拆，`2>&1` 不拆）。
///
/// 每段再用 [`shell_words`] 分词。重定向符仍留在段内，供写入路径提取使用。
/// heredoc 的正文不是命令，先剥掉再分段（否则脚本内容里的 `rm -rf /` 会误触灾难性
/// 判定）。
pub(crate) fn command_segments(command: &str) -> Vec<Vec<String>> {
    let command = strip_shell_comments(&strip_heredoc_bodies(command));
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();

    let flush = |current: &mut String, segments: &mut Vec<Vec<String>>| {
        if !current.trim().is_empty() {
            segments.push(shell_words(current));
        }
        current.clear();
    };

    while let Some(character) = chars.next() {
        match quote {
            Some(active) => {
                current.push(character);
                if character == active {
                    quote = None;
                } else if character == '\\'
                    && active == '"'
                    && let Some(next) = chars.next()
                {
                    current.push(next);
                }
            }
            None => match character {
                // `$'…'`：ANSI-C 引用内部可以出现 `\'`，不能让它提前结束引号状态。
                '$' if chars.peek() == Some(&'\'') => {
                    current.push(character);
                    if let Some(opening) = chars.next() {
                        current.push(opening);
                    }
                    loop {
                        match chars.next() {
                            Some('\\') => {
                                current.push('\\');
                                if let Some(next) = chars.next() {
                                    current.push(next);
                                }
                            }
                            Some('\'') => {
                                current.push('\'');
                                break;
                            }
                            Some(next) => current.push(next),
                            None => break,
                        }
                    }
                }
                '\'' | '"' => {
                    quote = Some(character);
                    current.push(character);
                }
                // 反斜杠 + 换行是行连接：shell 会把它整个删掉，不能当成命令分隔符，
                // 否则 `rm -rf \<newline>/` 会被拆成两段而漏掉根目录目标。
                '\\' if chars.peek() == Some(&'\n') => {
                    chars.next();
                }
                // 引号外的转义：`\"` 是字面量引号，不能让它开启引号模式（否则后面
                // 的 `;`/`|` 会被当成引号内容，复合命令被误判为简单命令）。
                '\\' => {
                    current.push(character);
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                ';' | '\n' => flush(&mut current, &mut segments),
                // `>|` 是 noclobber 重定向，不是管道。
                '|' if current.ends_with('>') => current.push(character),
                '|' => {
                    flush(&mut current, &mut segments);
                    if chars.peek() == Some(&'|') {
                        chars.next();
                    }
                }
                '&' if current.ends_with('>') || chars.peek() == Some(&'>') => {
                    current.push(character);
                }
                '&' => {
                    flush(&mut current, &mut segments);
                    if chars.peek() == Some(&'&') {
                        chars.next();
                    }
                }
                _ => current.push(character),
            },
        }
    }
    flush(&mut current, &mut segments);
    segments
}

/// 命令是否是一条**简单命令**（没有管道、重定向、命令串联、子 shell 或替换）。
///
/// `CommandPrefix` 规则只对简单命令生效；否则 `git status; rm -rf /` 会被
/// `["git", "status"]` 前缀放行。
pub(crate) fn command_is_simple(command: &str) -> bool {
    let mut chars = command.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(character) = chars.next() {
        match quote {
            Some(active) => {
                if character == active {
                    quote = None;
                } else if active == '"' {
                    // 双引号内 shell 仍会执行 `$(...)` 与反引号替换；单引号内不会。
                    if character == '\\' {
                        chars.next();
                    } else if character == '`' || (character == '$' && chars.peek() == Some(&'(')) {
                        return false;
                    }
                }
            }
            None => match character {
                // `$'…'` 内部的 `\'` 不是引号结束；整段也不构成运算符。
                '$' if chars.peek() == Some(&'\'') => {
                    chars.next();
                    loop {
                        match chars.next() {
                            Some('\\') => {
                                chars.next();
                            }
                            Some('\'') | None => break,
                            Some(_) => {}
                        }
                    }
                }
                '\'' | '"' => quote = Some(character),
                // 转义字符本身不是运算符：`\"` 是字面量引号，不能开启引号模式。
                '\\' => {
                    chars.next();
                }
                ';' | '|' | '&' | '>' | '<' | '\n' | '`' | '(' | ')' => return false,
                '$' if chars.peek() == Some(&'(') => return false,
                _ => {}
            },
        }
    }
    true
}

/// 从 `start`（指向 `(`）开始找匹配的 `)`，跳过引号与转义内的括号。
///
/// 不跳过引号会让 `$(echo ')'; rm -rf /)` 在引号里的 `)` 处提前结束，后半段命令
/// 就完全不被分析。
pub(crate) fn scan_paren_end(characters: &[char], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut cases = 0usize;
    let mut cursor = start;
    let mut quote: Option<char> = None;
    while cursor < characters.len() {
        if quote.is_none()
            && let Some(end) = skip_ansi_c_quote(characters, cursor)
        {
            cursor = end;
            continue;
        }
        if quote.is_none() && (cursor == start || !characters[cursor - 1].is_alphanumeric()) {
            let tail = &characters[cursor..];
            let keyword = |word: &[char]| {
                tail.starts_with(word)
                    && tail
                        .get(word.len())
                        .is_some_and(|c| c.is_whitespace() || matches!(c, ')' | ';'))
            };
            if keyword(&['c', 'a', 's', 'e']) {
                cases += 1;
            } else if keyword(&['e', 's', 'a', 'c']) {
                cases = cases.saturating_sub(1);
            }
        }
        let character = characters[cursor];
        match quote {
            Some(active) => {
                if character == active {
                    quote = None;
                } else if active == '"' && character == '\\' {
                    cursor += 1;
                }
            }
            None => match character {
                '\'' | '"' => quote = Some(character),
                '\\' => cursor += 1,
                '(' => depth += 1,
                ')' if cases == 0 || depth > 1 => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(cursor);
                    }
                }
                _ => {}
            },
        }
        cursor += 1;
    }
    None
}

/// 若 `characters[index..]` 以 `$'…'` 开始，返回闭合引号之后的下标（`\'` 不算闭合）。
pub(super) fn skip_ansi_c_quote(characters: &[char], index: usize) -> Option<usize> {
    if characters.get(index) != Some(&'$') || characters.get(index + 1) != Some(&'\'') {
        return None;
    }
    let mut cursor = index + 2;
    while cursor < characters.len() {
        match characters[cursor] {
            '\\' => cursor += 2,
            '\'' => return Some(cursor + 1),
            _ => cursor += 1,
        }
    }
    None
}

/// `>`/`2>`/`1>>`/`&>` 这类**单独成词**、目标在下一个词里的重定向操作符。
///
/// 带 fd 前缀的形式（`2> file`）必须识别，否则目标路径不会进入权限判断，`touch
/// /workspace/ok && echo x 2> /root/.bashrc` 会被整条放行。
pub(super) fn is_redirect_operator(word: &str) -> bool {
    let rest = word.trim_start_matches(|character: char| character.is_ascii_digit());
    matches!(rest, ">" | ">>" | ">|" | "&>" | "&>>" | ">&" | ">>&")
}

/// 词是否是重定向前缀；`Some(true)` 表示目标单独成词（`> file`）。
pub(super) fn redirection_prefix(word: &str) -> Option<bool> {
    let rest = word.trim_start_matches(|character: char| character.is_ascii_digit());
    if rest.is_empty() || !rest.starts_with(['<', '>', '&']) {
        return None;
    }
    Some(matches!(
        rest,
        "<" | ">" | ">>" | ">|" | "&>" | "&>>" | ">&" | "<&" | "<<" | "<<-" | "<<<"
    ))
}
