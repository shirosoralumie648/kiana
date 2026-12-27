//! 合回执行：冲突预检、临时 worktree 组合验证、合并后检查与原子写回。

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use super::super::repository::run_git;
use super::super::{
    IsolationOptions, WorkspaceBaseline, WorkspaceOwnership, apply_patch, capture_delta,
    list_ownership_records, repository_root,
};
use super::store::{HandoffSidecar, check_commands_from_criteria, load_handoff_sidecar};

const CHECK_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_UNTRACKED_COPY_BYTES: u64 = 64 * 1024 * 1024;

/// 单个副本捕获出的补丁集合。
pub(crate) struct DeltaBundle {
    pub id: String,
    pub root_patch: Vec<u8>,
    pub nested: Vec<(PathBuf, Vec<u8>)>,
    pub files: Vec<String>,
    pub check_commands: Vec<String>,
}

impl DeltaBundle {
    pub fn all_patches(&self) -> Vec<(PathBuf, &[u8])> {
        let mut list: Vec<(PathBuf, &[u8])> = Vec::new();
        if !self.root_patch.is_empty() {
            list.push((PathBuf::new(), &self.root_patch));
        }
        for (rel, patch) in &self.nested {
            if !patch.is_empty() {
                list.push((rel.clone(), patch));
            }
        }
        list
    }
}

/// 保留副本对应的用户仓库顶层目录。
pub(crate) fn target_git_root(ownership: &WorkspaceOwnership) -> Result<PathBuf, String> {
    repository_root(&ownership.original_root).map_err(|error| error.to_string())
}

/// 副本内与 `sidecar.baseline`（或创建时 HEAD）对应的仓库根。
fn copy_repo_root(ownership: &WorkspaceOwnership) -> PathBuf {
    ownership
        .worktree_path
        .clone()
        .unwrap_or_else(|| ownership.workspace_root.clone())
}

pub(crate) fn capture_bundle(ownership: &WorkspaceOwnership) -> Result<DeltaBundle, String> {
    let root = std::fs::canonicalize(copy_repo_root(ownership)).map_err(|e| e.to_string())?;
    let sidecar = load_handoff_sidecar(&ownership.state_dir, &ownership.id)
        .map_err(|error| error.to_string())?;
    let baseline = baseline_for(&root, ownership, sidecar.as_ref());
    let options = IsolationOptions {
        state_dir: Some(ownership.state_dir.clone()),
        ..IsolationOptions::default()
    };
    let delta = capture_delta(&root, &baseline, &options).map_err(|error| error.to_string())?;
    let root_patch = delta.root_patch();
    let nested = delta
        .nested
        .iter()
        .map(|n| {
            let mut patch = n.tracked_patch.clone();
            if !patch.is_empty() && !patch.ends_with(b"\n") {
                patch.push(b'\n');
            }
            patch.extend_from_slice(&n.untracked_patch);
            (PathBuf::from(&n.path), patch)
        })
        .collect();
    let check_commands = sidecar
        .as_ref()
        .map(|s| check_commands_from_criteria(&s.acceptance_criteria))
        .unwrap_or_default();
    Ok(DeltaBundle {
        id: ownership.id.clone(),
        root_patch,
        nested,
        files: delta.changed_files,
        check_commands,
    })
}

fn baseline_for(
    root: &Path,
    ownership: &WorkspaceOwnership,
    sidecar: Option<&HandoffSidecar>,
) -> WorkspaceBaseline {
    if let Some(sidecar) = sidecar
        && sidecar.baseline.root == root
    {
        return sidecar.baseline.clone();
    }
    WorkspaceBaseline {
        root: root.to_path_buf(),
        repo: super::super::RepoBaseline {
            head: ownership.head.clone(),
            staged_patch: Vec::new(),
            unstaged_patch: Vec::new(),
            untracked: Vec::new(),
            skipped: Vec::new(),
        },
        nested: Vec::new(),
    }
}

/// 用 `git apply --check` 预检，只读不落盘。
fn check_patch(repo: &Path, patch: &[u8]) -> Result<(), String> {
    if patch.is_empty() {
        return Ok(());
    }
    let file = std::env::temp_dir().join(format!("kiana-check-{}.patch", uuid::Uuid::new_v4()));
    std::fs::write(&file, patch).map_err(|e| e.to_string())?;
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["apply", "--check", "--binary", "--whitespace=nowarn"])
        .arg(&file)
        .output();
    let _ = std::fs::remove_file(&file);
    let output = output.map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// 对用户仓库顶层预先做全量 `apply --check`；不覆盖任何未提交改动。
pub(crate) fn precheck_target(git_root: &Path, bundles: &[DeltaBundle]) -> Result<(), String> {
    for bundle in bundles {
        for (rel, patch) in bundle.all_patches() {
            let dir = git_root.join(rel);
            if let Err(stderr) = check_patch(&dir, patch) {
                let files = describe_patch_files(patch, &stderr);
                return Err(format!(
                    "副本 `{}` 与项目当前内容（可能包含你未提交的改动）冲突，未覆盖任何文件。\n\
                     冲突位置：{files}\n\
                     详情：{stderr}\n\
                     可以把这些冲突信息交给助手解决后再合回来。",
                    bundle.id
                ));
            }
        }
    }
    Ok(())
}

fn apply_bundle(target_root: &Path, bundle: &DeltaBundle) -> Result<(), String> {
    for (rel, patch) in bundle.all_patches() {
        apply_patch(&target_root.join(rel), patch).map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub(crate) fn apply_all_to_target(git_root: &Path, bundles: &[DeltaBundle]) -> Result<(), String> {
    // 先全部 check 再一次 apply；apply_bundle 内 git apply 本身原子。
    precheck_target(git_root, bundles)?;
    for bundle in bundles {
        apply_bundle(git_root, bundle)?;
    }
    Ok(())
}

/// 用户仓库当前状态指纹（HEAD + porcelain + 未提交 diff），用于合并验证期间检测外部改动。
pub(crate) fn workspace_fingerprint(git_root: &Path) -> String {
    let mut acc = Vec::new();
    for args in [
        &["rev-parse", "HEAD"][..],
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"][..],
        &["diff", "--binary", "HEAD"][..],
    ] {
        let out = Command::new("git")
            .arg("-C")
            .arg(git_root)
            .args(args)
            .output();
        if let Ok(out) = out {
            acc.extend_from_slice(&out.stdout);
        }
    }
    format!(
        "{}:{}",
        acc.len(),
        crate::subagent::result::sha256_hex(&acc)
    )
}

pub(crate) struct TempWorktree {
    git_root: PathBuf,
    pub(crate) path: PathBuf,
}

impl Drop for TempWorktree {
    fn drop(&mut self) {
        let path = self.path.to_string_lossy().into_owned();
        let _ = run_git(
            &self.git_root,
            &["worktree", "remove", "--force", path.as_str()],
        );
        if self.path.exists() {
            let _ = std::fs::remove_dir_all(&self.path);
        }
        let _ = run_git(&self.git_root, &["worktree", "prune"]);
    }
}

/// 在临时 worktree 里重建「用户当前工作区 + 各副本补丁」并逐个应用。
///
/// 返回 `(临时 worktree 根, 各副本应用的相对子目录)`；失败时临时目录自动清理。
pub(crate) fn prepare_merged_tree(
    git_root: &Path,
    original_root: &Path,
    bundles: &[DeltaBundle],
) -> Result<(TempWorktree, PathBuf), String> {
    let subdir = original_root
        .strip_prefix(git_root)
        .unwrap_or_else(|_| Path::new(""))
        .to_path_buf();
    let path = std::env::temp_dir().join(format!("kiana-merge-{}", uuid::Uuid::new_v4()));
    let path_str = path.to_string_lossy().into_owned();
    run_git(
        git_root,
        &["worktree", "add", "--detach", path_str.as_str(), "HEAD"],
    )
    .map_err(|e| format!("无法创建临时合并副本：{e}"))?;
    let guard = TempWorktree {
        git_root: git_root.to_path_buf(),
        path,
    };
    sync_uncommitted_to_tree(git_root, &guard.path)?;
    for (index, bundle) in bundles.iter().enumerate() {
        if let Err(stderr) = apply_bundle_checked(&guard.path, bundle) {
            let files = describe_patch_files(&bundle.root_patch, &stderr);
            if index == 0 {
                return Err(format!(
                    "副本 `{}` 合不进来（与项目当前状态冲突，冲突位置：{files}）。\n{stderr}\n项目未做任何修改，副本已保留。",
                    bundle.id
                ));
            }
            let previous: Vec<&str> = bundles[..index]
                .iter()
                .filter(|prev| prev.files.iter().any(|f| bundle.files.contains(f)))
                .map(|prev| prev.id.as_str())
                .collect();
            let partner = if previous.is_empty() {
                bundles[index - 1].id.as_str()
            } else {
                previous[0]
            };
            return Err(format!(
                "两份改动合不来：副本 `{partner}` 与副本 `{}` 冲突（冲突位置：{files}）。\n\
                 项目未做任何修改，两个副本都已保留。可以把冲突交给助手协调后再合。\n详情：{stderr}",
                bundle.id
            ));
        }
    }
    Ok((guard, subdir))
}

fn apply_bundle_checked(root: &Path, bundle: &DeltaBundle) -> Result<(), String> {
    for (rel, patch) in bundle.all_patches() {
        check_patch(&root.join(rel), patch)?;
    }
    apply_bundle(root, bundle)
}

fn sync_uncommitted_to_tree(git_root: &Path, temp_root: &Path) -> Result<(), String> {
    let diff = run_git(git_root, &["diff", "--binary", "--full-index", "HEAD"])
        .map_err(|e| e.to_string())?;
    if !diff.is_empty() {
        apply_patch(temp_root, &diff).map_err(|e| e.to_string())?;
    }
    let untracked = run_git(
        git_root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )
    .map_err(|e| e.to_string())?;
    for raw in untracked.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let rel = PathBuf::from(String::from_utf8_lossy(raw).into_owned());
        if rel.starts_with(".kiana/subagents") {
            continue;
        }
        let src = git_root.join(&rel);
        let Ok(meta) = std::fs::symlink_metadata(&src) else {
            continue;
        };
        if meta.is_dir() || meta.len() > MAX_UNTRACKED_COPY_BYTES {
            continue;
        }
        let dst = temp_root.join(&rel);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                if let Ok(target) = std::fs::read_link(&src) {
                    let _ = symlink(target, &dst);
                }
            }
        } else if meta.is_file() {
            std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// 在合并后的临时目录中依次执行检查命令；任一失败即返回「合并后没有通过」。
pub(crate) fn run_post_merge_checks(
    work_dir: &Path,
    commands: &[String],
    participating_ids: &[String],
    cancel: Option<&CancellationToken>,
) -> Result<(), String> {
    for command in commands {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err("已取消合并，项目未做任何修改，副本已保留。".to_string());
        }
        let (ok, detail) = run_shell_command(work_dir, command, cancel);
        if !ok {
            let joined = participating_ids.join("` 与 `");
            return Err(format!(
                "合并后没有通过：参与合并的改动（`{joined}`）合在一起后，检查命令 `{command}` 未通过。\n\
                 项目保持原样，所有副本已保留，可以先让助手修好再继续。\n检查输出：{detail}"
            ));
        }
    }
    Ok(())
}

pub(super) fn run_shell_command(
    work_dir: &Path,
    command: &str,
    cancel: Option<&CancellationToken>,
) -> (bool, String) {
    let log_path = std::env::temp_dir().join(format!("kiana-check-{}.log", uuid::Uuid::new_v4()));
    let Ok(log_file) = std::fs::File::create(&log_path) else {
        return (false, "无法创建检查日志临时文件".to_string());
    };
    let stderr_file = log_file.try_clone().ok();
    let mut shell = Command::new("sh");
    shell
        .arg("-c")
        .arg(command)
        .current_dir(work_dir)
        .stdout(Stdio::from(log_file))
        .stderr(stderr_file.map_or_else(Stdio::null, Stdio::from));
    // 自成一组，取消时才能连它启动的测试进程一起停掉。
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut shell, 0);
    let child = shell.spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            let _ = std::fs::remove_file(&log_path);
            return (false, format!("无法启动检查命令：{error}"));
        }
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = String::new();
                if let Ok(mut file) = std::fs::File::open(&log_path) {
                    let _ = file.read_to_string(&mut out);
                }
                let _ = std::fs::remove_file(&log_path);
                let body = tail_text(&out, 4000);
                return if status.success() {
                    (true, body)
                } else {
                    (false, format!("退出码 {:?}。{body}", status.code()))
                };
            }
            Ok(None) => {}
            Err(error) => {
                kiana_core::shell::kill_process_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                let _ = std::fs::remove_file(&log_path);
                return (false, format!("检查进程状态读取失败：{error}"));
            }
        }
        let cancelled = cancel.is_some_and(CancellationToken::is_cancelled);
        if start.elapsed() > CHECK_TIMEOUT || cancelled {
            kiana_core::shell::kill_process_tree(child.id());
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&log_path);
            let reason = if cancelled {
                "检查被取消"
            } else {
                "检查超时"
            };
            return (false, reason.to_string());
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

fn tail_text(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.len() <= max {
        return trimmed.to_string();
    }
    let mut start = trimmed.len() - max;
    while !trimmed.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &trimmed[start..])
}

fn describe_patch_files(patch: &[u8], stderr: &str) -> String {
    let mut files = BTreeSet::new();
    for line in stderr.lines() {
        if let Some(rest) = line.trim().strip_prefix("error: ") {
            if let Some(path) = rest.strip_prefix("patch failed: ") {
                if let Some(name) = path.rsplit_once(':').map(|(name, _)| name) {
                    files.insert(name.trim_start_matches("a/").to_string());
                }
            } else if let Some(name) = rest.split_once(':').map(|(name, _)| name)
                && !name.contains(' ')
            {
                files.insert(name.to_string());
            }
        }
    }
    if files.is_empty() {
        for line in String::from_utf8_lossy(patch).lines() {
            if let Some(rest) = line.strip_prefix("+++ b/") {
                if rest != "/dev/null" {
                    files.insert(rest.to_string());
                }
            } else if let Some(rest) = line.strip_prefix("diff --git a/")
                && let Some(name) = rest.split(" b/").next()
            {
                files.insert(name.to_string());
            }
        }
    }
    if files.is_empty() {
        "（未解析出具体文件，见下方详情）".to_string()
    } else {
        files.into_iter().collect::<Vec<_>>().join("、")
    }
}

/// 读取全部 ownership 状态目录中的保留副本（支持显式 `state_dir`）。
pub(crate) fn ownership_in(state_dir: &Path) -> Vec<WorkspaceOwnership> {
    if !state_dir.is_dir() {
        return Vec::new();
    }
    list_ownership_records(state_dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|o| o.retained && o.workspace_root.is_dir())
        .collect()
}
