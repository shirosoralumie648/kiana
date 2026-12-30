//! 找出补丁无法表示、但副本里确实有变化的忽略文件。

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::nested::{has_git_component, validate_relative_git_path};
use super::{DeltaBundle, copy_repo_root};
use crate::subagent::isolation::repository::run_git;
use crate::subagent::isolation::{IsolationBackend, WorkspaceOwnership};

fn list_ignored_entries(repo: &Path) -> Result<Vec<PathBuf>, String> {
    let output = run_git(
        repo,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
            "-z",
        ],
    )
    .map_err(|error| error.to_string())?;
    let mut entries = Vec::new();
    for raw in output.split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let text = std::str::from_utf8(raw)
            .map_err(|_| "忽略文件路径不是 UTF-8，无法确认是否会被补丁带走。".to_string())?;
        let trimmed = text.strip_suffix('/').unwrap_or(text);
        entries.push(validate_relative_git_path(Path::new(trimmed))?);
    }
    Ok(entries)
}

fn ignored_scan_excluded(root: &Path, state_dir: &Path) -> Vec<PathBuf> {
    let mut excluded = vec![PathBuf::from(".kiana").join("subagents")];
    if let (Ok(root), Ok(state_dir)) = (
        std::fs::canonicalize(root),
        std::fs::canonicalize(state_dir),
    ) && let Ok(rel) = state_dir.strip_prefix(&root)
        && !rel.as_os_str().is_empty()
        && !excluded.iter().any(|existing| existing == rel)
    {
        excluded.push(rel.to_path_buf());
    }
    excluded
}

fn ignored_scan_skip(rel: &Path, nested: &[PathBuf], excluded: &[PathBuf]) -> bool {
    has_git_component(rel)
        || nested
            .iter()
            .any(|nested_rel| rel == nested_rel.as_path() || rel.starts_with(nested_rel))
        || excluded
            .iter()
            .any(|excluded_rel| rel == excluded_rel.as_path() || rel.starts_with(excluded_rel))
}

fn collect_ignored_files(
    repo: &Path,
    rel: &Path,
    nested: &[PathBuf],
    excluded: &[PathBuf],
    out: &mut Vec<PathBuf>,
) -> Result<(), String> {
    if ignored_scan_skip(rel, nested, excluded) {
        return Ok(());
    }
    let path = repo.join(rel);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("无法读取忽略路径 {}：{error}", rel.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        out.push(rel.to_path_buf());
        return Ok(());
    }
    let entries = std::fs::read_dir(&path)
        .map_err(|error| format!("无法读取忽略目录 {}：{error}", rel.display()))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("无法读取忽略目录 {}：{error}", rel.display()))?;
        names.push(entry.file_name());
    }
    names.sort();
    for name in names {
        if name.to_str() == Some(".git") {
            continue;
        }
        let child = rel.join(&name);
        collect_ignored_files(repo, &child, nested, excluded, out)?;
    }
    Ok(())
}

fn collect_ignored_side_files(
    list_root: &Path,
    nested: &[PathBuf],
    excluded: &[PathBuf],
) -> Result<Vec<PathBuf>, String> {
    let entries = list_ignored_entries(list_root)?;
    let mut files = Vec::new();
    for rel in entries {
        collect_ignored_files(list_root, &rel, nested, excluded, &mut files)?;
    }
    files.sort();
    files.dedup();
    Ok(files)
}

fn read_full(file: &mut std::fs::File, buf: &mut [u8]) -> Result<usize, String> {
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(read) => total += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(total)
}

fn ignored_path_differs(copy_path: &Path, original_path: &Path) -> Result<bool, String> {
    let read_meta = |path: &Path| match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法读取 {}：{error}", path.display())),
    };
    let (copy_meta, original_meta) = match (read_meta(copy_path)?, read_meta(original_path)?) {
        (None, None) => return Ok(false),
        (Some(copy_meta), Some(original_meta)) => (copy_meta, original_meta),
        _ => return Ok(true),
    };
    let copy_symlink = copy_meta.file_type().is_symlink();
    let original_symlink = original_meta.file_type().is_symlink();
    if copy_symlink || original_symlink {
        if !(copy_symlink && original_symlink) {
            return Ok(true);
        }
        let copy_target = std::fs::read_link(copy_path).map_err(|error| error.to_string())?;
        let original_target =
            std::fs::read_link(original_path).map_err(|error| error.to_string())?;
        return Ok(copy_target != original_target);
    }
    if copy_meta.is_dir() && original_meta.is_dir() {
        return Ok(false);
    }
    if !copy_meta.is_file() || !original_meta.is_file() {
        return Ok(true);
    }
    if copy_meta.len() != original_meta.len() {
        return Ok(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (copy_meta.mode() & 0o7777) != (original_meta.mode() & 0o7777) {
            return Ok(true);
        }
    }
    let mut copy_file = std::fs::File::open(copy_path).map_err(|error| error.to_string())?;
    let mut original_file =
        std::fs::File::open(original_path).map_err(|error| error.to_string())?;
    let mut copy_buf = [0u8; 64 * 1024];
    let mut original_buf = [0u8; 64 * 1024];
    loop {
        let copy_read = read_full(&mut copy_file, &mut copy_buf)?;
        let original_read = read_full(&mut original_file, &mut original_buf)?;
        if copy_read != original_read {
            return Ok(true);
        }
        if copy_read == 0 {
            return Ok(false);
        }
        if copy_buf[..copy_read] != original_buf[..original_read] {
            return Ok(true);
        }
    }
}

fn display_relative(prefix: &Path, rel: &Path) -> String {
    if prefix.as_os_str().is_empty() {
        rel.display().to_string()
    } else {
        format!("{}/{}", prefix.display(), rel.display())
    }
}

#[allow(clippy::too_many_arguments)]
fn scan_ignored_side(
    target: &WorkspaceOwnership,
    list_root: &Path,
    copy_root: &Path,
    original_root: &Path,
    nested: &[PathBuf],
    excluded: &[PathBuf],
    prefix: &Path,
    found: &mut BTreeSet<String>,
) -> Result<(), String> {
    let files = collect_ignored_side_files(list_root, nested, excluded).map_err(|error| {
        format!(
            "无法检查副本 `{}` 的忽略文件：{error}\n项目未做任何修改，副本已保留。",
            target.id
        )
    })?;
    for rel in files {
        if ignored_scan_skip(&rel, nested, excluded) {
            continue;
        }
        let copy_path = copy_root.join(&rel);
        let original_path = original_root.join(&rel);
        let differs = ignored_path_differs(&copy_path, &original_path).map_err(|error| {
            format!(
                "无法比较副本 `{}` 的忽略文件 {}：{error}\n项目未做任何修改，副本已保留。",
                target.id,
                rel.display()
            )
        })?;
        if differs {
            found.insert(format!(
                "`{}` 的 `{}`",
                target.id,
                display_relative(prefix, &rel)
            ));
        }
    }
    Ok(())
}

/// 找出补丁无法表示、但副本里确实有变化的忽略文件（新增、修改、删除）。
fn unrepresented_deliverables(
    targets: &[WorkspaceOwnership],
    bundles: &[DeltaBundle],
    git_root: &Path,
) -> Result<BTreeSet<String>, String> {
    let git_root = std::fs::canonicalize(git_root).unwrap_or_else(|_| git_root.to_path_buf());
    let mut found = BTreeSet::new();
    for (target, bundle) in targets.iter().zip(bundles) {
        let copy_root = std::fs::canonicalize(copy_repo_root(target)).map_err(|error| {
            format!(
                "无法读取副本 `{}` 目录：{error}\n项目未做任何修改，副本已保留。",
                target.id
            )
        })?;
        // worktree 的副本根对应原仓库顶层；cow-clone 复制的是 original_root 那棵树。
        let original_compare_root = if target.worktree_path.is_some() {
            git_root.clone()
        } else {
            std::fs::canonicalize(&target.original_root)
                .unwrap_or_else(|_| target.original_root.clone())
        };
        let nested_rels: Vec<PathBuf> = bundle.nested.iter().map(|(rel, _)| rel.clone()).collect();
        let cow_clone = matches!(
            target.backend,
            IsolationBackend::Reflink | IsolationBackend::Overlayfs
        );
        let copy_excluded = ignored_scan_excluded(&copy_root, &target.state_dir);
        scan_ignored_side(
            target,
            &copy_root,
            &copy_root,
            &original_compare_root,
            &nested_rels,
            &copy_excluded,
            Path::new(""),
            &mut found,
        )?;
        if cow_clone {
            let original_excluded =
                ignored_scan_excluded(&original_compare_root, &target.state_dir);
            scan_ignored_side(
                target,
                &original_compare_root,
                &copy_root,
                &original_compare_root,
                &nested_rels,
                &original_excluded,
                Path::new(""),
                &mut found,
            )?;
        }
        for rel in &nested_rels {
            let nested_copy = copy_root.join(rel);
            let nested_original = original_compare_root.join(rel);
            let nested_copy_excluded = ignored_scan_excluded(&nested_copy, &target.state_dir);
            scan_ignored_side(
                target,
                &nested_copy,
                &nested_copy,
                &nested_original,
                &[],
                &nested_copy_excluded,
                rel,
                &mut found,
            )?;
            if cow_clone {
                let nested_original_excluded =
                    ignored_scan_excluded(&nested_original, &target.state_dir);
                scan_ignored_side(
                    target,
                    &nested_original,
                    &nested_copy,
                    &nested_original,
                    &[],
                    &nested_original_excluded,
                    rel,
                    &mut found,
                )?;
            }
        }
    }
    Ok(found)
}

pub(crate) fn ensure_no_unrepresented_deliverables(
    targets: &[WorkspaceOwnership],
    bundles: &[DeltaBundle],
    git_root: &Path,
) -> Result<(), String> {
    let found = unrepresented_deliverables(targets, bundles, git_root)?;
    if found.is_empty() {
        return Ok(());
    }
    let total = found.len();
    let listed: Vec<String> = found.iter().take(8).cloned().collect();
    let more = if total > listed.len() {
        format!(" 等共 {total} 个")
    } else {
        String::new()
    };
    Err(format!(
        "这些改动位于 .gitignore 忽略的路径，补丁合不进去：{}{more}。\n\
         为免丢文件，项目未做任何修改，副本已保留。请把这些文件移到未被忽略的位置，或先运行 `/tasks discard <编号>` 明确丢弃。",
        listed.join("、")
    ))
}
