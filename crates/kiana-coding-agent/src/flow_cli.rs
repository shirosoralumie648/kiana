//! `kiana flow`：把项目工作流的子命令转给打印模式的 `/flow ...`，并返回子进程退出码。

use std::process::Stdio;

use crate::cli::setup::Output;

const HELP: &str = "Usage: kiana flow <command>

  list                         列出项目里的流程
  preview <name>               看步骤和花费
  run <name> [key=value ...]   只打印步骤和花费，不会开始
  run --yes <name> [...]       确认后开始运行
  status [run]                 看运行状态
  resume <run>                 失败后从失败那步继续
  approve <run>                人工确认并继续
  stop <run>                   停止流程（停止后不能再 resume）

输入写成 key=value；值里有空格或要当字符串时用引号，例如 notes=\"fix bug\"。
停在人工确认时会退出并打印 run id，用 `kiana flow approve <run>` 继续，不会自动批准。
";

const COMMANDS: &[&str] = &[
    "list", "preview", "run", "status", "resume", "approve", "stop",
];

fn usage_error(error: &str, output: &Output) -> i32 {
    output.write_line_stderr(&format!("Error: {error}\n{HELP}"));
    2
}

/// 把 argv 里的一个参数按 `/flow` 的输入语法重建：只给 `key=value` 的 value 加引号。
fn quote_input_arg(arg: &str) -> String {
    let Some((key, value)) = arg.split_once('=') else {
        return arg.to_string();
    };
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        return arg.to_string();
    }
    if !value
        .chars()
        .any(|ch| ch.is_whitespace() || ch == '"' || ch == '\\' || ch == '\'')
    {
        return arg.to_string();
    }
    let mut quoted = String::from("\"");
    for ch in value.chars() {
        if ch == '"' || ch == '\\' {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    format!("{key}={quoted}")
}

fn flow_prompt(args: &[String]) -> String {
    let args = args
        .iter()
        .map(|arg| quote_input_arg(arg))
        .collect::<Vec<_>>();
    format!("/flow {}", args.join(" "))
}

#[expect(
    clippy::disallowed_methods,
    reason = "flow 子命令要把同一可执行文件的 -p 入口当子进程起，需原样继承当前环境和 stdio"
)]
fn flow_process(
    exe: &std::path::Path,
    prompt: &str,
    no_config: bool,
    offline: bool,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(exe);
    if no_config {
        command.arg("--no-config");
    }
    if offline {
        command.arg("--offline");
    }
    command.arg("-p").arg(prompt).stdin(Stdio::null());
    command
}

pub(crate) async fn run(
    args: &[String],
    no_config: bool,
    offline: bool,
    ephemeral: bool,
    output: &Output,
) -> i32 {
    if args
        .first()
        .is_some_and(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        output.write_line_stdout(HELP);
        return 0;
    }
    if ephemeral {
        return usage_error("--ephemeral is not supported by kiana flow", output);
    }
    let Some(command) = args.first() else {
        return usage_error("a flow subcommand is required", output);
    };
    if !COMMANDS.contains(&command.as_str()) {
        return usage_error(&format!("unknown flow subcommand: {command}"), output);
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            return 1;
        }
    };
    let prompt = flow_prompt(args);
    match flow_process(&exe, &prompt, no_config, offline)
        .status()
        .await
    {
        Ok(status) => status.code().unwrap_or(1),
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_input_arg_keeps_literal_quotes_and_quotes_spaces() {
        assert_eq!(quote_input_arg("note=fix bug"), "note=\"fix bug\"");
        assert_eq!(quote_input_arg("note=\"fix bug\""), "note=\"fix bug\"");
        assert_eq!(quote_input_arg("note='fix bug'"), "note='fix bug'");
        assert_eq!(quote_input_arg("note=plain"), "note=plain");
    }
}
