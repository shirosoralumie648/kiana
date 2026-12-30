//! 列出外部助手候选，将协议日志迁移、预演与回滚委托给 `kiana-server`。

mod assistants;

use std::path::Path;

pub use kiana_server::protocol_migration::migrate_if_present;
use kiana_server::protocol_migration::{migrate_logs, rollback_logs};

use crate::cli::setup::Output;

const USAGE: &str = "Usage: kiana protocol migrate [--dir <agentDir>] [--dry-run] [--rollback]\n       kiana protocol assistants  查看外部助手候选（只读，不启动）";

pub(crate) fn run(args: &[String], agent_dir: &Path, output: &Output) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        output.write_line_stdout(USAGE);
        return 0;
    }
    if args.first().is_some_and(|arg| arg == "assistants") {
        if args.len() != 1 {
            output.write_line_stderr(USAGE);
            return 1;
        }
        return assistants::list(output);
    }
    let result = (|| {
        let mut args = args.iter().map(String::as_str);
        if args.next() != Some("migrate") {
            return Err(USAGE.to_string());
        }
        let mut dir = None;
        let mut dry_run = false;
        let mut rollback = false;
        while let Some(arg) = args.next() {
            match arg {
                "--dir" if dir.is_none() => {
                    dir = Some(Path::new(
                        args.next()
                            .filter(|path| !path.is_empty() && !path.starts_with("--"))
                            .ok_or("missing value for --dir")?,
                    ));
                }
                "--dry-run" => dry_run = true,
                "--rollback" => rollback = true,
                _ => return Err(format!("unknown protocol argument: {arg}\n{USAGE}")),
            }
        }
        let root = dir.unwrap_or(agent_dir);
        let report = |message: &str| output.write_line_stdout(message);
        if rollback {
            rollback_logs(root, dry_run, &report)
        } else {
            migrate_logs(root, dry_run, &report)
        }
    })();
    if let Err(error) = result {
        output.write_line_stderr(&format!("Error: {error}"));
        1
    } else {
        0
    }
}
