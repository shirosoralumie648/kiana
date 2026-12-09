use crate::shell::{ShellKind, powershell_segments, powershell_words, strip_powershell_comments};

use super::{
    basename, command_segments,
    destructive_paths::{
        contains_expanding_occurrence, is_block_device_path, is_root_like, is_windows_root_like,
    },
    fragments::{MAX_ANALYSIS_DEPTH, command_substitutions, powershell_command_substitutions},
    heredoc::strip_heredoc_bodies,
    lexing::{shell_words, skip_ansi_c_quote, strip_shell_comments},
    normalized_program,
    script_arguments::{
        eval_script_argument, herestring_script_argument, interpreter_program, is_shell_program,
        script_shell_kind, shell_script_argument, trap_script_argument, wrapper_script_argument,
    },
    wrappers::analyze_words,
};

/// 把引号外的 `$IFS` / `${IFS}` 展开成空格（默认 IFS 的词分割语义）。
///
/// 只处理默认 IFS：脚本重设 IFS 的情况极少，而且按空格展开只会让检测更保守。
fn expand_default_ifs(command: &str) -> String {
    let characters: Vec<char> = command.chars().collect();
    let mut output = String::with_capacity(command.len());
    let mut index = 0;
    let mut quote: Option<char> = None;
    let mut ansi_c = false;
    while index < characters.len() {
        let character = characters[index];
        if let Some(active) = quote {
            output.push(character);
            if ansi_c {
                if character == '\\' {
                    if let Some(next) = characters.get(index + 1) {
                        output.push(*next);
                        index += 1;
                    }
                } else if character == '\'' {
                    quote = None;
                    ansi_c = false;
                }
            } else if character == active {
                quote = None;
            } else if character == '\\'
                && active == '"'
                && let Some(next) = characters.get(index + 1)
            {
                output.push(*next);
                index += 1;
            }
            index += 1;
            continue;
        }
        if character == '$' && characters.get(index + 1) == Some(&'{') {
            if characters.get(index + 2) == Some(&'I')
                && characters.get(index + 3) == Some(&'F')
                && characters.get(index + 4) == Some(&'S')
                && characters.get(index + 5) == Some(&'}')
            {
                output.push(' ');
                index += 6;
                continue;
            }
        } else if character == '$'
            && characters.get(index + 1) == Some(&'I')
            && characters.get(index + 2) == Some(&'F')
            && characters.get(index + 3) == Some(&'S')
            && characters
                .get(index + 4)
                .is_none_or(|next| !next.is_ascii_alphanumeric() && *next != '_')
        {
            output.push(' ');
            index += 4;
            continue;
        }
        match character {
            '\'' | '"' => quote = Some(character),
            '\\' => {
                output.push(character);
                if let Some(next) = characters.get(index + 1) {
                    output.push(*next);
                    index += 1;
                }
                index += 1;
                continue;
            }
            _ => {}
        }
        output.push(character);
        index += 1;
    }
    output
}

/// 明显灾难性的命令；返回人类可读原因。
pub(crate) fn catastrophic_reason_kind(command: &str, kind: ShellKind) -> Option<String> {
    catastrophic_reason_at(command, kind, 0)
}

fn catastrophic_reason_at(command: &str, kind: ShellKind, depth: u8) -> Option<String> {
    if depth > MAX_ANALYSIS_DEPTH {
        // 嵌套过深时不能当作「安全」放行：按灾难性处理（fail-closed）。
        return Some("command nesting is too deep to analyze safely".to_string());
    }
    if kind == ShellKind::PowerShell {
        return catastrophic_powershell_reason(command, depth);
    }
    // 注释和 heredoc 正文不是命令。替换分析必须在剥离后的文本上做，否则
    // `echo done # note: $(rm -rf /)` 或引用 heredoc 里的 `$(rm -rf /)` 会被当成真命令。
    //
    // 分段仍交给 `command_segments`（它自己会剥离一次）：对已剥离文本再剥一次会把
    // 残留的 `<<EOF` 当成新的 heredoc，把后面的真实命令吞掉。
    // 默认 IFS 下 `${IFS}`/`$IFS` 会按空格分词；不展开会绕过
    // `rm${IFS}-rf${IFS}/` 这类写法。
    let expanded = expand_default_ifs(command);
    let cleaned = strip_shell_comments(&strip_heredoc_bodies(&expanded));
    // `echo $(rm -rf /)` / ``echo `rm -rf /` ``：替换里的命令同样会被执行。
    let substitutions = command_substitutions(&cleaned);
    for inner in &substitutions {
        if let Some(reason) = catastrophic_reason_at(inner, ShellKind::Posix, depth + 1) {
            return Some(reason);
        }
    }
    let lower = cleaned.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    if compact.contains(":(){:|:&};:") {
        return Some("fork bomb".to_string());
    }
    if pipes_remote_script_into_shell(&expanded) {
        return Some("piping a remote script into a shell".to_string());
    }

    for segment in command_segments(&expanded) {
        let words = analyze_words(&segment);
        let Some(first) = words.first().map(|word| basename(word)) else {
            continue;
        };
        if interpreter_program(first).is_some()
            && segment
                .iter()
                .skip(1)
                .any(|word| word.starts_with("<(") || word.starts_with("=("))
            && substitutions
                .iter()
                .any(|inner| direct_remote_download(inner))
        {
            return Some("executing a remote script via process substitution".to_string());
        }

        // `bash -c '…'` / `sh -c …` / `pwsh -Command …`：真正执行的是内层命令。
        if let Some(script) = shell_script_argument(&words)
            && let Some(reason) =
                catastrophic_reason_at(&script, script_shell_kind(&words), depth + 1)
        {
            return Some(reason);
        }
        // `eval "…"`：参数拼回命令串后同样会被执行。
        if let Some(script) = eval_script_argument(&words)
            && let Some(reason) = catastrophic_reason_at(&script, ShellKind::Posix, depth + 1)
        {
            return Some(reason);
        }
        // `bash <<< 'rm -rf /'`：here-string 同样作为脚本执行。
        if let Some(script) = herestring_script_argument(&words)
            && let Some(reason) = catastrophic_reason_at(script, ShellKind::Posix, depth + 1)
        {
            return Some(reason);
        }
        // `flock -c 'rm -rf /'` / `script -c 'rm -rf /'`：包装器自己把命令串交给
        // shell。必须用剥掉外层包装器后的 `words`（`sudo script -c …`）。
        if let Some(script) = wrapper_script_argument(&words)
            && let Some(reason) = catastrophic_reason_at(script, ShellKind::Posix, depth + 1)
        {
            return Some(reason);
        }
        if let Some(script) = trap_script_argument(&words)
            && let Some(reason) = catastrophic_reason_at(script, ShellKind::Posix, depth + 1)
        {
            return Some(reason);
        }

        if let Some(reason) =
            catastrophic_direct_command_reason(command, first, &words, &segment, ShellKind::Posix)
        {
            return Some(reason);
        }
    }
    None
}

fn direct_remote_download(command: &str) -> bool {
    command_segments(command).iter().any(|segment| {
        analyze_words(segment)
            .first()
            .is_some_and(|word| matches!(basename(word), "curl" | "wget"))
    })
}

fn catastrophic_powershell_reason(command: &str, depth: u8) -> Option<String> {
    let (cleaned, _) = strip_powershell_comments(command);
    for inner in powershell_command_substitutions(&cleaned) {
        if let Some(reason) = catastrophic_reason_at(&inner, ShellKind::PowerShell, depth + 1) {
            return Some(reason);
        }
    }
    for segment in powershell_segments(&cleaned) {
        let tokens = powershell_words(&segment);
        let words = analyze_words(&tokens);
        let Some(first) = words.first().map(|word| normalized_program(word)) else {
            continue;
        };
        if let Some(script) = shell_script_argument(&words)
            && let Some(reason) =
                catastrophic_reason_at(&script, script_shell_kind(&words), depth + 1)
        {
            return Some(reason);
        }
        if let Some(reason) = catastrophic_direct_command_reason(
            &cleaned,
            &first,
            &words,
            &tokens,
            ShellKind::PowerShell,
        ) {
            return Some(reason);
        }
    }
    None
}

fn catastrophic_direct_command_reason(
    command: &str,
    first: &str,
    words: &[String],
    segment: &[String],
    kind: ShellKind,
) -> Option<String> {
    if first == "rm" {
        // 短选项大小写不敏感：`-R` 与 `-r` 等价，`-f`/`-F` 同理。
        let short_flags = |word: &str| -> Option<String> {
            (word.starts_with('-') && !word.starts_with("--"))
                .then(|| word[1..].to_ascii_lowercase())
        };
        // GNU 长选项允许无歧义缩写：`--recurs`、`--forc`。
        let long_prefix = |name: &str| {
            words.iter().any(|word| {
                word.starts_with("--") && word.len() >= 4 && name.starts_with(word.as_str())
            })
        };
        let recursive = long_prefix("--recursive")
            || words
                .iter()
                .any(|word| short_flags(word).is_some_and(|flags| flags.contains('r')));
        let force = long_prefix("--force")
            || words
                .iter()
                .any(|word| short_flags(word).is_some_and(|flags| flags.contains('f')));
        let root = words.iter().skip(1).any(|word| {
            (is_root_like(word)
                || ((kind == ShellKind::PowerShell || cfg!(windows)) && is_windows_root_like(word)))
                && (!word.contains(['~', '$']) || contains_expanding_occurrence(command, word))
        });
        // 操作数是命令替换（`rm -rf $(echo /)`）时无法静态判断目标；递归 + 强制
        // 删除必须 fail-closed，否则会退化成 Ask 甚至被 Allow 放行。
        let dynamic_target = segment
            .iter()
            .any(|word| word.contains("$(") || word.contains('`'));
        if recursive && force && (root || dynamic_target) {
            return Some("recursive force-delete of the filesystem root".to_string());
        }
    }

    // PowerShell 等价物：Windows 上没有 POSIX 的 rm/mkfs 语义，命令名大小写不敏感。
    let lowercase_first = first.to_ascii_lowercase();
    if matches!(
        lowercase_first.as_str(),
        // PowerShell 命令名大小写不敏感：`RM`、`rmdir` 都是 Remove-Item 的别名。
        "remove-item" | "ri" | "del" | "erase" | "rm" | "rmdir" | "rd"
    ) {
        // PowerShell 接受参数名的唯一前缀（`-Rec`、`-Fo`）。必须按前缀判断：
        // 只要“某处含 r”就会把 `-Force` 误当成 `-Recurse`。
        let flag_prefix = |word: &str| -> Option<String> {
            let word = word.to_ascii_lowercase();
            let rest = word.strip_prefix('-')?;
            if rest.is_empty() || rest.starts_with('-') {
                return None;
            }
            Some(rest.split(':').next().unwrap_or(rest).to_string())
        };
        let has_flag = |name: &str| {
            words
                .iter()
                .filter_map(|word| flag_prefix(word))
                .any(|prefix| name.starts_with(&prefix))
        };
        let recursive = has_flag("recurse");
        let force = has_flag("force");
        let root = words.iter().skip(1).any(|word| {
            let path = word
                .strip_prefix('-')
                .and_then(|flag| flag.split_once(':'))
                .map_or(word.as_str(), |(_, path)| path);
            is_windows_root_like(path) || kind == ShellKind::PowerShell && is_root_like(path)
        });
        if recursive && force && root {
            return Some("recursive force-delete of the filesystem root".to_string());
        }
    }
    if matches!(
        lowercase_first.as_str(),
        "format-volume" | "clear-disk" | "initialize-disk"
    ) {
        return Some("formatting a disk".to_string());
    }

    if first == "mkfs" || first.starts_with("mkfs.") {
        return Some("formatting a filesystem".to_string());
    }
    if first == "dd"
        && words
            .iter()
            .any(|word| word.strip_prefix("of=").is_some_and(is_block_device_path))
    {
        return Some("writing block devices with dd".to_string());
    }
    if matches!(first, "shutdown" | "reboot" | "poweroff" | "halt") {
        return Some("shutting down the machine".to_string());
    }
    if first == "chmod" {
        let recursive = words.iter().any(|word| {
            word == "--recursive"
                || word
                    .strip_prefix('-')
                    .is_some_and(|flags| !flags.starts_with('-') && flags.contains('R'))
        });
        let world_writable = words
            .iter()
            .any(|word| word.contains("777") || word.contains("a+rwx"));
        let root = words.iter().any(|word| is_root_like(word));
        if recursive && world_writable && root {
            return Some("making the filesystem root world-writable".to_string());
        }
    }
    None
}

/// `curl … | sh` / `wget … | sudo bash` / `… | /bin/sh`：前一段是远端下载、后一段是
/// shell。按段判断而不是子串匹配，才能覆盖 `|  bash`、`|\tsh`、`| /bin/sh`、`| sudo sh`
/// 这些等价写法。
pub(super) fn pipes_remote_script_into_shell(command: &str) -> bool {
    // 同一组管道里，只要远端下载段之后（可跨 cat/tee 等）出现 shell，就按危险处理。
    pipeline_groups(command).iter().any(|group| {
        let mut seen_remote = false;
        for segment in group {
            let words = analyze_words(&shell_words(segment));
            let Some(first) = words.first().map(|word| basename(word)) else {
                continue;
            };
            if seen_remote && (is_shell_program(first) || interpreter_program(first).is_some()) {
                return true;
            }
            if matches!(first, "curl" | "wget") {
                seen_remote = true;
            }
        }
        false
    })
}

/// 按单个 `|`/`|&` 分组的管道段；`;`、`&&`、`||`、换行是组边界。
fn pipeline_groups(command: &str) -> Vec<Vec<String>> {
    let command = strip_shell_comments(&strip_heredoc_bodies(command));
    let characters: Vec<char> = command.chars().collect();
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut group: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        match quote {
            Some(active) => {
                current.push(character);
                if character == active {
                    quote = None;
                } else if active == '"'
                    && character == '\\'
                    && let Some(next) = characters.get(index + 1)
                {
                    current.push(*next);
                    index += 1;
                }
            }
            None => match character {
                '$' if characters.get(index + 1) == Some(&'\'') => {
                    if let Some(end) = skip_ansi_c_quote(&characters, index) {
                        current.extend(characters[index..end].iter());
                        index = end;
                        continue;
                    }
                    current.push(character);
                }
                '\'' | '"' => {
                    quote = Some(character);
                    current.push(character);
                }
                '\\' => {
                    current.push(character);
                    if let Some(next) = characters.get(index + 1) {
                        current.push(*next);
                        index += 1;
                    }
                }
                // `>|` 是 noclobber 覆盖重定向（`>|file`），不是管道。
                '|' if current.ends_with('>') && !current.ends_with(">>") => {
                    current.push(character);
                }
                '|' => {
                    if !current.trim().is_empty() {
                        group.push(std::mem::take(&mut current));
                    }
                    if matches!(characters.get(index + 1), Some('|')) {
                        // `||` 是逻辑或：结束本组。
                        groups.push(std::mem::take(&mut group));
                        index += 1;
                    } else if characters.get(index + 1) == Some(&'&') {
                        // `|&` 仍把输出交给下一段。
                        index += 1;
                    }
                }
                '&' if current.ends_with('>') || current.ends_with('<') => {
                    current.push(character);
                }
                '&' => {
                    if !current.trim().is_empty() {
                        group.push(std::mem::take(&mut current));
                    }
                    groups.push(std::mem::take(&mut group));
                    if characters.get(index + 1) == Some(&'&') {
                        index += 1;
                    }
                }
                '\n' if current.trim().is_empty() && !group.is_empty() => {}
                ';' | '\n' => {
                    if !current.trim().is_empty() {
                        group.push(std::mem::take(&mut current));
                    }
                    groups.push(std::mem::take(&mut group));
                }
                _ => current.push(character),
            },
        }
        index += 1;
    }
    if !current.trim().is_empty() {
        group.push(current);
    }
    groups.push(group);
    groups.retain(|group| !group.is_empty());
    groups
}

#[cfg(test)]
pub(crate) fn catastrophic_reason(command: &str) -> Option<String> {
    catastrophic_reason_kind(command, ShellKind::Posix)
}
