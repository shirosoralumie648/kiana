//! 仅报告固定文件名的匹配情况。结果没有可用于启动程序的路径。

use std::env;
use std::path::{Path, PathBuf};

use crate::cli::setup::Output;

pub(super) fn list(output: &Output) -> i32 {
    let Ok(cwd) = Path::new(".").canonicalize() else {
        output.write_line_stderr("无法确认当前目录，未检查外部助手候选。");
        return 1;
    };
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<_> = env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .filter_map(|dir| dir.canonicalize().ok())
        .filter(|dir| !dir.starts_with(&cwd))
        .collect();

    output.write_line_stdout("外部助手候选（只检查 PATH 中的同名文件，未启动或授权，暂不能派活）");
    for (label, name) in [
        ("Codex CLI", "codex"),
        ("Codex ACP 适配器", "codex-acp"),
        ("Claude Code", "claude"),
        ("Claude ACP 适配器", "claude-agent-acp"),
        ("Gemini CLI", "gemini"),
    ] {
        let status = if found(&dirs, &cwd, name) {
            "发现同名文件"
        } else {
            "未发现"
        };
        output.write_line_stdout(&format!("{label} ({name})  {status}"));
    }
    output.write_line_stdout("版本、登录状态和 ACP 兼容性未核实，用量未知。");
    0
}

fn found(dirs: &[PathBuf], cwd: &Path, name: &str) -> bool {
    let suffixes: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    dirs.iter().any(|dir| {
        suffixes.iter().any(|suffix| {
            let path = dir.join(format!("{name}{suffix}"));
            let Ok(target) = path.canonicalize() else {
                return false;
            };
            // 也排除通过目录外的符号链接指回当前项目的文件。
            if target.starts_with(cwd) {
                return false;
            }
            let Ok(metadata) = target.metadata() else {
                return false;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 == 0 {
                    return false;
                }
            }
            metadata.is_file()
        })
    })
}
