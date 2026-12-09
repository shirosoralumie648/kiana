use super::{
    basename,
    lexing::{redirection_prefix, shell_words},
};

/// `NAME=value` 形式的 shell 环境赋值（名字必须是合法标识符）。
pub(super) fn is_env_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    // `VAR+=1` 同样是环境赋值。
    let name = name.strip_suffix('+').unwrap_or(name);
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// 去掉 `sudo`/`doas`/`env`/`nice`/`timeout`/`xargs` 等前缀包装，返回真正要执行的命令词。
/// 会遮挡真正命令的前缀包装器。
const WRAPPERS: &[&str] = &[
    "sudo",
    "doas",
    "env",
    "command",
    "exec",
    "nohup",
    "time",
    "nice",
    "ionice",
    "stdbuf",
    "timeout",
    "xargs",
    "busybox",
    "toybox",
    "setsid",
    "unshare",
    "flock",
    "taskset",
    "chrt",
    "strace",
    "ltrace",
    "pkexec",
    "nsenter",
    "setpriv",
    "prlimit",
    "systemd-run",
];

pub(super) fn strip_wrappers(words: &[String]) -> Vec<String> {
    let mut current = words.to_vec();
    for _ in 0..8 {
        let Some(next) = strip_one_wrapper(&current) else {
            break;
        };
        // 剥掉包装器后可能露出新的前缀（`sudo > /dev/null rm`），继续处理。
        let next = strip_shell_syntax(&next);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

/// 剥掉**一层**前缀：开头的环境赋值，以及第一个包装器（含其选项与操作数）。
///
/// 返回 `None` 表示没有可剥的前缀；只剥掉了环境赋值时返回剩下的词。
fn strip_one_wrapper(words: &[String]) -> Option<Vec<String>> {
    let words = words.to_vec();
    let mut index = 0;
    // 命令开头的环境赋值（`FOO=1 rm -rf /`）不是程序名。
    while index < words.len() && is_env_assignment(&words[index]) {
        index += 1;
    }
    // 每次只剥一层：先去掉环境赋值（下次迭代才处理包装器），这样
    // `command_prefix_layers` 能保留 `FOO=1 sudo rm` 中间那句以 `sudo` 开头的前缀。
    if index > 0 {
        return Some(words[index..].to_vec());
    }
    let first = words.first()?;
    let base = basename(first).to_string();
    if !WRAPPERS.contains(&base.as_str()) {
        return None;
    }
    index += 1;
    let mut words = words;
    while index < words.len() && words[index].starts_with('-') {
        let option = words[index].clone();
        index += 1;
        // `env -S 'cmd args'` / `env --split-string='cmd args'`：值是**命令串**，
        // 拆词后继续分析，否则真正的命令会被当成选项值吞掉。
        let split_at = if base == "env" {
            match option.as_str() {
                "-S" | "--split-string" => Some(index),
                _ => option.strip_prefix("--split-string=").map(|value| {
                    words.insert(index, value.to_string());
                    index
                }),
            }
        } else {
            None
        };
        if let Some(value_index) = split_at {
            if value_index < words.len() {
                let value = words.remove(value_index);
                // 用 shell 分词而不是 `split_whitespace`：`-S 'sh -c "rm -rf /"'` 的
                // 引号必须被处理，否则 `-c` 的脚本参数会被拆错。
                let parts: Vec<String> = shell_words(&value);
                words.splice(value_index..value_index, parts);
            }
            continue;
        }
        if wrapper_option_takes_value(&base, &option) && index < words.len() {
            index += 1;
        }
    }
    if base == "env" {
        while index < words.len() && words[index].contains('=') {
            index += 1;
        }
    }
    // `timeout DURATION command`：跳过时长。
    if base == "timeout" && index < words.len() && !words[index].starts_with('-') {
        index += 1;
    }
    // 这些包装器在命令前还有一个操作数：`flock FILE cmd`、`taskset MASK cmd`、
    // `chrt PRIORITY cmd`、`nsenter` 的 target。
    if matches!(base.as_str(), "flock" | "taskset" | "chrt")
        && index < words.len()
        && !words[index].starts_with('-')
    {
        index += 1;
    }
    Some(words[index..].to_vec())
}

/// 命令前缀的逐层剥除结果：原文、去掉环境赋值后、再去掉最外层包装器后……
///
/// Deny/Ask 规则用它识别**包装器本身**（`env sudo rm` 里的 `sudo`），同时不会把
/// `echo env sudo` 这样的普通参数误当成命令。
pub(super) fn command_prefix_layers(words: &[String]) -> Vec<Vec<String>> {
    let mut layers = vec![strip_shell_syntax(words)];
    let mut current = layers[0].clone();
    for _ in 0..8 {
        let Some(next) = strip_one_wrapper(&current) else {
            break;
        };
        let next = strip_shell_syntax(&next);
        if next == current {
            break;
        }
        layers.push(next.clone());
        current = next;
    }
    layers
}

/// 某个包装器的选项是否吃下一个词。
///
/// 必须**按包装器**区分：`sudo -n`（非交互）、`sudo -i`/`-s`、`env -i` 都不带参数，
/// 而 `nice -n 10` 带。共用一张表会把真正的命令词吃掉（`sudo -n rm -rf /` 被看成
/// `-rf /`），从而绕过灾难性检测与前缀规则。
fn wrapper_option_takes_value(wrapper: &str, option: &str) -> bool {
    match wrapper {
        "sudo" | "doas" => matches!(
            option,
            "-u" | "--user"
                | "-g"
                | "--group"
                | "-D"
                | "--chdir"
                | "-C"
                | "--close-from"
                | "-h"
                | "--host"
                | "-p"
                | "--prompt"
                | "-r"
                | "--role"
                | "-t"
                | "--type"
                | "-U"
                | "--other-user"
                | "-R"
                | "--chroot"
                | "-T"
                | "--command-timeout"
        ),
        "nice" => matches!(option, "-n" | "--adjustment"),
        "ionice" => matches!(
            option,
            "-c" | "--class" | "-n" | "--classdata" | "-p" | "--pid" | "-u" | "--uid"
        ),
        "env" => matches!(
            option,
            "-u" | "--unset" | "-C" | "--chdir" | "-S" | "--split-string"
        ),
        "timeout" => matches!(option, "-s" | "--signal" | "-k" | "--kill-after"),
        "flock" => matches!(
            option,
            "-w" | "--wait" | "--timeout" | "-E" | "--conflict-exit-code" | "-o" | "--close"
        ),
        "strace" | "ltrace" => matches!(
            option,
            "-o" | "--output"
                | "-e"
                | "--trace"
                | "-p"
                | "--attach"
                | "-s"
                | "--string-limit"
                | "-u"
                | "--user"
                | "-E"
                | "--env"
                | "-b"
                | "--buffer-size"
        ),
        "unshare" => matches!(
            option,
            "--setgroups"
                | "--map-user"
                | "--map-group"
                | "-S"
                | "--setuid"
                | "-G"
                | "--setgid"
                | "--wd"
        ),
        "pkexec" => matches!(option, "--user"),
        "nsenter" => matches!(
            option,
            "-t" | "--target" | "-S" | "--setuid" | "-G" | "--setgid" | "--wd"
        ),
        "xargs" => matches!(
            option,
            "-I" | "--replace"
                | "-P"
                | "--max-procs"
                | "-L"
                | "--max-lines"
                | "-n"
                | "--max-args"
                | "-d"
                | "--delimiter"
                | "-E"
                | "--eof"
                | "-s"
                | "--max-chars"
                | "-a"
                | "--arg-file"
        ),
        "stdbuf" => matches!(option, "-i" | "-o" | "-e"),
        "time" => matches!(option, "-f" | "--format" | "-o" | "--output"),
        "setpriv" => matches!(
            option,
            "--reuid"
                | "--euid"
                | "--ruid"
                | "--rgid"
                | "--egid"
                | "--groups"
                | "--inh-caps"
                | "--ambient-caps"
                | "--bounding-set"
                | "--securebits"
                | "--selinux-label"
                | "--apparmor-profile"
                | "--landlock-access"
                | "--ptracer"
        ),
        "prlimit" => matches!(option, "-p" | "--pid" | "-o" | "--output"),
        "systemd-run" => systemd_run_option_takes_value(option),
        _ => false,
    }
}

fn systemd_run_option_takes_value(option: &str) -> bool {
    matches!(
        option,
        "-u" | "--unit"
            | "-p"
            | "--property"
            | "--description"
            | "--slice"
            | "-M"
            | "--machine"
            | "--working-directory"
            | "--chdir"
            | "-E"
            | "--setenv"
            | "--uid"
            | "--gid"
            | "--nice"
            | "--on-active"
            | "--on-boot"
            | "--on-startup"
            | "--on-unit-active"
            | "--on-unit-inactive"
            | "--on-calendar"
            | "--timer-property"
            | "--path-property"
            | "--socket-property"
            | "--service-type"
            | "--rotate"
    )
}

/// 剥掉包装器与 shell 保留字，得到「真正执行的命令」。
///
/// 例如 `then sudo rm -rf /` → `["rm","-rf","/"]`，`f() { rm -rf /; }` → `rm …`。
pub(crate) fn analyze_words(words: &[String]) -> Vec<String> {
    let mut current = words.to_vec();
    for _ in 0..4 {
        let next = strip_wrappers(&strip_shell_syntax(&current));
        if next == current {
            break;
        }
        current = next;
    }
    current
}

/// 去掉段首的 shell 语法记号（`(`、`{`、`!`、`then`、`do`、函数定义名等）。
pub(super) fn strip_shell_syntax(words: &[String]) -> Vec<String> {
    let mut result = words.to_vec();
    if let Some(first) = result.first_mut() {
        *first = first.trim_start_matches(['(', '{', '!']).to_string();
    }
    if let Some(last) = result.last_mut() {
        // 只剥掉**没有配对开括号**的闭合符：`(rm -rf $HOME)` 的 `$HOME)` 要剥，
        // `${HOME}`、`$(cmd)` 的 `}`/`)` 属于参数/替换，必须保留。
        *last = trim_group_closers(last).to_string();
    }
    result.retain(|word| !word.is_empty());
    // `f () { … }` / `function f { … }`：函数名与 `()`/`function` 不是命令。
    if result.len() >= 2 && result[1] == "()" {
        result.drain(..2);
    } else if result.first().is_some_and(|word| word == "function") {
        result.remove(0);
        if !result.is_empty() && !result[0].starts_with('{') {
            result.remove(0);
        }
    }
    // `case` 分支段可能从模式开始：`case a in a|b) rm …` 被 `|` 拆开后剩下
    // `b) rm …`；粘连写法 `a)rm …` 也要剥掉模式部分。
    if let Some(first) = result.first()
        && let Some(remainder) = case_pattern_remainder(first)
    {
        if remainder.is_empty() {
            result.remove(0);
        } else {
            result[0] = remainder.to_string();
        }
    }
    // `case WORD in PAT) cmd`：跳过 `case … in` 与模式前缀。
    if result.first().is_some_and(|word| word == "case") {
        result.remove(0);
        if let Some(position) = result.iter().position(|word| word == "in") {
            result.drain(..=position);
        }
        while let Some(first) = result.first() {
            if let Some(remainder) = case_pattern_remainder(first) {
                if remainder.is_empty() {
                    result.remove(0);
                } else {
                    result[0] = remainder.to_string();
                }
                break;
            }
            result.remove(0);
        }
    }
    while !result.is_empty() && is_shell_syntax_token(&result[0]) {
        result.remove(0);
    }
    // 开头的重定向不是命令名：`> /dev/null rm -rf /` 执行的仍是 `rm`。
    while let Some(separate_target) = result.first().and_then(|word| redirection_prefix(word)) {
        result.remove(0);
        if separate_target && !result.is_empty() {
            result.remove(0);
        }
    }
    result
}

/// 去掉词尾没有配对开括号的 `)`/`}`（分组/子 shell 的闭合符）。
///
/// `$HOME)` 的 `)` 是分组的，剥掉；`${HOME}` / `$(cmd)` 的括号配对，保留。
fn trim_group_closers(word: &str) -> &str {
    let mut parens = 0i32;
    let mut braces = 0i32;
    for character in word.chars() {
        match character {
            '(' => parens += 1,
            ')' => parens -= 1,
            '{' => braces += 1,
            '}' => braces -= 1,
            _ => {}
        }
    }
    let mut end = word.len();
    while end > 0 {
        match word[..end].chars().next_back() {
            Some(')') if parens < 0 => {
                end -= 1;
                parens += 1;
            }
            Some('}') if braces < 0 => {
                end -= 1;
                braces += 1;
            }
            _ => break,
        }
    }
    &word[..end]
}

/// `case` 分支模式的前缀：`a)`、模式列表被管道拆分后的 `b)`，以及粘连的 `a)rm`。
///
/// 返回 `)` 之后剩余的命令词；`None` 表示该词不是模式（参数/命令替换、分组括号等）。
fn case_pattern_remainder(word: &str) -> Option<&str> {
    let index = word.find(')')?;
    let pattern = &word[..index];
    if pattern.contains(['(', '$']) {
        return None;
    }
    Some(&word[index + 1..])
}

fn is_shell_syntax_token(word: &str) -> bool {
    matches!(
        word,
        "(" | ")"
            | "{"
            | "}"
            | "!"
            | "if"
            | "then"
            | "else"
            | "elif"
            | "fi"
            | "while"
            | "until"
            | "do"
            | "done"
            | "for"
            | "in"
            | "case"
            | "esac"
            | "select"
            | "function"
            | "coproc"
    ) || (word.len() > 2 && word.ends_with("()"))
}
