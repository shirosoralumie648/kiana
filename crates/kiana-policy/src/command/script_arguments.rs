use super::{basename, normalized_program, wrappers::analyze_words};
use crate::shell::ShellKind;

/// 是否是 shell 程序名（会从 stdin 执行脚本的那一类）。
pub(super) fn is_shell_program(name: &str) -> bool {
    matches!(
        name,
        "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh" | "fish" | "pwsh" | "powershell"
    )
}

/// 解释器的内联脚本参数（`python -c`、`node -e`、`ruby -e`、`php -r` 等）。
///
/// shell 分析只能看到 `-c` 之后的字符串，无法静态证明它不读写工作区外的路径；
/// Workspace 默认模式因此把这类命令当作分析不完整，要求确认（headless 直接拒绝）。
pub(crate) fn has_inline_interpreter_script(tokens: &[String]) -> bool {
    let words = analyze_words(tokens);
    let Some(program) = words.first().and_then(|word| interpreter_program(word)) else {
        return false;
    };
    if program == "awk" {
        return awk_has_inline_script(&words[1..]);
    }
    if program == "deno" && words.get(1).is_some_and(|word| word == "eval") {
        return true;
    }
    let (short, modifiers, long): (&[char], &str, &[&str]) = match program {
        "python" => (&['c'], "bBEiIOPqRsSuvx", &[]),
        "bash" | "sh" | "zsh" | "dash" | "ksh" | "fish" => (&['c'], "eilnuvx", &[]),
        "node" | "bun" => (&['e', 'p'], "", &["--eval", "--print"]),
        "perl" => (&['e', 'E'], "acnpstwWXTU", &[]),
        "ruby" => (&['e'], "adlnpsvw", &[]),
        "lua" => (&['e'], "", &[]),
        "php" => (&['r', 'B', 'R', 'E'], "", &[]),
        "pwsh" | "powershell" => (
            &[],
            "",
            &["-c", "-command", "-e", "-ec", "-enc", "-encodedcommand"],
        ),
        _ => return false,
    };
    words
        .iter()
        .skip(1)
        .take_while(|word| word.starts_with('-') && word.as_str() != "--")
        .any(|word| {
            let option = word.split('=').next().unwrap_or(word);
            let option = if matches!(program, "pwsh" | "powershell") {
                option.to_ascii_lowercase()
            } else {
                option.to_owned()
            };
            long.contains(&option.as_str())
                || option
                    .strip_prefix('-')
                    .and_then(|value| {
                        value
                            .trim_start_matches(|flag| modifiers.contains(flag))
                            .chars()
                            .next()
                    })
                    .is_some_and(|flag| short.contains(&flag))
        })
}

fn awk_has_inline_script(arguments: &[String]) -> bool {
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "-F" | "-v" | "--field-separator" | "--assign" => {
                arguments.next();
            }
            "--" => return arguments.next().is_some(),
            "-e" | "--source" => return true,
            argument if argument.starts_with("-f") || argument.starts_with("--file") => {
                return false;
            }
            argument if !argument.starts_with('-') || argument.starts_with("--source=") => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// 将解释器的命令头归一为家族名，识别带数字版本的可执行文件。
pub(crate) fn interpreter_program(program: &str) -> Option<&'static str> {
    let name = normalized_program(program);
    const INTERPRETERS: &[(&str, &str)] = &[
        ("bash", "bash"),
        ("sh", "sh"),
        ("zsh", "zsh"),
        ("dash", "dash"),
        ("ksh", "ksh"),
        ("fish", "fish"),
        ("python", "python"),
        ("node", "node"),
        ("nodejs", "node"),
        ("ruby", "ruby"),
        ("perl", "perl"),
        ("php", "php"),
        ("awk", "awk"),
        ("gawk", "awk"),
        ("mawk", "awk"),
        ("nawk", "awk"),
        ("deno", "deno"),
        ("bun", "bun"),
        ("lua", "lua"),
        ("luajit", "lua"),
        ("pwsh", "pwsh"),
        ("powershell", "powershell"),
    ];
    INTERPRETERS.iter().find_map(|&(executable, family)| {
        let suffix = name.strip_prefix(executable)?;
        (suffix.is_empty()
            || suffix
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())))
        .then_some(family)
    })
}

pub(super) fn script_shell_kind(words: &[String]) -> ShellKind {
    match words
        .first()
        .map(|word| normalized_program(word))
        .as_deref()
    {
        Some("pwsh" | "powershell" | "iex" | "invoke-expression") => ShellKind::PowerShell,
        _ => ShellKind::Posix,
    }
}

pub(crate) fn has_opaque_powershell_script(words: &[String]) -> bool {
    let Some(program) = words.first().map(|word| normalized_program(word)) else {
        return false;
    };
    if !matches!(program.as_str(), "powershell" | "pwsh") {
        return false;
    }
    words.iter().skip(1).any(|argument| {
        let lower = argument.to_ascii_lowercase();
        let option = lower.split([':', '=']).next().unwrap_or(&lower);
        option == "-ec"
            || option.len() >= 2 && "-encodedcommand".starts_with(option)
            || option == "-commandwithargs"
    })
}

/// Command forms whose effective argv, executable, or side effects are not statically known.
pub(crate) fn is_indirect_posix_command(words: &[String]) -> bool {
    let Some((program, arguments)) = words.split_first() else {
        return false;
    };
    if has_opaque_powershell_script(words) {
        return true;
    }
    let program = basename(program);
    match program {
        "trap" | "alias" | "source" | "." | "eval" | "exec" | "zmodload" | "emulate"
        | "autoload" | "zcompile" | "zargs" | "shopt" => true,
        "git" => arguments.iter().any(|argument| {
            argument.starts_with("-c")
                || matches!(
                    argument.split('=').next().unwrap_or(argument),
                    "--config-env" | "--exec-path" | "--paginate"
                )
        }),
        "fd" | "fdfind" => arguments.iter().any(|argument| {
            matches!(
                argument.split('=').next().unwrap_or(argument),
                "--exec" | "--exec-batch"
            ) || argument
                .strip_prefix('-')
                .is_some_and(|flags| !flags.starts_with('-') && flags.contains(['x', 'X']))
        }),
        "rg" => arguments
            .iter()
            .any(|argument| argument == "--pre" || argument.starts_with("--pre=")),
        "find" => arguments.iter().any(|argument| {
            matches!(
                argument.as_str(),
                "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fls"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
            )
        }),
        _ => program.starts_with("zf_"),
    }
}

/// 解释器的 `-c` / `-Command` 参数（内层真正执行的脚本）。
///
/// 组合短选项（`bash -lc`、`sh -ec`、`zsh -xc`）里出现 `c` 时，脚本同样是下一个词。
pub(super) fn shell_script_argument(words: &[String]) -> Option<String> {
    let first = normalized_program(words.first()?);
    if matches!(first.as_str(), "iex" | "invoke-expression") {
        let argument = words.get(1)?;
        let option = argument.to_ascii_lowercase();
        if let Some((name, value)) = argument.split_once(':')
            && powershell_command_option(name)
        {
            return Some(value.to_owned());
        }
        let index = if powershell_command_option(&option) {
            2
        } else {
            1
        };
        return words.get(index).cloned();
    }
    if matches!(first.as_str(), "pwsh" | "powershell") {
        let index = words
            .iter()
            .skip(1)
            .position(|word| matches!(word.to_ascii_lowercase().as_str(), "-c" | "-command"))?
            + 2;
        return (index < words.len()).then(|| words[index..].join(" "));
    }
    if !is_shell_program(&first) {
        return None;
    }
    for (index, word) in words.iter().enumerate().skip(1) {
        let Some(cluster) = word.strip_prefix('-') else {
            continue;
        };
        // 长选项（`--rcfile`、`--command-timeout`）不是 `-c`。
        if cluster.starts_with('-') {
            continue;
        }
        let Some(c_position) = cluster.find('c') else {
            continue;
        };
        // `bash -co pipefail 'rm -rf /'`：`c` 之后的 `-o` 自己吃掉一个词，
        // 脚本在它后面；`-lc` 的 `c` 在末尾，脚本就是下一个词。
        let mut next = index + 1;
        for option in cluster[c_position + 1..].chars() {
            if matches!(option, 'o' | 'O') && next < words.len() {
                next += 1;
            }
        }
        // `bash -c -x 'rm -rf /'` / `bash -c -- 'rm -rf /'`：`-c` 之后的选项与
        // `--` 仍会被 bash 解析，第一个非选项实参才是脚本文本。
        while next < words.len() {
            let candidate = &words[next];
            if candidate == "--" {
                next += 1;
                break;
            }
            if candidate.starts_with('-') && candidate.len() > 1 {
                next += 1;
                continue;
            }
            break;
        }
        return words.get(next).cloned();
    }
    None
}

fn powershell_command_option(option: &str) -> bool {
    let option = option.to_ascii_lowercase();
    option.len() >= 2 && "-command".starts_with(&option)
}

pub(super) fn trap_script_argument(words: &[String]) -> Option<&str> {
    if basename(words.first()?) != "trap" {
        return None;
    }
    let arguments = &words[1..];
    let arguments = if arguments.first().is_some_and(|argument| argument == "--") {
        &arguments[1..]
    } else {
        arguments
    };
    let script = arguments.first()?;
    (!script.starts_with('-') && arguments.len() >= 2).then_some(script.as_str())
}

/// `eval` 的参数拼回命令串（去掉引号后仍是同一条 shell 命令行）。
pub(super) fn eval_script_argument(words: &[String]) -> Option<String> {
    if basename(words.first()?) != "eval" || words.len() < 2 {
        return None;
    }
    // `eval -- 'rm -rf /'`：`--` 是选项终止符，不是被 eval 执行的第一个词。
    let mut start = 1;
    while words.get(start).is_some_and(|word| word == "--") {
        start += 1;
    }
    if start >= words.len() {
        return None;
    }
    Some(words[start..].join(" "))
}

/// 包装器自己执行命令串的选项：`flock -c 'rm -rf /'` / `flock --command …`。
pub(super) fn wrapper_script_argument(words: &[String]) -> Option<&str> {
    // 包装器被剥掉后，它的 `-c` 可能成为第一个词（`flock FILE -c 'rm …'`）。
    if matches!(words.first().map(String::as_str), Some("-c" | "--command")) {
        return words.get(1).map(String::as_str);
    }
    match basename(words.first()?) {
        // `flock -c 'rm -rf /'` / `flock --command …`
        "flock" => {
            let index = words
                .iter()
                .position(|word| word == "-c" || word == "--command")?;
            words.get(index + 1).map(String::as_str)
        }
        // `script -qec 'rm -rf /' /dev/null`：`-c` 的参数是要执行的命令。
        "script" => {
            for (index, word) in words.iter().enumerate().skip(1) {
                if word == "--command" {
                    return words.get(index + 1).map(String::as_str);
                }
                let Some(cluster) = word.strip_prefix('-') else {
                    continue;
                };
                if cluster.starts_with('-') {
                    continue;
                }
                if cluster.contains('c') {
                    return words.get(index + 1).map(String::as_str);
                }
            }
            None
        }
        _ => None,
    }
}

/// `bash <<< 'script'` / `sh <<<word` 的 here-string 操作数（shell 从 stdin 执行它）。
///
/// `bash -c '…' <<< data` 的 stdin 只是数据，不算脚本。
pub(super) fn herestring_script_argument(words: &[String]) -> Option<&str> {
    let first = basename(words.first()?);
    if !is_shell_program(first) || shell_script_argument(words).is_some() {
        return None;
    }
    let (index, word) = words.iter().enumerate().find(|(_, word)| {
        word.trim_start_matches(|character: char| character.is_ascii_digit())
            .starts_with("<<<")
    })?;
    let rest = word
        .trim_start_matches(|character: char| character.is_ascii_digit())
        .trim_start_matches('<');
    if !rest.is_empty() {
        return Some(rest);
    }
    words.get(index + 1).map(String::as_str)
}
