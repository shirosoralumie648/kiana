//! `kiana skill lint [路径…]`：检查技能目录里的多余文件、失效链接、未引用参考文件、
//! 重复素材、过长正文和重复目录。
//!
//! 不指定路径时检查用户技能目录（`<agent_dir>/skills`）和项目技能目录
//! （`<cwd>/.kiana/skills`）；目录不存在视为没有技能，不算错误。显式给出的路径不存在
//! 时返回退出码 2。发现问题时逐条列出并返回 1，没有问题时返回 0。

use crate::cli::setup::Output;
use kiana_core::config::CONFIG_DIR_NAME;
use kiana_resources::skills::lint_skill_paths;
use std::path::{Path, PathBuf};

const USAGE: &str = "\
用法: kiana skill lint [路径…]

检查技能目录是否有多余文件、失效链接、未引用参考文件、重复素材、过长正文或重复目录。
不指定路径时检查用户和项目的技能目录。";

/// 处理 `kiana skill ...` 子命令，`args` 不含开头的 `skill`。
pub(super) fn run(args: &[String], cwd: &str, agent_dir: &str, output: &Output) -> i32 {
    let Some(subcommand) = args.first() else {
        output.write_line_stderr(USAGE);
        return 2;
    };
    if matches!(subcommand.as_str(), "-h" | "--help") {
        output.write_line_stdout(USAGE);
        return 0;
    }
    if subcommand != "lint" {
        output.write_line_stderr(&format!("Error: 未知子命令 {subcommand}\n{USAGE}"));
        return 2;
    }

    let mut paths = Vec::new();
    for arg in &args[1..] {
        if arg == "-h" || arg == "--help" {
            output.write_line_stdout(USAGE);
            return 0;
        }
        if arg.starts_with('-') {
            output.write_line_stderr(&format!("Error: 未知选项 {arg}\n{USAGE}"));
            return 2;
        }
        let path = PathBuf::from(arg);
        if !path.exists() {
            output.write_line_stderr(&format!("Error: 路径不存在：{}", path.display()));
            return 2;
        }
        paths.push(path);
    }
    let explicit = !paths.is_empty();
    if !explicit {
        let user_dir = Path::new(agent_dir).join("skills");
        let project_dir = Path::new(cwd).join(CONFIG_DIR_NAME).join("skills");
        for path in [user_dir, project_dir] {
            if path.exists() {
                paths.push(path);
            }
        }
    }

    let report = lint_skill_paths(&paths);
    if report.is_clean() {
        output.write_line_stdout(&format!(
            "已检查 {} 个技能，没有发现问题。",
            report.skill_count
        ));
        return 0;
    }
    output.write_line_stdout(&format!(
        "已检查 {} 个技能，发现 {} 个问题：",
        report.skill_count,
        report.issues.len()
    ));
    for issue in &report.issues {
        output.write_line_stdout(&format!("  {issue}"));
    }
    1
}
