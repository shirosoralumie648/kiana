//! ownership 记录的同步读写实现，便于整段放进 `spawn_blocking`。

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use serde_json::json;

use super::{ensure_directories, fs_error, path_metadata, validate_worktree_name};
use crate::subagent::isolation::{IsolationBackend, IsolationMode, WorkspaceOwnership};

/// 读取 ownership 记录的纯同步实现，便于整段放进 `spawn_blocking`（闭包不借用 `self`）。
pub(super) fn read_ownership_at(
    state: &Path,
    repository: &Path,
    root: &Path,
    name: &str,
) -> Result<Option<WorkspaceOwnership>, String> {
    validate_worktree_name(name)?;
    let path = state.join("ownership").join(format!("{name}.json"));
    let Some(metadata) = path_metadata(&path).map_err(fs_error)? else {
        return Ok(None);
    };
    if !metadata.is_file() {
        return Err(format!(
            "invalid worktree ownership file: {}",
            path.display()
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(&path).map_err(fs_error)?;
    let record: WorkspaceOwnership = serde_json::from_reader(io::BufReader::new(file))
        .map_err(|error| format!("invalid worktree ownership: {error}"))?;
    if record.id != name
        || record.mode != IsolationMode::Worktree
        || record.backend != IsolationBackend::GitWorktree
        || record.state_dir.as_path() != state
        || record.original_root.as_path() != repository
        || record.git_root.as_deref() != Some(repository)
        || record.workspace_root != root.join(name)
        || record.worktree_path.as_deref() != Some(record.workspace_root.as_path())
        || record.branch.as_deref().is_none_or(str::is_empty)
    {
        return Err(format!("invalid worktree ownership: {}", path.display()));
    }
    Ok(Some(record))
}

/// 写 ownership 记录的纯同步实现，便于整段放进 `spawn_blocking`。
pub(super) fn write_ownership_at(state: &Path, record: &WorkspaceOwnership) -> io::Result<()> {
    let path = record.record_path();
    let directory = state.join("ownership");
    ensure_directories(&directory, false)?;
    let mut value = json!({
        "id": record.id,
        "mode": record.mode,
        "backend": record.backend,
        "originalRoot": record.original_root.to_string_lossy(),
        "workspaceRoot": record.workspace_root.to_string_lossy(),
        "worktreePath": record.worktree_path.as_deref().map(Path::to_string_lossy),
        "stateDir": record.state_dir.to_string_lossy(),
        "gitRoot": record.git_root.as_deref().map(Path::to_string_lossy),
        "branch": record.branch,
        "head": record.head,
        "nestedRepos": record.nested_repos,
        "createdAtMs": record.created_at_ms,
        "pid": record.pid,
        "processStartToken": record.process_start_token,
        "retained": record.retained,
    });
    value = kiana_json::sort_js_keys(&kiana_json::normalize_numbers(value));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(kiana_json::stringify(&value).as_bytes())?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(path)?;
    Ok(())
}
