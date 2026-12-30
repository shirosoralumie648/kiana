use super::{
    basename, command_segments,
    fragments::collect_command_fragments,
    heredoc::strip_heredoc_bodies,
    lexing::{
        is_redirection_word, redirection_prefix, skip_arithmetic_expansion, strip_shell_comments,
    },
    read_arguments::{read_operands, reads_file_list},
    wrappers::{analyze_words, command_prefix_layers},
};

/// 从命令里尽量提取会被**读取**的路径（`cat /etc/shadow` 这类操作数）。
///
/// 对已知命令识别文件操作数和选项值，其它命令采用路径形态启发式。
/// PathPrefix 的 Ask/Deny 规则同时检查读取与写入路径；Allow 只看写入路径
/// （工作区写策略通常允许读取区外文件）。
pub(crate) fn extract_read_paths(command: &str) -> Vec<String> {
    let mut fragments = Vec::new();
    collect_command_fragments(command, 0, &mut fragments);
    let mut paths = Vec::new();
    for fragment in &fragments {
        for segment in command_segments(fragment) {
            let words = without_output_redirections(analyze_words(&segment));
            for word in read_operands(&words) {
                if word.is_empty() || word == "-" || redirection_prefix(word).is_some() {
                    continue;
                }
                // 除 `$HOME…`/`${HOME}…` 外的变量展开会解析到 cwd，属于噪声。
                let expandable_home = word.starts_with("$HOME") || word.starts_with("${HOME}");
                if word.contains(['$', '`']) && !expandable_home {
                    continue;
                }
                paths.push(word.to_owned());
            }
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

fn without_output_redirections(words: Vec<String>) -> Vec<String> {
    let mut arguments = Vec::with_capacity(words.len());
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        let operator = word.trim_start_matches(|character: char| character.is_ascii_digit());
        if operator.starts_with('>') || operator.starts_with("&>") {
            if redirection_prefix(&word) == Some(true) {
                words.next();
            }
        } else {
            arguments.push(word);
        }
    }
    arguments
}

/// 提取写入路径并返回分析是否完整（嵌套超过上限时为 `false`）。
///
/// 调用方必须把 `false` 当作「路径集合不可信」处理（Allow 规则不能据此放行）。
pub(crate) fn extract_write_paths_with_completeness(command: &str) -> (Vec<String>, bool) {
    let mut fragments = Vec::new();
    let mut complete = collect_command_fragments(command, 0, &mut fragments);
    let mut paths = Vec::new();

    for fragment in &fragments {
        extract_write_paths_from_fragment(fragment, &mut paths, &mut complete);
    }

    // 含命令替换/变量的目标无法静态解析；`cd` 之后的相对路径也不再相对会话 cwd。
    // 这两种情况都让路径集合不可信（Allow 规则必须失效）。
    if paths.iter().any(|path| path.contains(['$', '`'])) {
        complete = false;
    }
    let changes_directory = fragments
        .iter()
        .any(|fragment| command_changes_directory(fragment));
    if changes_directory
        && (paths.iter().any(|path| is_relative_path(path))
            || extract_read_paths(command)
                .iter()
                .any(|path| is_relative_path(path)))
    {
        complete = false;
    }

    paths.sort();
    paths.dedup();
    (paths, complete)
}

/// 命令是否改变了后续命令的工作目录。
///
/// 除了字面 `cd`/`pushd`/`popd`（含 `builtin cd`），包装器自己的 chdir 选项同样改变
/// cwd：`env -C DIR cmd`、`sudo -D DIR cmd`、`unshare --wd DIR cmd`。识别不到会让
/// `cd` 之后的相对路径被当成本会话 cwd 下的路径，Allow 规则可能误放行。
fn command_changes_directory(command: &str) -> bool {
    for segment in command_segments(command) {
        for layer in command_prefix_layers(&segment) {
            let Some(first) = layer.first().map(|word| basename(word)) else {
                continue;
            };
            let is_cd = |word: &str| {
                matches!(word, "cd" | "pushd" | "popd" | "chdir")
                    || (cfg!(windows) && word.eq_ignore_ascii_case("cd"))
            };
            // PowerShell 的目录 cmdlet（Windows 与跨平台 pwsh 都可能出现）。
            let is_power_shell_cd = |word: &str| {
                matches!(
                    word.to_ascii_lowercase().as_str(),
                    "set-location" | "sl" | "push-location" | "pop-location"
                )
            };
            if is_cd(first) || is_power_shell_cd(first) {
                return true;
            }
            // `builtin cd DIR`：builtin 不是程序，后面才是真正执行的命令。
            if first == "builtin"
                && layer
                    .get(1)
                    .map(|word| basename(word))
                    .is_some_and(|word| is_cd(word) || is_power_shell_cd(word))
            {
                return true;
            }
            if matches!(first, "env" | "sudo" | "doas" | "unshare" | "nsenter") {
                for word in layer.iter().skip(1) {
                    let option = word.split('=').next().unwrap_or(word);
                    if matches!(option, "-C" | "--chdir" | "-D" | "--wd") {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn extract_write_paths_from_fragment(command: &str, paths: &mut Vec<String>, complete: &mut bool) {
    // 重定向必须从**原文**扫描：分词后引号信息丢失，`'http://x>y'` 会被误当成
    // 重定向写出 `<cwd>/y`，把真正的写入目标挤掉。
    paths.extend(redirection_targets_in(&strip_shell_comments(
        &strip_heredoc_bodies(command),
    )));
    for segment in command_segments(command) {
        // `xargs` 在 analyze_words 里会被当成包装器剥掉（`xargs rm` → `rm`），
        // 必须在原始段上识别它才能真正判断是否为间接写入。
        for layer in command_prefix_layers(&segment) {
            if layer.first().map(|word| basename(word)) != Some("xargs") {
                continue;
            }
            if let Some(inner) = layer
                .iter()
                .skip(1)
                .find(|word| !word.starts_with('-') && !is_redirection_word(word))
                && is_indirect_writer(inner)
            {
                *complete = false;
            }
        }

        let words = analyze_words(&segment);
        *complete &= !reads_file_list(&words);
        let Some(first) = words.first().map(|word| basename(word)) else {
            continue;
        };
        match first {
            "dd" => {
                paths.extend(
                    words
                        .iter()
                        .filter_map(|word| word.strip_prefix("of="))
                        .filter(|target| !target.is_empty())
                        .map(str::to_string),
                );
            }
            "tee" | "rm" | "mkdir" | "rmdir" | "touch" | "truncate" | "chmod" | "chown" => {
                paths.extend(
                    words
                        .iter()
                        .skip(1)
                        .filter(|word| !word.starts_with('-'))
                        .cloned(),
                );
            }
            // 原地编辑类：`sed -i`、`perl -pi`。脚本与文件操作数无法可靠区分，
            // 路径集合视为不完整（Allow 规则必须失效）；同时尽量收集路径样式
            // 的操作数供 Deny/Ask 匹配。
            "sed" => {
                if words.iter().skip(1).any(|word| {
                    (word.starts_with('-') && !word.starts_with("--") && word[1..].contains('i'))
                        || word == "--in-place"
                        || word.starts_with("--in-place=")
                }) {
                    *complete = false;
                    paths.extend(path_like_operands(&words));
                }
            }
            "perl" => {
                if words.iter().skip(1).any(|word| {
                    word.starts_with('-') && !word.starts_with("--") && word[1..].contains('i')
                }) {
                    *complete = false;
                    paths.extend(path_like_operands(&words));
                }
            }
            // 删除目标由表达式决定。输出型谓词的文件参数可以直接采集。
            "find" => {
                let (roots, deletes) = find_delete_targets(&words);
                if deletes {
                    paths.extend(roots);
                }
                for pair in words.windows(2) {
                    if matches!(
                        pair[0].as_str(),
                        "-fls" | "-fprint" | "-fprint0" | "-fprintf"
                    ) {
                        paths.push(pair[1].clone());
                    }
                }
            }
            "git" => extract_git_write_paths(&words, paths, complete),
            "curl" => {
                if let Some(target) = option_value(&words, &["-o", "--output"]) {
                    paths.push(target);
                }
            }
            "wget" => {
                if let Some(target) = option_value(&words, &["-O", "--output-document"]) {
                    paths.push(target);
                }
            }
            "mv" | "cp" | "ln" | "install" => {
                // `-t DIR` / `--target-directory DIR` / `--target-directory=DIR` 时
                // 最后一个非选项词是**源**，真正的目标目录由选项给出。
                if let Some(directory) = target_directory(&words) {
                    paths.push(directory);
                } else if let Some(destination) =
                    words.iter().rev().find(|word| !word.starts_with('-'))
                {
                    paths.push(destination.clone());
                }
            }
            _ => {}
        }
    }
}

// `git checkout -- PATH`、`git restore`、`git reset`、`git clean` 会覆盖或
// 删除工作区文件；`--` 之后是路径，其余形式的范围同样不可静态确定。
fn extract_git_write_paths(words: &[String], paths: &mut Vec<String>, complete: &mut bool) {
    let subcommand = words.get(1).map(String::as_str);
    if matches!(subcommand, Some("checkout" | "restore" | "reset" | "clean")) {
        *complete = false;
        if let Some(position) = words.iter().position(|word| word == "--") {
            paths.extend(
                words
                    .iter()
                    .skip(position + 1)
                    .filter(|word| !word.starts_with('-'))
                    .cloned(),
            );
        } else if subcommand == Some("checkout") {
            paths.extend(
                words
                    .iter()
                    .skip(2)
                    .filter(|word| is_path_like_operand(word))
                    .cloned(),
            );
        }
    }
}

/// `find` 的根操作数与表达式里有没有 `-delete`。
///
/// 先跳全局选项（`-H`/`-L`/`-P`、`-D`、`-O`、`--`），再取根操作数；表达式里
/// 只有谓词位置上的 `-delete` 才算动作，谓词（`-name`、`-type`…）的值不算。
pub(crate) fn find_delete_targets(words: &[String]) -> (Vec<String>, bool) {
    let mut index = 1;
    while index < words.len() {
        match words[index].as_str() {
            "--" => {
                index += 1;
                break;
            }
            "-H" | "-L" | "-P" => index += 1,
            "-D" => index += 2,
            word if word.starts_with("-D") || word.starts_with("-O") => index += 1,
            _ => break,
        }
    }
    let mut roots = Vec::new();
    while index < words.len()
        && !words[index].starts_with('-')
        && !words[index].starts_with(['(', '!', ')', ','])
    {
        roots.push(words[index].clone());
        index += 1;
    }
    (roots, find_expression_deletes(&words[index..]))
}

fn find_expression_deletes(expression: &[String]) -> bool {
    let mut index = 0;
    while index < expression.len() {
        match expression[index].as_str() {
            "-delete" => return true,
            "-exec" | "-execdir" | "-ok" | "-okdir" => {
                index += 1;
                while index < expression.len()
                    && expression[index] != ";"
                    && expression[index] != "+"
                {
                    index += 1;
                }
            }
            word if find_predicate_takes_argument(word) => {
                index += 2;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    false
}

fn find_predicate_takes_argument(word: &str) -> bool {
    matches!(
        word,
        "-amin"
            | "-anewer"
            | "-atime"
            | "-cmin"
            | "-cnewer"
            | "-ctime"
            | "-fprint"
            | "-fprint0"
            | "-fprintf"
            | "-fls"
            | "-fstype"
            | "-gid"
            | "-group"
            | "-ilname"
            | "-iname"
            | "-inum"
            | "-ipath"
            | "-iregex"
            | "-iwholename"
            | "-links"
            | "-lname"
            | "-maxdepth"
            | "-mindepth"
            | "-mmin"
            | "-mtime"
            | "-name"
            | "-newer"
            | "-path"
            | "-perm"
            | "-printf"
            | "-regex"
            | "-regextype"
            | "-samefile"
            | "-size"
            | "-type"
            | "-uid"
            | "-used"
            | "-user"
            | "-wholename"
            | "-xtype"
    ) || word.starts_with("-newer")
}

/// 看起来像路径的参数（绝对路径、`~`、显式相对路径或含目录分隔符）。
fn is_path_like_operand(word: &str) -> bool {
    word.starts_with('/')
        || word.starts_with('~')
        || word.starts_with(['.', '$'])
        || word.contains('/')
}

/// 命令的参数里，看起来像路径的非选项词（跳过命令名本身）。
fn path_like_operands(words: &[String]) -> Vec<String> {
    words
        .iter()
        .skip(1)
        .filter(|word| !word.starts_with('-') && is_path_like_operand(word))
        .cloned()
        .collect()
}

/// 通过 stdin/参数间接决定目标的写命令（`xargs rm`、`xargs mv` 等）。
fn is_indirect_writer(word: &str) -> bool {
    matches!(
        basename(word),
        "rm" | "rmdir" | "mv" | "cp" | "ln" | "install" | "chmod" | "chown" | "truncate" | "tee"
    )
}

/// 提取出的路径是否相对（不依赖 cwd 反而说明它需要 cwd 才能落盘）。
fn is_relative_path(path: &str) -> bool {
    !path.starts_with(['/', '~', '@']) && (!cfg!(windows) || path.as_bytes().get(1) != Some(&b':'))
}

/// 选项的取值：`-o FILE` / `-oFILE` / `--output FILE` / `--output=FILE`。
fn option_value(words: &[String], options: &[&str]) -> Option<String> {
    for (index, word) in words.iter().enumerate().skip(1) {
        for option in options {
            if word == option {
                return words.get(index + 1).cloned();
            }
            if let Some(rest) = word.strip_prefix(option) {
                if let Some(value) = rest.strip_prefix('=') {
                    if !value.is_empty() {
                        return Some(value.to_string());
                    }
                } else if option.len() == 2 && !rest.is_empty() {
                    return Some(rest.to_string());
                }
            }
        }
    }
    None
}

/// `-t DIR` / `--target-directory DIR` / `--target-directory=DIR` 的目标目录。
fn target_directory(words: &[String]) -> Option<String> {
    let mut index = 1;
    while index < words.len() {
        let word = &words[index];
        if word == "-t" || word == "--target-directory" {
            return words.get(index + 1).cloned();
        }
        // GNU getopt 的粘连形式 `-tDIR`。
        if let Some(directory) = word.strip_prefix("-t")
            && !directory.is_empty()
            && !directory.starts_with('-')
        {
            return Some(directory.to_string());
        }
        if let Some(directory) = word.strip_prefix("--target-directory=") {
            return Some(directory.to_string());
        }
        index += 1;
    }
    None
}

/// 一个词里的**所有**重定向目标。
///
/// `shell_words` 不拆运算符，所以 `echo x>/etc/passwd`、`>a>b`、`>a2>/b` 都是一个词。
/// bash 会依次执行每个重定向（最后一个生效），权限层必须看到全部目标，否则
/// `>/workspace/ok>/etc/passwd` 只会暴露第一个。
/// 从**原文**提取引号外的重定向目标（`>/a>/b`、`2>&1`、`&>/dev/null`）。
///
/// 不能基于 `shell_words` 的词：引号已经被剥掉，`'http://x>y'` 会被误当成重定向。
fn redirection_targets_in(command: &str) -> Vec<String> {
    let characters: Vec<char> = command.chars().collect();
    let mut targets = Vec::new();
    let mut index = 0;
    let mut quote: Option<char> = None;
    let mut ansi_c = false;
    while index < characters.len() {
        let character = characters[index];
        if let Some(active) = quote {
            if ansi_c {
                if character == '\\' {
                    index += 2;
                    continue;
                }
                if character == '\'' {
                    quote = None;
                    ansi_c = false;
                }
            } else if character == active {
                quote = None;
            } else if character == '\\' && active == '"' {
                index += 2;
                continue;
            }
            index += 1;
            continue;
        }
        match character {
            '$' if characters.get(index + 1) == Some(&'\'') => {
                quote = Some('\'');
                ansi_c = true;
                index += 2;
            }
            '\'' | '"' => {
                quote = Some(character);
                index += 1;
            }
            '\\' => index += 2,
            // 算术扩展里的 `<<`/`>` 是移位，不是重定向。
            '(' if characters.get(index + 1) == Some(&'(') => {
                index = skip_arithmetic_expansion(&characters, index);
            }
            '>' => {
                let (target, next) = redirection_target_at(&characters, index);
                if let Some(target) = target {
                    targets.push(target);
                }
                index = next;
            }
            '&' if characters.get(index + 1) == Some(&'>') => {
                let (target, next) = redirection_target_at(&characters, index);
                if let Some(target) = target {
                    targets.push(target);
                }
                index = next;
            }
            _ => index += 1,
        }
    }
    targets
}

/// `index` 指向 `>` 或 `&>`；返回目标（fd 复制为 `None`）与消耗到的下标。
fn redirection_target_at(characters: &[char], index: usize) -> (Option<String>, usize) {
    let mut cursor = if characters[index] == '&' {
        index + 2
    } else {
        index + 1
    };
    while cursor < characters.len() && matches!(characters[cursor], '>' | '|') {
        cursor += 1;
    }
    let mut ampersand = characters[index] == '&';
    if characters.get(cursor) == Some(&'&') {
        ampersand = true;
        cursor += 1;
    }
    while cursor < characters.len() && characters[cursor].is_whitespace() {
        cursor += 1;
    }
    // `>&1` / `2>&-`：fd 复制/关闭，没有文件目标。
    if ampersand
        && characters
            .get(cursor)
            .is_some_and(|character| character.is_ascii_digit() || *character == '-')
    {
        while characters
            .get(cursor)
            .is_some_and(|character| character.is_ascii_digit() || *character == '-')
        {
            cursor += 1;
        }
        return (None, cursor);
    }
    let mut target = String::new();
    let mut quote: Option<char> = None;
    while cursor < characters.len() {
        let character = characters[cursor];
        match quote {
            Some(active) => {
                if character == active {
                    quote = None;
                } else {
                    target.push(character);
                }
            }
            None => {
                if character.is_whitespace()
                    || matches!(character, ';' | '|' | '&' | '<' | '>' | '(' | ')')
                {
                    break;
                }
                match character {
                    '\'' | '"' => quote = Some(character),
                    '\\' => {
                        if let Some(next) = characters.get(cursor + 1) {
                            target.push(*next);
                            cursor += 1;
                        }
                    }
                    _ => target.push(character),
                }
            }
        }
        cursor += 1;
    }
    let target = (!target.is_empty()).then_some(target);
    (target, cursor)
}

/// 从命令里尽量提取会被写入的路径（红重定向、`tee`、常见写命令）。
///
/// 返回原始字符串，由 [`crate::PermissionRequest`] 按 cwd 解析。会同时检查
/// `bash -c '…'` 的内层脚本与 `$(…)`/反引号替换，避免「外层只看得到一半」。
/// 漏报是可接受的：执行类工具在 `accept-edits`/`default` 模式下仍会走 Ask；
/// 这里主要用于展示和路径规则。
#[cfg(test)]
pub(crate) fn extract_write_paths(command: &str) -> Vec<String> {
    extract_write_paths_with_completeness(command).0
}
