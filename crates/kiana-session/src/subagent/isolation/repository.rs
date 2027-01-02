//! Repository boundary detection and Git plumbing for isolated workspaces.

use super::*;

/// Git for Windows accepts ordinary drive and UNC paths. Only use a shorter
/// spelling if it resolves back to the same directory.
pub(super) fn git_path(path: &Path) -> PathBuf {
    kiana_core::workspace_path::for_session(path.to_path_buf())
}

fn worktree_directory(canonical: PathBuf) -> Result<PathBuf, IsolationError> {
    let path = kiana_core::workspace_path::for_session(canonical);
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(
            path.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(_, _))
        ) {
            return Err(IsolationError::unsupported(
                IsolationMode::Worktree,
                "cannot verify an ordinary Windows path for Git; use a shorter project or state directory on a drive or UNC share",
            ));
        }
    }
    Ok(path)
}

/// Resolve the existing parents before appending the not-yet-created worktree.
/// Keep the spelling in the ownership record, Git command and child cwd identical.
pub(super) fn worktree_roots(
    ownership: &mut WorkspaceOwnership,
    root: PathBuf,
    state: PathBuf,
) -> Result<(PathBuf, PathBuf, PathBuf), IsolationError> {
    let root = worktree_directory(root)?;
    let state = worktree_directory(state)?;
    let git_root = git_toplevel(&root)?;
    #[cfg(windows)]
    let git_root = worktree_directory(git_root.canonicalize()?)?;
    // The original root is the canonical project identity used by Resume and Fleet.
    // Only the path for Git and the child workspace use the verified short spelling.
    ownership.state_dir = state.clone();
    Ok((root, state, git_root))
}

pub(super) fn add_worktree_error(error: IsolationError, path: &Path) -> IsolationError {
    let IsolationError::GitCommand { stderr, .. } = error else {
        return error;
    };
    let reason = format!("git worktree add failed: {stderr}");
    #[cfg(windows)]
    let reason = {
        use std::os::windows::ffi::OsStrExt;
        // Include the .git entry and terminating NUL in the legacy MAX_PATH length.
        if path.join(".git").as_os_str().encode_wide().count() >= 260
            || stderr.to_ascii_lowercase().contains("too long")
        {
            format!(
                "{reason}. The worktree path may be too long for Git on Windows. Use a shorter project or state directory."
            )
        } else {
            reason
        }
    };
    #[cfg(not(windows))]
    let _ = path;
    IsolationError::unsupported(IsolationMode::Worktree, reason)
}

/// A recorded checkout may already be gone during rollback. In that case map
/// only a normal suffix under the verified state root, including older Windows
/// records that kept the extended prefix. Never rewrite an existing target.
pub(super) fn ownership_target(path: &Path, canonical_state: &Path) -> PathBuf {
    match path.canonicalize() {
        Ok(target) => target,
        Err(error) => {
            if cfg!(windows)
                && error.kind() == io::ErrorKind::NotFound
                && let Some(relative) =
                    kiana_core::workspace_path::strip_root(path, canonical_state)
                && relative
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                return canonical_state.join(relative);
            }
            path.to_path_buf()
        }
    }
}

/// worktree 路径是否注册在 `git_root` 的 worktree 列表里。
pub(super) fn worktree_registered(
    git_root: &Path,
    worktree: &Path,
) -> Result<bool, IsolationError> {
    let output = run_git(git_root, &["worktree", "list", "--porcelain"])?;
    let target = std::fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
    for line in output.split(|byte| *byte == b'\n') {
        let Some(rest) = line.strip_prefix(b"worktree ") else {
            continue;
        };
        let listed = String::from_utf8_lossy(rest).trim().to_string();
        if listed.is_empty() {
            continue;
        }
        let candidate = std::fs::canonicalize(&listed).unwrap_or_else(|_| PathBuf::from(&listed));
        if candidate == target {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn git_toplevel(root: &Path) -> Result<PathBuf, IsolationError> {
    let output = run_git(root, &["rev-parse", "--show-toplevel"]).map_err(|error| match error {
        IsolationError::GitCommand { .. } => IsolationError::NotGitRepository {
            root: root.to_path_buf(),
        },
        other => other,
    })?;
    let text = String::from_utf8_lossy(&output).trim().to_string();
    if text.is_empty() {
        return Err(IsolationError::NotGitRepository {
            root: root.to_path_buf(),
        });
    }
    Ok(PathBuf::from(text))
}

pub(super) fn require_repository_root(root: &Path) -> Result<(), IsolationError> {
    let actual = std::fs::canonicalize(git_toplevel(root)?)?;
    if actual != root {
        return Err(IsolationError::BaselineMismatch {
            expected: root.to_path_buf(),
            actual,
        });
    }
    Ok(())
}

pub(super) fn git_head(root: &Path) -> Result<Option<String>, IsolationError> {
    match run_git(root, &["rev-parse", "HEAD"]) {
        Ok(output) => {
            let text = String::from_utf8_lossy(&output).trim().to_string();
            Ok((!text.is_empty()).then_some(text))
        }
        Err(IsolationError::GitCommand { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "git 子进程需保留参数、工作目录与输出解析语义"
)]
pub(super) fn run_git(root: &Path, args: &[&str]) -> Result<Vec<u8>, IsolationError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(git_path(root))
        .args(args)
        .output()
        .map_err(|error| IsolationError::GitUnavailable {
            message: error.to_string(),
        })?;
    if !output.status.success() {
        return Err(IsolationError::GitCommand {
            args: args.join(" "),
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(output.stdout)
}

/// 查找工作区里指向外部仓库的 `.git` 指针（linked worktree / submodule 的
/// `gitdir:` 文件或符号链接）。目录形式的 `.git` 属于独立仓库，可以安全复制。
#[cfg(target_os = "linux")]
pub(super) fn find_gitdir_pointer(root: &Path, state_dir: &Path) -> Option<PathBuf> {
    let exclude = nested_state_dir(root, state_dir);
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if exclude.is_some_and(|exclude| path == exclude || path.starts_with(exclude)) {
                continue;
            }
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if entry.file_name() == ".git" {
                if !metadata.is_dir() {
                    return Some(path);
                }
                continue;
            }
            // 不跟随符号链接目录：复制阶段也只是复制链接本身。
            if metadata.is_dir() {
                stack.push(path);
            }
        }
    }
    None
}

pub(super) fn find_nested_repos(root: &Path, state_dir: &Path) -> Vec<PathBuf> {
    let exclude = nested_state_dir(root, state_dir);
    let mut results = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((directory, depth)) = stack.pop() {
        if depth > 8 {
            continue;
        }
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if exclude.is_some_and(|exclude| path == exclude || path.starts_with(exclude)) {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".git" {
                continue;
            }
            // `Path::is_dir()` 会跟随符号链接：一个 `cache -> /` 的链接会让创建隔离
            // 工作区的同步路径遍历整个文件系统（LocalSet 被阻塞），也可能把仓库外
            // 的 git 仓库记成 nested repo。符号链接一律不进入。
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                continue;
            }
            // `.git` 本身也不能跟随：linked worktree 的 `.git` 是文件，符号链接则
            // 可能指向任意位置。只有真实的目录/普通文件才算嵌套仓库边界。
            let has_git_entry = std::fs::symlink_metadata(path.join(".git"))
                .is_ok_and(|entry| entry.file_type().is_dir() || entry.file_type().is_file());
            if has_git_entry {
                if path != root {
                    results.push(path);
                }
                continue;
            }
            if matches!(
                name.as_ref(),
                "target" | "node_modules" | ".venv" | "vendor"
            ) {
                continue;
            }
            stack.push((path, depth + 1));
        }
    }
    results.sort();
    results
}

/// Keep Git from rewriting the LF bytes asserted by the worktree tests.
#[cfg(test)]
pub(super) fn init_test_repository(path: &Path) {
    std::fs::create_dir_all(path).expect("repo dir");
    run_git(path, &["init", "-q"]).expect("init");
    run_git(path, &["config", "core.autocrlf", "false"]).expect("keep fixture bytes");
    run_git(path, &["config", "user.email", "test@example.com"]).expect("email");
    run_git(path, &["config", "user.name", "Test"]).expect("name");
}
