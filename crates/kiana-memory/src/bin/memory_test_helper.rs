//! 并发测试辅助进程。仅供 `tests/` 使用；不属于产品 API。
//!
//! 用法：
//!
//! ```text
//! memory_test_helper write <memory-root> <name> <body> <lock-timeout-ms>
//! memory_test_helper hold-lock <memory-root> <hold-ms>
//! memory_test_helper claim <memory-root> <owner> <hold-ms> <ttl-ms>
//! ```
//!
//! `write` 在锁竞争失败时退出码 2，stdout 打印 `err lock timed out`。
//! `claim` 打印 `claimed <expires>` 或 `busy <owner>`，退出码始终 0（除非参数/IO 错误）。

use std::io::{self, Write};
use std::process::ExitCode;
use std::time::Duration;

use kiana_memory::{
    ClaimOutcome, FileExtractionStore, FileLock, MemoryConfig, MemoryEntryDraft, MemoryScope,
    MemoryService, MemoryStore, MemoryType, ScopePaths, WriteBatch, WriteSource,
};

fn main() -> io::Result<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut out = io::stdout().lock();
    match run(&args, &mut out) {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err((code, message)) => {
            writeln!(out, "err {message}")?;
            Ok(ExitCode::from(code))
        }
    }
}

fn output_error(error: io::Error) -> (u8, String) {
    (1, error.to_string())
}

fn run(args: &[String], out: &mut impl Write) -> Result<(), (u8, String)> {
    match args.first().map(String::as_str) {
        Some("write") => {
            let root = arg(args, 1)?;
            let name = arg(args, 2)?;
            let body = arg(args, 3)?;
            let timeout_ms = arg(args, 4)?
                .parse::<u64>()
                .map_err(|_| (64, "lock-timeout-ms must be an integer".to_string()))?;
            let config = MemoryConfig {
                lock_timeout: Duration::from_millis(timeout_ms),
                ..MemoryConfig::default()
            };
            let paths = ScopePaths::at_root(MemoryScope::Project, root);
            let store = MemoryStore::open(paths, config).map_err(|error| (1, error.to_string()))?;
            let service = MemoryService::trusted(store);
            let report = service
                .apply(
                    WriteBatch::new().add(MemoryEntryDraft::new(
                        name,
                        "helper-created entry",
                        MemoryType::User,
                        body,
                    )),
                    WriteSource::Test,
                )
                .map_err(|error| (2, error.to_string()))?;
            writeln!(out, "ok {} {}", report.revision, report.applied.len()).map_err(output_error)
        }
        Some("hold-lock") => {
            let root = arg(args, 1)?;
            let hold_ms = arg(args, 2)?
                .parse::<u64>()
                .map_err(|_| (64, "hold-ms must be an integer".to_string()))?;
            let paths = ScopePaths::at_root(MemoryScope::Project, root);
            paths
                .ensure_dirs()
                .map_err(|error| (1, error.to_string()))?;
            let lock = FileLock::acquire(&paths.lock_path, Duration::from_secs(2))
                .map_err(|error| (2, error.to_string()))?;
            writeln!(out, "locked").map_err(output_error)?;
            std::thread::sleep(Duration::from_millis(hold_ms));
            drop(lock);
            writeln!(out, "released").map_err(output_error)
        }
        Some("claim") => {
            let root = arg(args, 1)?;
            let owner = arg(args, 2)?;
            let hold_ms = arg(args, 3)?
                .parse::<u64>()
                .map_err(|_| (64, "hold-ms must be an integer".to_string()))?;
            let ttl_ms = arg(args, 4)?
                .parse::<u64>()
                .map_err(|_| (64, "ttl-ms must be an integer".to_string()))?;
            let paths = ScopePaths::at_root(MemoryScope::Project, root);
            paths
                .ensure_dirs()
                .map_err(|error| (1, error.to_string()))?;
            let state = FileExtractionStore::for_scope(&paths, Duration::from_secs(2));
            match state
                .claim(&owner, ttl_ms)
                .map_err(|error| (1, error.to_string()))?
            {
                ClaimOutcome::Claimed { lease, .. } => {
                    let written = writeln!(
                        out,
                        "claimed {} {} {}",
                        lease.owner, lease.expires_at_ms, lease.attempt
                    );
                    if written.is_ok() {
                        std::thread::sleep(Duration::from_millis(hold_ms));
                    }
                    let _ = state.release(&owner);
                    written.map_err(output_error)?;
                }
                ClaimOutcome::Busy { lease } => {
                    writeln!(out, "busy {} {}", lease.owner, lease.expires_at_ms)
                        .map_err(output_error)?;
                }
            }
            Ok(())
        }
        _ => Err((64, "usage: write|hold-lock|claim ...".to_string())),
    }
}

fn arg(args: &[String], index: usize) -> Result<String, (u8, String)> {
    args.get(index)
        .cloned()
        .ok_or_else(|| (64, format!("missing argument {}", index + 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_claim_pipe_releases_lease() {
        let root = tempfile::tempdir().expect("memory root");
        let dir = root.path().to_str().expect("test path");
        let args = ["claim", dir, "owner", "0", "60000"].map(str::to_owned);
        let (reader, mut writer) = io::pipe().expect("pipe");
        drop(reader);

        let (code, _) = run(&args, &mut writer).expect_err("broken output pipe");
        assert_eq!(code, 1);
        let paths = ScopePaths::at_root(MemoryScope::Project, root.path());
        let state = FileExtractionStore::for_scope(&paths, Duration::from_secs(2));
        let snapshot = state.load().expect("read state");
        assert_eq!(snapshot.revision, 2, "one claim and one release");
        assert!(snapshot.lease.is_none());
    }
}
