//! 合回执行：冲突预检、临时 worktree 组合验证、合并后检查与原子写回。

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::super::{
    IsolationOptions, WorkspaceBaseline, WorkspaceOwnership, apply_patch, capture_delta,
    list_ownership_records, repository_root,
};
use super::store::{HandoffSidecar, check_commands_from_criteria, load_handoff_sidecar};

pub(crate) const CHECK_TIMEOUT: Duration = Duration::from_secs(180);
pub(crate) const MERGE_CANCELLED_MESSAGE: &str = "已取消合并，项目未做任何修改，副本已保留。";
const MAX_UNTRACKED_COPY_BYTES: u64 = 64 * 1024 * 1024;

/// 一条合并后检查：命令和它原本所在的仓库相对目录（相对 git 顶层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckCommand {
    pub(crate) dir: PathBuf,
    pub(crate) command: String,
}

/// 合并后检查在受权限和沙箱控制的执行路径里的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CheckOutcome {
    Passed,
    Failed(String),
    Cancelled,
    Blocked(String),
}

/// 交给会话执行器的一次合并后检查请求。
#[derive(Debug, Clone)]
pub(crate) struct MergeCheckRequest {
    /// 用户项目里的 git 顶层，权限规则和沙箱只读路径都以它为源根。
    pub(crate) source_root: PathBuf,
    /// 临时合并树的 git 顶层，检查只能在这个目录树里执行和写入。
    pub(crate) merged_root: PathBuf,
    /// 检查在临时合并树里的工作目录。
    pub(crate) cwd: PathBuf,
    pub(crate) command: String,
}

/// 取消时统一返回的提示，调用方据此保留副本且不写入项目。
pub(crate) fn ensure_not_cancelled(cancel: Option<&CancellationToken>) -> Result<(), String> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        Err(MERGE_CANCELLED_MESSAGE.to_string())
    } else {
        Ok(())
    }
}

/// 单个副本捕获出的补丁集合。
pub(crate) struct DeltaBundle {
    pub id: String,
    pub root_patch: Vec<u8>,
    pub nested: Vec<(PathBuf, Vec<u8>)>,
    pub files: Vec<String>,
    pub check_commands: Vec<CheckCommand>,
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

    fn combined_patches(&self) -> Vec<u8> {
        let mut combined = Vec::new();
        for (_, patch) in self.all_patches() {
            combined.extend_from_slice(patch);
        }
        combined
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

/// 源工作目录相对 git 顶层的路径；无法相对化时退回顶层。
pub(crate) fn origin_subdir(git_root: &Path, original_root: &Path) -> PathBuf {
    let git_root = std::fs::canonicalize(git_root).unwrap_or_else(|_| git_root.to_path_buf());
    let original_root =
        std::fs::canonicalize(original_root).unwrap_or_else(|_| original_root.to_path_buf());
    original_root
        .strip_prefix(&git_root)
        .map(Path::to_path_buf)
        .unwrap_or_default()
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
    let check_dir = target_git_root(ownership)
        .map(|git_root| origin_subdir(&git_root, &ownership.original_root))
        .unwrap_or_default();
    let check_commands = sidecar
        .as_ref()
        .map(|s| check_commands_from_criteria(&s.acceptance_criteria))
        .unwrap_or_default()
        .into_iter()
        .map(|command| CheckCommand {
            dir: check_dir.clone(),
            command,
        })
        .collect();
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
#[expect(
    clippy::disallowed_methods,
    reason = "临时 patch 文件交给 git apply --check 读取；git 子进程保留现有参数与错误语义"
)]
fn check_patch(repo: &Path, patch: &[u8]) -> Result<(), String> {
    if patch.is_empty() {
        return Ok(());
    }
    let file = std::env::temp_dir().join(format!("kiana-check-{}.patch", uuid::Uuid::new_v4()));
    std::fs::write(&file, patch).map_err(|e| e.to_string())?;
    let output = Command::new("git")
        .arg("-C")
        .arg(super::super::git_path(repo))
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

pub(crate) fn apply_all_to_target(
    git_root: &Path,
    bundles: &[DeltaBundle],
    cancel: Option<&CancellationToken>,
) -> Result<(), String> {
    // 先全部 check 再一次 apply；apply_bundle 内 git apply 本身原子。
    ensure_not_cancelled(cancel)?;
    precheck_target(git_root, bundles)?;
    // 一旦开始写项目就不再中途取消，避免留下半合入状态。
    ensure_not_cancelled(cancel)?;
    for bundle in bundles {
        apply_bundle(git_root, bundle)?;
    }
    Ok(())
}

/// 用户仓库当前状态指纹（HEAD + porcelain + 未提交 diff），用于合并验证期间检测外部改动。
#[expect(
    clippy::disallowed_methods,
    reason = "git 子进程需保留参数与输出解析语义"
)]
pub(crate) fn workspace_fingerprint(git_root: &Path) -> String {
    let mut acc = Vec::new();
    for args in [
        &["rev-parse", "HEAD"][..],
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"][..],
        &["diff", "--binary", "HEAD"][..],
    ] {
        let out = Command::new("git")
            .arg("-C")
            .arg(super::super::git_path(git_root))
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

mod ignored;
mod nested;

pub(crate) use ignored::ensure_no_unrepresented_deliverables;
pub(crate) use nested::{TempWorktree, prepare_merged_tree};

pub(crate) fn resolve_check_dir(merged_root: &Path, dir: &Path) -> Result<PathBuf, String> {
    let mut cleaned = PathBuf::new();
    for component in dir.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => cleaned.push(part),
            _ => {
                return Err(format!(
                    "合并后检查的工作目录无效：{}\n项目未做任何修改，副本已保留。",
                    dir.display()
                ));
            }
        }
    }
    let candidate = merged_root.join(&cleaned);
    let canonical = std::fs::canonicalize(&candidate).map_err(|error| {
        format!(
            "合并后检查的工作目录 {} 不存在或无法访问：{error}\n项目未做任何修改，副本已保留。",
            candidate.display()
        )
    })?;
    if !canonical.starts_with(merged_root) || !canonical.is_dir() {
        return Err(format!(
            "合并后检查的工作目录 {} 不在临时合并目录内或不是目录；项目未做任何修改，副本已保留。",
            candidate.display()
        ));
    }
    Ok(canonical)
}

/// 在临时合并树里按每条检查原来的目录依次执行检查。
///
/// 检查由调用方传入的异步执行器运行（生产路径是会话的权限/审批/沙箱入口）。
pub(crate) async fn run_post_merge_checks_async<F, Fut>(
    original_git_root: &Path,
    merged_root: &Path,
    checks: &[CheckCommand],
    participating_ids: &[String],
    cancel: Option<&CancellationToken>,
    mut run_check: F,
) -> Result<(), String>
where
    F: FnMut(MergeCheckRequest, Option<CancellationToken>) -> Fut,
    Fut: std::future::Future<Output = CheckOutcome>,
{
    ensure_not_cancelled(cancel)?;
    let merged_root = std::fs::canonicalize(merged_root).map_err(|error| {
        format!("无法访问临时合并目录：{error}\n项目未做任何修改，副本已保留。")
    })?;
    let original_git_root = std::fs::canonicalize(original_git_root)
        .unwrap_or_else(|_| original_git_root.to_path_buf());
    for check in checks {
        ensure_not_cancelled(cancel)?;
        let cwd = resolve_check_dir(&merged_root, &check.dir)?;
        let request = MergeCheckRequest {
            source_root: original_git_root.clone(),
            merged_root: merged_root.clone(),
            cwd,
            command: check.command.clone(),
        };
        let outcome = run_check(request, cancel.cloned()).await;
        ensure_not_cancelled(cancel)?;
        match outcome {
            CheckOutcome::Passed => {}
            CheckOutcome::Cancelled => return Err(MERGE_CANCELLED_MESSAGE.to_string()),
            CheckOutcome::Blocked(reason) => {
                return Err(format!(
                    "合并后检查没有执行：{reason}\n项目未做任何修改，副本已保留。"
                ));
            }
            CheckOutcome::Failed(detail) => {
                let joined = participating_ids.join("` 与 `");
                return Err(format!(
                    "合并后没有通过：参与合并的改动（`{joined}`）合在一起后，检查命令 `{}` 未通过。\n\
                     项目保持原样，所有副本已保留，可以先让助手修好再继续。\n检查输出：{detail}",
                    check.command
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn tail_text(text: &str, max: usize) -> String {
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
