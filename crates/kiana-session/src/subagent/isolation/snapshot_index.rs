//! 在单独的 Git 索引中构造工作区基线快照，避免改变用户当前的暂存选择。

use std::path::{Path, PathBuf};
use std::process::Command;

use super::{IsolationError, RepoBaseline, path_string};

/// 构造 baseline 快照对应的 index（HEAD + staged + unstaged + untracked）。
///
/// 返回临时 index 文件路径，调用方把 `GIT_INDEX_FILE` 指向它，让 `git diff` /
/// `git ls-files` 以「baseline 快照」而不是 HEAD/当前 index 为基准：
/// - 父工作区在 baseline 时可能已经是脏的（cow-clone 拷贝的就是这份脏状态），
///   用 HEAD 作基准会把父改动混进子代理的 delta，且无法应用到 baseline 快照；
/// - baseline-untracked 文件被修改/删除/`git add` 成 tracked 时，diff 会正确
///   表现为「修改/删除」，而不是「新建」或干脆漏掉。
#[expect(
    clippy::disallowed_methods,
    reason = "临时 patch/index 文件交给 git read-tree/apply 读取，需保留现有临时文件生命周期"
)]
pub(super) fn baseline_snapshot_index(
    repo: &Path,
    baseline: &RepoBaseline,
) -> Result<PathBuf, IsolationError> {
    let index = std::env::temp_dir().join(format!("kiana-index-{}", uuid::Uuid::new_v4()));
    let result = (|| {
        let envs = [("GIT_INDEX_FILE", index.as_os_str())];
        if let Some(head) = &baseline.head {
            run_git_env(repo, &envs, &["read-tree", head])?;
        } else {
            run_git_env(repo, &envs, &["read-tree", "--empty"])?;
        }
        for patch in [&baseline.staged_patch, &baseline.unstaged_patch] {
            if patch.is_empty() {
                continue;
            }
            let path = std::env::temp_dir().join(format!(
                "kiana-baseline-patch-{}.patch",
                uuid::Uuid::new_v4()
            ));
            std::fs::write(&path, patch)?;
            let applied = run_git_env(
                repo,
                &envs,
                &[
                    "apply",
                    "--cached",
                    "--binary",
                    "--whitespace=nowarn",
                    &path_string(&path),
                ],
            );
            let _ = std::fs::remove_file(&path);
            applied?;
        }
        for file in &baseline.untracked {
            let object = hash_object_stdin(repo, &file.bytes)?;
            let mode = if file.mode & 0o170000 == 0o120000 {
                "120000".to_string()
            } else {
                format!("{:o}", file.mode & 0o7777)
            };
            run_git_env(
                repo,
                &envs,
                &[
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    &format!("{mode},{object},{}", file.path),
                ],
            )?;
        }
        Ok(())
    })();
    result.map(|()| index.clone()).inspect_err(|_| {
        let _ = std::fs::remove_file(&index);
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "git 子进程需保留 GIT_INDEX_FILE 环境与输出解析语义"
)]
pub(super) fn run_git_env(
    root: &Path,
    envs: &[(&str, &std::ffi::OsStr)],
    args: &[&str],
) -> Result<Vec<u8>, IsolationError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(super::git_path(root))
        .envs(envs.iter().map(|(key, value)| (key, value)))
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

#[expect(
    clippy::disallowed_methods,
    reason = "git hash-object 需经 stdin 传数据并保留输出解析语义"
)]
fn hash_object_stdin(repo: &Path, bytes: &[u8]) -> Result<String, IsolationError> {
    use std::io::Write as _;

    let mut child = Command::new("git")
        .arg("-C")
        .arg(super::git_path(repo))
        .args(["hash-object", "-w", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| IsolationError::GitUnavailable {
            message: error.to_string(),
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes)?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| IsolationError::GitUnavailable {
            message: error.to_string(),
        })?;
    if !output.status.success() {
        return Err(IsolationError::GitCommand {
            args: "hash-object -w --stdin".to_string(),
            status: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}
