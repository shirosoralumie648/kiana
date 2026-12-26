//! 钩子失败提示润色与启动脚本可执行性检查（纯函数，便于独立测试）。

use std::path::{Path, PathBuf};

use kiana_policy::hooks::{
    HookAuditOutcome, HookEvent, HookHandlerConfig, HookRunRecord, HooksConfig,
};

/// 命令运行失败（非退出码 2 的业务阻断，而是超时、启动失败、其它退出码或取消）。
pub(super) fn run_failed(record: &HookRunRecord) -> bool {
    if record.handler != kiana_policy::hooks::HookHandlerKind::Command {
        return false;
    }
    match record.outcome {
        HookAuditOutcome::Success | HookAuditOutcome::Blocked => false,
        HookAuditOutcome::Warning => record.exit_code != Some(2),
        HookAuditOutcome::Timeout
        | HookAuditOutcome::SpawnError
        | HookAuditOutcome::InvalidOutput => true,
        HookAuditOutcome::AsyncStarted => false,
    }
}

/// 给失败 warning 附上「命令是否仍执行」说明；非失败 warning（如 exit 2、Notification
/// 的 exit 2 警告）一字不改，保持审计 `warnings` 与通知的一致性约定。
pub(super) fn warning_messages(
    warnings: &[String],
    runs: &[HookRunRecord],
    failure_blocked: bool,
) -> Vec<String> {
    let failed: Vec<&HookRunRecord> = runs.iter().filter(|run| run_failed(run)).collect();
    if failed.is_empty() {
        return warnings.to_vec();
    }
    warnings
        .iter()
        .map(|warning| {
            let is_failure = failed.iter().any(|run| {
                run.warnings.iter().any(|w| w == warning) || warning.contains(&run.summary)
            });
            if !is_failure {
                return warning.clone();
            }
            let outcome = if failure_blocked {
                "已按配置拦截本次操作并告知模型"
            } else {
                "命令仍继续执行"
            };
            format!("{warning}（钩子运行失败：{outcome}）")
        })
        .collect()
}

/// 启动脚本检查：返回可读警告列表（同一脚本只报一次）。
pub(super) fn startup_script_warnings(configs: &[HooksConfig], cwd: &str) -> Vec<String> {
    let mut found = Vec::new();
    for config in configs {
        for event in HookEvent::ALL {
            for group in config.event_groups(event) {
                for handler in &group.hooks {
                    let HookHandlerConfig::Command(command) = handler else {
                        continue;
                    };
                    if let Some(problem) = check_command_script(&command.command, Path::new(cwd)) {
                        let message = format!(
                            "钩子脚本检查（{}）：{problem}（命令 `{}`，事件 {}）",
                            command.status_message.as_deref().unwrap_or("启动检查"),
                            command.command,
                            event.as_str()
                        );
                        if !found.contains(&message) {
                            found.push(message);
                        }
                    }
                }
            }
        }
    }
    found
}

/// 只检查简单单命令里直接调用的脚本路径；复合 shell 命令或内建工具不猜测，避免误报。
pub(super) fn check_command_script(command: &str, cwd: &Path) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|ch| {
            matches!(
                ch,
                '|' | ';' | '&' | '>' | '<' | '$' | '`' | '*' | '?' | '(' | ')' | '{'
            )
        })
    {
        return None;
    }
    let tokens = split_words(trimmed);
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        if token == "env" || token.contains('=') && !token.starts_with('=') {
            index += 1;
            continue;
        }
        break;
    }
    let first = tokens.get(index)?;
    let interpreter = is_interpreter(first);
    let script = if interpreter {
        index += 1;
        while let Some(token) = tokens.get(index) {
            if !token.starts_with('-') && !token.contains('=') {
                break;
            }
            if is_inline_code_flag(first, token) {
                // `sh -c '...'`、`python3 -c '...'`、`node -e '...'` 等内联代码参数后面是代码而不是脚本路径。
                return None;
            }
            index += 1;
        }
        tokens.get(index)?
    } else {
        first
    };
    let is_script_path = script.contains('/') || is_script_extension(script);
    if !is_script_path || (!interpreter && !script.contains('/')) {
        // 裸命令名（如 `echo`、`jq`）走 PATH 查找，不在这里误报；`./x.sh` 这类含路径的才查。
        return None;
    }
    let path = resolve_path(script, cwd);
    if !path.exists() {
        return Some(format!("脚本文件不存在：{}", path.display()));
    }
    if interpreter {
        if !path.is_file() {
            return Some(format!("脚本路径不是普通文件：{}", path.display()));
        }
        return None;
    }
    check_executable(&path)
}

fn is_interpreter(token: &str) -> bool {
    let base = Path::new(token)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    matches!(
        base.as_str(),
        "sh" | "bash"
            | "dash"
            | "zsh"
            | "ash"
            | "python"
            | "python3"
            | "python3.12"
            | "python3.11"
            | "node"
            | "perl"
            | "ruby"
            | "pwsh"
    )
}

/// 解释器的内联代码参数（`-c`、`-e`、`--eval` 等）后面跟的是代码而不是脚本路径。
fn is_inline_code_flag(interpreter: &str, flag: &str) -> bool {
    if !flag.starts_with('-') || flag == "-" || flag == "--" {
        return false;
    }
    let base = Path::new(interpreter)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(long) = flag.strip_prefix("--") {
        return match base.as_str() {
            "node" => matches!(long, "eval" | "print"),
            "pwsh" => long.eq_ignore_ascii_case("command"),
            _ => false,
        };
    }
    let letters = &flag[1..];
    match base.as_str() {
        "node" => letters.contains('e') || letters.contains('p'),
        "perl" | "ruby" => letters.contains('e'),
        "pwsh" => {
            let lower = letters.to_ascii_lowercase();
            matches!(lower.as_str(), "c" | "cmd" | "command")
        }
        _ => letters.contains('c'),
    }
}

fn is_script_extension(token: &str) -> bool {
    [".sh", ".bash", ".py", ".js", ".mjs", ".ts"]
        .iter()
        .any(|ext| token.ends_with(ext))
}

fn resolve_path(raw: &str, cwd: &Path) -> PathBuf {
    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join(rest))
    } else {
        None
    };
    let path = expanded.unwrap_or_else(|| PathBuf::from(raw));
    if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    }
}

fn check_executable(path: &Path) -> Option<String> {
    if !path.is_file() {
        return Some(format!("脚本路径不是普通文件：{}", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path)
            .map(|m| m.permissions().mode())
            .ok()?;
        if mode & 0o111 == 0 {
            return Some(format!(
                "脚本没有可执行权限（缺少 x 位）：{}（请 chmod +x 或改用 sh/bash 调用）",
                path.display()
            ));
        }
    }
    None
}

/// 轻量分词：处理单/双引号包裹的路径；无需展开变量（含 `$` 的命令已被跳过）。
fn split_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    for ch in input.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                word.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        } else {
            word.push(ch);
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command_config(command: &str) -> HooksConfig {
        HooksConfig::from_settings(&serde_json::json!({
            "hooks": {
                "PreToolUse": [{
                    "matcher": ".*",
                    "hooks": [{ "type": "command", "command": command }]
                }]
            }
        }))
        .config
    }

    #[test]
    fn missing_script_and_non_executable_script_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let missing = command_config("./hooks/missing.sh");
        let warnings = startup_script_warnings(&[missing], &dir.path().to_string_lossy());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("脚本文件不存在"), "{warnings:?}");

        let script = dir.path().join("plain.sh");
        std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o644)).unwrap();
            let config = command_config("./plain.sh");
            let warnings = startup_script_warnings(&[config], &dir.path().to_string_lossy());
            assert_eq!(warnings.len(), 1);
            assert!(warnings[0].contains("没有可执行权限"), "{warnings:?}");
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let config = command_config("./plain.sh");
            assert!(startup_script_warnings(&[config], &dir.path().to_string_lossy()).is_empty());
        }

        // 经 sh 调用时只看文件存在，不要求 x 位。
        std::fs::write(&script, "#!/bin/sh\n").unwrap();
        let via_sh = command_config("sh plain.sh");
        assert!(startup_script_warnings(&[via_sh], &dir.path().to_string_lossy()).is_empty());
        let missing_sh = command_config("sh missing-plain.sh");
        assert_eq!(
            startup_script_warnings(&[missing_sh], &dir.path().to_string_lossy()).len(),
            1
        );
    }

    #[test]
    fn compound_commands_and_shell_builtins_are_not_false_positives() {
        let dir = tempfile::tempdir().unwrap();
        for command in [
            "cat >> start.jsonl; printf '{}\\n' > other.jsonl",
            "printf 'ok\\n'",
            "echo hello",
            "sh -c 'exit 2'",
            "./a.sh && ./b.sh",
            "command -v jq >/dev/null",
        ] {
            assert!(
                check_command_script(command, dir.path()).is_none(),
                "unexpected warning for {command}"
            );
        }
    }

    #[test]
    fn inline_code_flags_are_not_checked_as_script_paths() {
        let dir = tempfile::tempdir().unwrap();
        for command in [
            "sh -c 'cat /etc/hostname'",
            "bash -ec 'ls /tmp'",
            "python3 -c 'x = 1/2'",
            "node -e 'let x = \"/tmp/x\"'",
            "node --eval 'let x = \"/tmp/x\"'",
            "pwsh -c 'Get-Item /tmp/x'",
        ] {
            assert!(
                check_command_script(command, dir.path()).is_none(),
                "inline code must not be treated as script path: {command}"
            );
        }
        // 非内联代码的选项仍然会继续找后面的脚本路径。
        assert!(check_command_script("sh -e ./missing-flag-script.sh", dir.path()).is_some());
        assert!(check_command_script("node --check ./missing.js", dir.path()).is_some());
    }

    #[test]
    fn failure_warning_suffix_explains_execution_without_touching_exit_two() {
        let run = HookRunRecord {
            event: HookEvent::PreToolUse,
            source: kiana_policy::hooks::HookSource::Project,
            handler: kiana_policy::hooks::HookHandlerKind::Command,
            summary: "sh missing.sh".to_string(),
            outcome: HookAuditOutcome::Warning,
            exit_code: Some(127),
            http_status: None,
            stdout: String::new(),
            stderr: String::new(),
            output_truncated: false,
            duration: std::time::Duration::from_millis(5),
            asynchronous: false,
            status_message: None,
            warnings: vec!["project command hook `sh missing.sh` exited with status 127".into()],
        };
        let raw = run.warnings.clone();
        let warn_mode = warning_messages(&raw, std::slice::from_ref(&run), false);
        assert!(warn_mode[0].contains("status 127"));
        assert!(warn_mode[0].contains("命令仍继续执行"));

        let block_mode = warning_messages(&raw, std::slice::from_ref(&run), true);
        assert!(block_mode[0].contains("已按配置拦截本次操作并告知模型"));

        // exit 2 的 Notification 警告不附加后缀。
        let exit_two = HookRunRecord {
            outcome: HookAuditOutcome::Warning,
            exit_code: Some(2),
            summary: "printf".to_string(),
            warnings: vec!["notification hook exited with exit code 2".into()],
            ..run
        };
        let exit_two_raw = exit_two.warnings.clone();
        assert_eq!(
            warning_messages(&exit_two_raw, &[exit_two], true),
            exit_two_raw
        );
    }
}
