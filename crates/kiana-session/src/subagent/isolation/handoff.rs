//! 子代理保留副本的合回、差异预览、丢弃与默认 git 忽略（issue #288）。
//!
//! 子模块：
//! - [`store`]：带版本号的交接 sidecar（`<state_dir>/changes/<id>.json`），跨进程重启后
//!   用 baseline 重新捕获副本最新 delta，不依赖进程内状态；
//! - [`ops`]：副本发现、磁盘占用、临时 worktree 合并验证（冲突保护 + 合并后检查）与应用清理。

mod apply;
mod ops;
mod store;
mod view;

pub(crate) use apply::{
    CHECK_TIMEOUT, CheckOutcome, MERGE_CANCELLED_MESSAGE, MergeCheckRequest, tail_text,
};
pub(crate) use ops::{
    HandoffScope, execute_tasks_subcommand, isolation_outcome_notice, maybe_auto_apply,
};
pub(crate) use store::{
    HandoffSidecar, SIDECAR_VERSION, remove_handoff_sidecar, save_handoff_sidecar,
    save_handoff_sidecar_preserving_baseline,
};
pub(crate) use view::{format_pending_isolated_section, list_pending_isolated_copies};

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::process::Command;

/// 确保 `.kiana/subagents/` 不进入 `git status`（写入 git common dir 的 `info/exclude`）。
///
/// 只在 `repo_root` 确实是 git 仓库、且 `.kiana/subagents` 不是符号链接时写 `info/exclude`；
/// 不改动用户跟踪的 `.gitignore`。
pub(crate) fn ensure_subagents_excluded(repo_root: &Path) {
    let Some(exclude) = git_info_exclude(repo_root) else {
        return;
    };
    let line = ".kiana/subagents/";
    let existing = std::fs::read_to_string(&exclude).unwrap_or_default();
    if existing.lines().any(|entry| entry.trim() == line) {
        return;
    }
    if let Some(parent) = exclude.parent() {
        if parent.is_symlink() || std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
    text.push('\n');
    let tmp = exclude.with_extension(format!("kiana-{}.tmp", std::process::id()));
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &exclude).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        });
    }
}

fn git_info_exclude(repo_root: &Path) -> Option<PathBuf> {
    if symlink_metadata_is_symlink(&repo_root.join(".kiana"))
        || symlink_metadata_is_symlink(&repo_root.join(".kiana").join("subagents"))
    {
        return None;
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["rev-parse", "--git-common-dir"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    let raw_path = PathBuf::from(raw);
    let git_dir = if raw_path.is_absolute() {
        raw_path
    } else {
        repo_root.join(raw_path)
    };
    Some(git_dir.join("info").join("exclude"))
}

fn symlink_metadata_is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}
