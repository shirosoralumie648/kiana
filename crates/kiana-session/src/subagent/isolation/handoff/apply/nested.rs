//! 临时合并树：重建用户未提交内容、嵌套仓库快照并验证补丁。

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use super::{DeltaBundle, MAX_UNTRACKED_COPY_BYTES, describe_patch_files, origin_subdir};
use crate::subagent::isolation::apply_patch;
#[cfg(unix)]
use crate::subagent::isolation::apply_patch_modes;
use crate::subagent::isolation::repository::{git_path, run_git};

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
    let subdir = origin_subdir(git_root, original_root);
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
    reconstruct_nested_repos(git_root, &guard.path, bundles)?;
    for (index, bundle) in bundles.iter().enumerate() {
        if let Err(stderr) = apply_bundle_checked(&guard.path, bundle) {
            let combined = bundle.combined_patches();
            let files = describe_patch_files(&combined, &stderr);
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

fn temp_patch_directory(rel: &Path) -> Result<std::ffi::OsString, String> {
    let rel = validate_relative_git_path(rel)?;
    let mut directory = std::ffi::OsString::new();
    for component in rel.components() {
        let Component::Normal(part) = component else {
            return Err(format!("路径无效：{}", rel.display()));
        };
        if !directory.is_empty() {
            directory.push("/");
        }
        directory.push(part);
    }
    Ok(directory)
}

/// 在临时合并树里预检或应用一条补丁。
///
/// 临时树里的嵌套目录没有自己的 `.git`；直接在嵌套目录里跑 `git apply` 会向上找到
/// 外层临时仓库，把目录外的路径静默跳过并返回成功。因此嵌套补丁必须从临时树根用
/// `--directory` 指到对应子目录；mode 仍由 `apply_patch_modes` 复核。
#[expect(
    clippy::disallowed_methods,
    reason = "临时 patch 文件交给 git apply --directory 读取；git 子进程保留现有参数与错误语义"
)]
fn run_temp_patch(
    temp_root: &Path,
    rel: &Path,
    patch: &[u8],
    check_only: bool,
) -> Result<(), String> {
    let directory = if rel.as_os_str().is_empty() {
        None
    } else {
        Some(temp_patch_directory(rel)?)
    };
    if patch.is_empty() {
        return Ok(());
    }
    let file =
        std::env::temp_dir().join(format!("kiana-merge-patch-{}.patch", uuid::Uuid::new_v4()));
    std::fs::write(&file, patch).map_err(|e| e.to_string())?;
    let mut command = Command::new("git");
    command.arg("-C").arg(git_path(temp_root)).arg("apply");
    if check_only {
        command.arg("--check");
    }
    command.args(["--binary", "--whitespace=nowarn"]);
    if let Some(directory) = directory {
        let mut arg = std::ffi::OsString::from("--directory=");
        arg.push(directory);
        command.arg(arg);
    }
    let output = command.arg(&file).output();
    let _ = std::fs::remove_file(&file);
    let output = output.map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    #[cfg(unix)]
    if !check_only {
        let mode_root = if rel.as_os_str().is_empty() {
            temp_root.to_path_buf()
        } else {
            temp_root.join(rel)
        };
        apply_patch_modes(&mode_root, patch).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn apply_bundle_checked(temp_root: &Path, bundle: &DeltaBundle) -> Result<(), String> {
    let patches = bundle.all_patches();
    for (rel, patch) in &patches {
        run_temp_patch(temp_root, rel, patch, true)?;
    }
    for (rel, patch) in &patches {
        run_temp_patch(temp_root, rel, patch, false)?;
    }
    Ok(())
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

/// 在临时合并树里重建各参与嵌套仓库当前工作区快照，再让嵌套补丁在真实上下文里预检和应用。
fn reconstruct_nested_repos(
    git_root: &Path,
    temp_root: &Path,
    bundles: &[DeltaBundle],
) -> Result<(), String> {
    let mut rels = BTreeSet::new();
    for bundle in bundles {
        for (rel, _) in &bundle.nested {
            let rel = validate_relative_git_path(rel)
                .map_err(|error| format!("{error}\n项目未做任何修改，副本已保留。"))?;
            if has_git_component(&rel) {
                return Err(format!(
                    "嵌套仓库路径无效：{}\n项目未做任何修改，副本已保留。",
                    rel.display()
                ));
            }
            rels.insert(rel);
        }
    }
    for rel in rels {
        ensure_no_symlink_components(temp_root, &rel)
            .map_err(|error| format!("{error}\n项目未做任何修改，副本已保留。"))?;
        reconstruct_nested_repo(&git_root.join(&rel), &temp_root.join(&rel))?;
    }
    Ok(())
}

fn reconstruct_nested_repo(src: &Path, dst: &Path) -> Result<(), String> {
    let wrap = |error: String| {
        format!(
            "无法在临时合并副本中重建嵌套仓库 {}：{error}\n项目未做任何修改，副本已保留。",
            dst.display()
        )
    };
    let src_meta = std::fs::symlink_metadata(src).map_err(|error| wrap(error.to_string()))?;
    if src_meta.file_type().is_symlink() || !src_meta.is_dir() {
        return Err(wrap("源路径不是目录".to_string()));
    }
    let tracked =
        run_git(src, &["ls-files", "--cached", "-z"]).map_err(|error| wrap(error.to_string()))?;
    let untracked = run_git(src, &["ls-files", "--others", "--exclude-standard", "-z"])
        .map_err(|error| wrap(error.to_string()))?;
    if let Ok(meta) = std::fs::symlink_metadata(dst) {
        if meta.is_dir() && !meta.file_type().is_symlink() {
            std::fs::remove_dir_all(dst).map_err(|error| wrap(error.to_string()))?;
        } else {
            std::fs::remove_file(dst).map_err(|error| wrap(error.to_string()))?;
        }
    }
    std::fs::create_dir_all(dst).map_err(|error| wrap(error.to_string()))?;

    let mut tracked_rels = Vec::new();
    for raw in tracked.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let text = std::str::from_utf8(raw).map_err(|_| wrap("路径不是 UTF-8".to_string()))?;
        tracked_rels.push(validate_relative_git_path(Path::new(text)).map_err(wrap)?);
    }
    let mut untracked_rels = Vec::new();
    for raw in untracked.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let text = std::str::from_utf8(raw).map_err(|_| wrap("路径不是 UTF-8".to_string()))?;
        untracked_rels.push(validate_relative_git_path(Path::new(text)).map_err(wrap)?);
    }
    for rel in tracked_rels {
        copy_nested_entry(src, dst, &rel, true).map_err(wrap)?;
    }
    for rel in untracked_rels {
        if rel.starts_with(".kiana/subagents") {
            continue;
        }
        copy_nested_entry(src, dst, &rel, false).map_err(wrap)?;
    }
    Ok(())
}

fn copy_nested_entry(src: &Path, dst: &Path, rel: &Path, tracked: bool) -> Result<(), String> {
    let source = src.join(rel);
    let meta = match std::fs::symlink_metadata(&source) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if meta.is_dir() && !meta.file_type().is_symlink() {
        return Ok(());
    }
    if !tracked && meta.is_file() && meta.len() > MAX_UNTRACKED_COPY_BYTES {
        return Ok(());
    }
    let parent_rel = rel.parent().unwrap_or_else(|| Path::new(""));
    ensure_no_symlink_components(dst, parent_rel)?;
    let target = dst.join(rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    if let Ok(existing) = std::fs::symlink_metadata(&target) {
        if existing.is_dir() && !existing.file_type().is_symlink() {
            std::fs::remove_dir_all(&target).map_err(|error| error.to_string())?;
        } else {
            std::fs::remove_file(&target).map_err(|error| error.to_string())?;
        }
    }
    if meta.file_type().is_symlink() {
        #[cfg(unix)]
        {
            let link = std::fs::read_link(&source).map_err(|error| error.to_string())?;
            std::os::unix::fs::symlink(link, &target).map_err(|error| error.to_string())?;
        }
        #[cfg(not(unix))]
        {
            return Err("当前平台不支持复制符号链接".to_string());
        }
    } else if meta.is_file() {
        std::fs::copy(&source, &target).map_err(|error| error.to_string())?;
        let _ = std::fs::set_permissions(&target, meta.permissions());
    } else {
        return Err(format!("不支持的嵌套仓库文件类型：{}", rel.display()));
    }
    Ok(())
}

pub(super) fn has_git_component(path: &Path) -> bool {
    path.components().any(|component| {
        matches!(component, Component::Normal(part) if part == std::ffi::OsStr::new(".git"))
    })
}

fn ensure_no_symlink_components(root: &Path, rel: &Path) -> Result<(), String> {
    let mut cursor = root.to_path_buf();
    for component in rel.components() {
        let Component::Normal(part) = component else {
            return Err(format!("临时合并目录中的路径无效：{}", rel.display()));
        };
        cursor.push(part);
        match std::fs::symlink_metadata(&cursor) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(format!(
                    "临时合并目录中的 {} 是符号链接，无法安全重建目录",
                    cursor.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => {
                return Err(format!(
                    "无法检查临时合并目录 {}：{error}",
                    cursor.display()
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn validate_relative_git_path(path: &Path) -> Result<PathBuf, String> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return Err(format!("路径无效：{}", path.display())),
        }
    }
    if out.as_os_str().is_empty() {
        return Err("路径为空。".to_string());
    }
    Ok(out)
}
