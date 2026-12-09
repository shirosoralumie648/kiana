//! 使用字面 argv 前缀逐段判定 bash 命令是否符合只读策略。

use std::fmt;

use crate::command;
use crate::shell::{ShellAnalysis, ShellKind, has_dynamic_shell_syntax, read_only_argv};

/// 只读 bash 的开关和 argv 前缀列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyShellConfig {
    pub enabled: bool,
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

impl Default for ReadOnlyShellConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            allow: [
                "git status",
                "git diff",
                "git log",
                "git show",
                "git branch",
                "git rev-parse",
                "ls",
                "pwd",
                "cat",
                "head",
                "tail",
                "rg",
                "grep",
                "find",
                "sed -n",
                "wc",
                "file",
                "stat",
                "date",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            deny: [
                "rm",
                "rmdir",
                "mv",
                "cp",
                "dd",
                "tee",
                "truncate",
                "chmod",
                "chown",
                "kill",
                "pkill",
                "git push",
                "git checkout",
                "git reset",
                "git clean",
                "git stash",
                "npm",
                "pnpm",
                "yarn",
                "cargo build",
                "cargo run",
                "cargo install",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        }
    }
}

/// 只读 bash 判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyShellDecision {
    Allow,
    Deny(ReadOnlyShellDenyReason),
}

/// 可用于权限错误的稳定拒绝原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadOnlyShellDenyReason {
    WriteRedirect,
    NonReadonlySubcommand,
    DynamicExpansion,
    NotAllowlisted,
    Denied,
    EnabledFalse,
}

impl ReadOnlyShellDenyReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WriteRedirect => "write_redirect",
            Self::NonReadonlySubcommand => "non_readonly_subcommand",
            Self::DynamicExpansion => "dynamic_expansion",
            Self::NotAllowlisted => "not_allowlisted",
            Self::Denied => "denied",
            Self::EnabledFalse => "enabled_false",
        }
    }
}

impl fmt::Display for ReadOnlyShellDenyReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 按只读策略判定所有命令段。实际执行仍受会话沙箱约束。
pub fn classify_read_only_shell(
    command: &str,
    config: &ReadOnlyShellConfig,
) -> ReadOnlyShellDecision {
    match check_command(command, config) {
        Ok(()) => ReadOnlyShellDecision::Allow,
        Err(reason) => ReadOnlyShellDecision::Deny(reason),
    }
}

fn check_command(
    command: &str,
    config: &ReadOnlyShellConfig,
) -> Result<(), ReadOnlyShellDenyReason> {
    use ReadOnlyShellDenyReason::*;
    if !config.enabled {
        return Err(EnabledFalse);
    }

    let analysis = ShellAnalysis::analyze(command);
    let cleaned = command::strip_shell_comments(command);
    if analysis.has_heredoc
        || analysis.has_command_substitution
        || cleaned.contains("\\\n")
        || has_dynamic_shell_syntax(&cleaned, ShellKind::Posix)
        || command.contains(|character: char| {
            character == '\0'
                || (character.is_whitespace() && !matches!(character, ' ' | '\t' | '\n'))
        })
    {
        return Err(DynamicExpansion);
    }
    if analysis.subcommands.is_empty() {
        return Err(NotAllowlisted);
    }

    for segment in &analysis.subcommands {
        let argv = read_only_argv(&segment.text, true)?;
        let Some(program) = argv.first().map(String::as_str) else {
            return Err(NotAllowlisted);
        };
        if matches!(
            program,
            "!" | "eval"
                | "exec"
                | "xargs"
                | "for"
                | "select"
                | "while"
                | "until"
                | "if"
                | "case"
                | "function"
                | "coproc"
                | "time"
                | "source"
                | "."
        ) {
            return Err(DynamicExpansion);
        }
        if matches_prefix(&argv, &config.deny) {
            return Err(Denied);
        }
        if has_non_readonly_arguments(&argv) {
            return Err(NonReadonlySubcommand);
        }
        if !matches_prefix(&argv, &config.allow) {
            return Err(NotAllowlisted);
        }
    }
    if !analysis.is_trustworthy() {
        return Err(DynamicExpansion);
    }
    Ok(())
}

fn matches_prefix(argv: &[String], prefixes: &[String]) -> bool {
    prefixes.iter().any(|prefix| {
        let Ok(prefix) = read_only_argv(prefix, false) else {
            return false;
        };
        let Some((program, args)) = prefix.split_first() else {
            return false;
        };
        (argv[0] == *program
            || (!argv[0].contains(['/', '\\'])
                && argv[0].to_ascii_lowercase().strip_suffix(".exe") == Some(program.as_str())))
            && argv[1..].starts_with(args)
    })
}

fn has_non_readonly_arguments(argv: &[String]) -> bool {
    let args = &argv[1..];
    let program = command::normalized_program(&argv[0]);
    match program.as_str() {
        "git" => !git_is_read_only(args),
        "find" => !command::find_is_read_only(args),
        "fd" => args.iter().any(|arg| {
            may_match_long_option(arg, &["--exec", "--exec-batch"])
                || has_short_option(arg, &['x', 'X'])
        }),
        "rg" | "grep" => !command::search_arguments(&program, args).safe,
        "tree" => args.iter().any(|arg| has_short_option(arg, &['o'])),
        "date" => !simple_read_flags(
            args,
            "uR",
            "dr",
            &["--utc", "--universal", "--rfc-email", "--iso-8601"],
            &["--date", "--reference", "--file", "--rfc-3339"],
            |arg| arg.starts_with('+'),
        ),
        "file" => !simple_read_flags(
            args,
            "bEhiLkNnprszZ0",
            "emP",
            &[
                "--brief",
                "--dereference",
                "--mime",
                "--mime-type",
                "--mime-encoding",
                "--no-dereference",
            ],
            &["--exclude", "--magic-file", "--parameter"],
            |_| true,
        ),
        "wc" => !simple_read_flags(
            args,
            "clmwL",
            "",
            &[
                "--bytes",
                "--chars",
                "--lines",
                "--words",
                "--max-line-length",
            ],
            &[],
            |_| true,
        ),
        "printf" => args.first().is_some_and(|arg| arg == "-v"),
        "sed" => !matches!(args, [flag, script, paths @ ..]
            if flag == "-n" && sed_print_script(script)
                && paths.iter().all(|path| !path.starts_with('-') || path == "-")),
        _ => false,
    }
}

fn simple_read_flags(
    args: &[String],
    short_switches: &str,
    short_with_value: &str,
    long_switches: &[&str],
    long_with_value: &[&str],
    positionals_allowed: impl Fn(&str) -> bool,
) -> bool {
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        if arg == "--" {
            return args.all(positionals_allowed);
        }
        if arg.starts_with("--") {
            let (flag, value) = arg
                .split_once('=')
                .map_or((arg, None), |(flag, value)| (flag, Some(value)));
            if long_with_value.contains(&flag) {
                if value.or_else(|| args.next()).is_none() {
                    return false;
                }
            } else if !long_switches.contains(&flag) || value.is_some() {
                return false;
            }
        } else if let Some(group) = arg.strip_prefix('-').filter(|group| !group.is_empty()) {
            for (index, flag) in group.char_indices() {
                if short_with_value.contains(flag) {
                    if index + flag.len_utf8() == group.len() && args.next().is_none() {
                        return false;
                    }
                    break;
                }
                if !short_switches.contains(flag) {
                    return false;
                }
            }
        } else if !positionals_allowed(arg) {
            return false;
        }
    }
    true
}

fn has_short_option(arg: &str, flags: &[char]) -> bool {
    arg.strip_prefix('-')
        .is_some_and(|arg| !arg.starts_with('-') && arg.contains(flags))
}

fn has_long_option(arg: &str, options: &[&str]) -> bool {
    options.contains(&arg.split('=').next().unwrap_or_default())
}

fn may_match_long_option(arg: &str, options: &[&str]) -> bool {
    // 接受长选项缩写的程序会把同一前缀解析成完整的有副作用选项。
    let flag = arg.split('=').next().unwrap_or_default();
    flag.len() > 2
        && flag.starts_with("--")
        && options.iter().any(|option| option.starts_with(flag))
}

fn sed_print_script(script: &str) -> bool {
    // 仅识别行号地址和 p 指令，避免把 sed 脚本中的执行或写文件指令当作读取。
    script.strip_suffix('p').is_some_and(|address| {
        address
            .chars()
            .all(|character| character.is_ascii_digit() || matches!(character, ',' | '$'))
    })
}

fn git_is_read_only(args: &[String]) -> bool {
    let Some((subcommand, args)) = args.split_first() else {
        return false;
    };
    if args.iter().any(|arg| {
        may_match_long_option(
            arg,
            &["--output", "--ext-diff", "--textconv", "--show-signature"],
        )
    }) {
        return false;
    }
    match subcommand.as_str() {
        "status" | "diff" | "log" | "show" | "rev-parse" | "ls-files" | "describe" => true,
        "branch" => git_branch_is_read_only(args),
        "tag" => {
            matches!(args.first().map(String::as_str), Some("--list" | "-l"))
                && args[1..].iter().all(|arg| {
                    !arg.starts_with('-')
                        || has_long_option(arg, &["--sort", "--format", "--column", "--color"])
                })
        }
        _ => false,
    }
}

fn git_branch_is_read_only(args: &[String]) -> bool {
    // 显式列表模式可接收匹配模式。其他形式只接受查询选项，位置参数可能创建分支。
    let (listing, args) = match args {
        [first, rest @ ..] if first == "--list" || first == "-l" => (true, rest),
        args => (false, args),
    };
    simple_read_flags(
        args,
        "arv",
        "",
        &[
            "--all",
            "--remotes",
            "--verbose",
            "--show-current",
            "--no-color",
            "--no-column",
            "--ignore-case",
        ],
        &[
            "--sort",
            "--format",
            "--contains",
            "--no-contains",
            "--merged",
            "--no-merged",
            "--points-at",
        ],
        |_| listing,
    )
}
