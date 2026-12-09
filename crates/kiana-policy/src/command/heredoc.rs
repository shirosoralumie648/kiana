use std::collections::VecDeque;

use super::{
    basename,
    lexing::{
        backtick_end, is_redirect_operator, is_redirection_word, scan_paren_end, shell_words,
        skip_arithmetic_expansion, strip_shell_comments_with_state,
    },
    script_arguments::is_shell_program,
    wrappers::analyze_words,
};

pub(crate) fn strip_heredoc_bodies(command: &str) -> String {
    scan_heredocs(command).stripped
}

pub(crate) struct HeredocScan {
    pub(crate) stripped: String,
    pub(crate) unknown: bool,
}

struct Heredoc {
    delimiter: String,
    strip_tabs: bool,
    quoted: bool,
}

/// 保留会执行的正文及数据正文中的命令替换。每行可排队多个重定向，按出现顺序消费。
pub(crate) fn scan_heredocs(command: &str) -> HeredocScan {
    let mut output = String::with_capacity(command.len());
    let mut pending = VecDeque::<Heredoc>::new();
    let mut keep_body = false;
    let mut unknown = false;
    let mut body = String::new();
    // 引号可以跨行（`echo "begin\nx <<EOF\nend"`），heredoc 检测必须携带状态，
    // 否则双引号里的 `<<EOF` 会开启一个假的 heredoc，吞掉后面的真实命令。
    let mut quote = None;
    let mut ansi_c = false;
    for line in command.split_inclusive('\n') {
        if let Some(document) = pending.front() {
            let body_line = line.trim_end_matches('\n').trim_end_matches('\r');
            let candidate = if document.strip_tabs {
                body_line.trim_start_matches('\t')
            } else {
                body_line
            };
            if candidate == document.delimiter {
                append_heredoc_expansions(&body, &mut output);
                body.clear();
                pending.pop_front();
                continue;
            }
            if keep_body {
                output.push_str(line);
            } else if !document.quoted {
                body.push_str(line);
            }
            continue;
        }
        // 头部先去掉注释再找 `<<`：否则注释里的 `<<EOF` 会开启一个假的 heredoc，
        // 而 `#EOF` 这样的 delimiter 行又会被当成注释删掉、导致正文永不结束。
        let starts_in_quote = quote.is_some();
        let header = strip_shell_comments_with_state(line, &mut quote, &mut ansi_c);
        // 行首仍在上一行未闭合的引号里时，本行的 `<<` 只是引号内容。
        if !starts_in_quote {
            let (documents, malformed) = heredoc_delimiters(&header);
            unknown |= malformed;
            if !documents.is_empty() {
                keep_body = line_runs_stdin_script(header.trim_end_matches(['\n', '\r']));
                unknown |= keep_body || quote.is_some() || header.trim_end().ends_with('\\');
                pending.extend(documents);
            }
        }
        output.push_str(line);
    }
    append_heredoc_expansions(&body, &mut output);
    HeredocScan {
        stripped: output,
        unknown: unknown || !pending.is_empty(),
    }
}

fn append_heredoc_expansions(body: &str, output: &mut String) {
    let chars: Vec<char> = body.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let start = index;
        let end = match chars[index] {
            '\\' if matches!(chars.get(index + 1), Some('$' | '`' | '\\' | '\n')) => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => scan_paren_end(&chars, index + 1),
            '`' => backtick_end(&chars, index),
            _ => {
                index += 1;
                continue;
            }
        };
        index = end.map_or(chars.len(), |end| end + 1);
        output.extend(&chars[start..index]);
        output.push('\n');
    }
}

/// 这一行的 heredoc 是否喂给某个 shell 执行。
///
/// heredoc 属于**本行最后一个命令**：`echo hi; sh <<EOF` 仍然会执行正文。按引号外的
/// `;`/`&`/`|` 拆成多段逐段判断，任一段以「从 stdin 读脚本的 shell」开头就保留正文。
fn line_runs_stdin_script(line: &str) -> bool {
    let characters: Vec<char> = line.chars().collect();
    let mut trailing_pipe = false;
    let mut start = 0usize;
    let mut index = 0;
    let mut quote: Option<char> = None;
    while index < characters.len() {
        let character = characters[index];
        match quote {
            Some(active) => {
                if character == active {
                    quote = None;
                } else if active == '"' && character == '\\' {
                    index += 1;
                }
            }
            None => match character {
                // `$'…'`：ANSI-C 引用，`\'` 不结束引用，内部的 `;`/`|` 也不分段。
                '$' if characters.get(index + 1) == Some(&'\'') => {
                    index += 2;
                    while index < characters.len() {
                        match characters[index] {
                            '\\' => index += 2,
                            '\'' => {
                                index += 1;
                                break;
                            }
                            _ => index += 1,
                        }
                    }
                    continue;
                }
                '\'' | '"' => quote = Some(character),
                '\\' => index += 1,
                ';' | '|' | '&' | '\n' => {
                    let piece = characters[start..index].iter().collect::<String>();
                    if heredoc_body_is_executed(&piece) {
                        return true;
                    }
                    trailing_pipe = character == '|'
                        && characters.get(index.wrapping_sub(1)) != Some(&'|')
                        || character == '&' && trailing_pipe && start == index;
                    start = index + 1;
                }
                _ => {}
            },
        }
        index += 1;
    }
    let tail = characters[start..].iter().collect::<String>();
    trailing_pipe && tail.trim().is_empty() || heredoc_body_is_executed(&tail)
}

/// heredoc 的正文是否会作为脚本被执行（`sh <<EOF`、`bash -s <<EOF`）。
///
/// 只看头部命令：剥掉包装器后第一个词是 shell，并且没有脚本文件操作数（不含 `<` 的
/// 非选项词），说明 shell 从 stdin 读脚本。
fn heredoc_body_is_executed(header: &str) -> bool {
    // 先剥掉 `(`、`then` 等 shell 语法与包装器：`(sh <<EOF`、`then sh <<EOF` 同样执行正文。
    let words = analyze_words(&shell_words(header));
    let Some(first) = words.first().map(|word| basename(word)) else {
        return false;
    };
    // `eval sh <<EOF`：eval 的参数是另一条命令。
    if first == "eval" {
        return true;
    }
    // `. /dev/stdin <<EOF` / `source /dev/fd/0`：正文作为脚本执行。
    if matches!(first, "." | "source") {
        return words.iter().skip(1).any(|word| is_stdin_path(word));
    }
    // `$SHELL <<EOF` / `${SHELL} <<EOF`：变量可能指向 shell，按「会执行正文」处理
    // （fail-closed；否则正文里的命令完全不被分析）。
    if !is_shell_program(first) && !first.starts_with('$') {
        return false;
    }
    // 选项后面跟着的值（`-o pipefail`、`--init-file f`）不是脚本文件操作数。
    let mut index = 1;
    let mut read_stdin = false;
    let mut options = true;
    while index < words.len() {
        let word = &words[index];
        if is_redirection_word(word) {
            index += 1;
            // `> file` / `2> file` / `<< EOF` 的目标单独成词，也要跳过。
            let operator = word.trim_start_matches(|character: char| character.is_ascii_digit());
            // 只有操作符与目标分处两个词时才跳过目标（`<< EOF`、`> file`）；
            // `<<EOF` / `2>/dev/null` 的目标是粘连的。
            let separate_target =
                is_redirect_operator(word) || matches!(operator, "<" | "<<" | "<<-");
            if separate_target && index < words.len() {
                index += 1;
            }
            continue;
        }
        // `bash +x <<EOF`：`+` 开头的同样是 shell 自身的选项，不是脚本文件。
        if options && word == "--" {
            options = false;
            index += 1;
            continue;
        }
        if options && word.starts_with(['-', '+']) {
            index += 1;
            // `bash -c <script>` / `pwsh -Command <script>`：脚本来自参数，紧跟其后的
            // heredoc 只是喂给脚本的 stdin 数据（`bash -c cat <<EOF` 不会执行正文）。
            if word.eq_ignore_ascii_case("-command") || is_short_option_with_c(word) {
                return false;
            }
            read_stdin |= word
                .strip_prefix('-')
                .is_some_and(|flags| !flags.starts_with('-') && flags.contains('s'));
            if shell_option_takes_value(word) && index < words.len() {
                index += 1;
            }
            continue;
        }
        // `/dev/stdin` 等仍是 stdin；其它非选项词才是脚本文件。
        return read_stdin || is_stdin_path(word);
    }
    true
}

/// 短选项里是否带 `-c`（`-c`、`-lc`、`-ec` 等）。
fn is_short_option_with_c(word: &str) -> bool {
    word.starts_with('-')
        && !word.starts_with("--")
        && word[1..].chars().any(|character| character == 'c')
}

/// 指向 stdin 的伪文件（`sh /dev/stdin <<EOF` 仍从 stdin 读脚本）。
fn is_stdin_path(word: &str) -> bool {
    matches!(word, "/dev/stdin" | "/dev/fd/0" | "/proc/self/fd/0")
}

/// shell 自身的、会吃下一个词的选项。
fn shell_option_takes_value(option: &str) -> bool {
    matches!(
        option,
        "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file" | "-c"
    )
}

/// 在一行里找 `<<WORD` / `<<-WORD`（引号外，跳过 `<<<` herestring）。
fn heredoc_delimiters(line: &str) -> (Vec<Heredoc>, bool) {
    let characters: Vec<char> = line.chars().collect();
    let mut index = 0;
    let mut quote: Option<char> = None;
    let mut documents = Vec::new();
    let mut malformed = false;
    while index < characters.len() {
        let character = characters[index];
        if let Some(active) = quote {
            if character == active {
                quote = None;
            } else if character == '\\' && active == '"' {
                index += 1;
            }
            index += 1;
            continue;
        }
        match character {
            // `$'…'`：ANSI-C 引用，`\'` 不结束引用，其中的 `<<` 不是 heredoc。
            '$' if characters.get(index + 1) == Some(&'\'') => {
                index += 2;
                while index < characters.len() {
                    match characters[index] {
                        '\\' => index += 2,
                        '\'' => {
                            index += 1;
                            break;
                        }
                        _ => index += 1,
                    }
                }
            }
            '\'' | '"' => {
                quote = Some(character);
                index += 1;
            }
            '\\' => index += 2,
            // 算术扩展 `$((…))` / `((…))` 里的 `<<` 是左移，不是 heredoc。
            '(' if characters.get(index + 1) == Some(&'(') => {
                index = skip_arithmetic_expansion(&characters, index);
            }
            '<' if characters.get(index + 1) == Some(&'<') => {
                if characters.get(index + 2) == Some(&'<') {
                    index += 3;
                    continue;
                }
                let mut cursor = index + 2;
                let strip_tabs = characters.get(cursor) == Some(&'-');
                if strip_tabs {
                    cursor += 1;
                }
                while cursor < characters.len() && characters[cursor].is_whitespace() {
                    cursor += 1;
                }
                let mut delimiter = String::new();
                let mut quoted = false;
                let mut delimiter_quote: Option<char> = None;
                while cursor < characters.len() {
                    let current = characters[cursor];
                    match delimiter_quote {
                        Some(active) if current == active => delimiter_quote = None,
                        Some(_) => delimiter.push(current),
                        None if current == '\'' || current == '"' => {
                            quoted = true;
                            delimiter_quote = Some(current);
                        }
                        None if current.is_whitespace()
                            || matches!(current, ';' | '|' | '&' | '>' | '<' | '(' | ')') =>
                        {
                            break;
                        }
                        // `<<\EOF` 的 delimiter 是 `EOF`（反斜杠只表示「不展开」）。
                        None if current == '\\' => {
                            quoted = true;
                            if let Some(next) = characters.get(cursor + 1) {
                                delimiter.push(*next);
                                cursor += 1;
                            }
                        }
                        None => delimiter.push(current),
                    }
                    cursor += 1;
                }
                if delimiter_quote.is_some() || (delimiter.is_empty() && !quoted) {
                    malformed = true;
                } else {
                    documents.push(Heredoc {
                        delimiter,
                        strip_tabs,
                        quoted,
                    });
                }
                index = cursor;
            }
            _ => index += 1,
        }
    }
    (documents, malformed)
}
