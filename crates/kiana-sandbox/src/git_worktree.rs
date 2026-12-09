use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::SandboxPolicy;

#[derive(Default)]
pub(crate) struct GitWorktreeAccess {
    pub(crate) writable: BTreeSet<PathBuf>,
    pub(crate) read_only: BTreeSet<PathBuf>,
    pub(crate) relaxed: BTreeSet<PathBuf>,
}

/// Permit the usual lock-and-rename operations in the administrative directory
/// of an existing repository. Unknown and incomplete layouts keep the original
/// full `.git` protection. A linked worktree must have a matching backlink in
/// the common repository before it can add writable paths outside the workspace.
pub(crate) fn access(policy: &SandboxPolicy, cwd: &Path) -> GitWorktreeAccess {
    let mut access = GitWorktreeAccess::default();
    if !policy.git_worktree_writes() {
        return access;
    }
    for root in policy.writable_roots() {
        let root = if root.is_absolute() {
            root.clone()
        } else {
            cwd.join(root)
        };
        let git = root.join(".git");
        let Ok(canonical_root) = root.canonicalize() else {
            continue;
        };
        let canonical_git = canonical_root.join(".git");
        if standard_repository(&canonical_git) && policy.read_only_subpaths().contains(&git) {
            access.relaxed.insert(git);
            access.writable.insert(canonical_git.clone());
            protect_common_directory(&mut access, &canonical_git);
        } else if let Some((admin, common)) = linked_directory(&canonical_git) {
            access.read_only.insert(canonical_git);
            access.writable.insert(admin.clone());
            protect_admin_directory(&mut access, &admin);
            for directory in ["objects", "refs", "logs"] {
                let directory = common.join(directory);
                if is_directory(&directory) {
                    access.writable.insert(directory);
                }
            }
            protect_common_directory(&mut access, &common);
        }
    }
    access
}

fn protect_common_directory(access: &mut GitWorktreeAccess, directory: &Path) {
    protect_admin_directory(access, directory);
    access
        .read_only
        .extend(["hooks", "objects/info", "modules"].map(|name| directory.join(name)));
    let Ok(worktrees) = fs::read_dir(directory.join("worktrees")) else {
        return;
    };
    for worktree in worktrees.flatten() {
        if worktree.file_type().is_ok_and(|kind| kind.is_dir()) {
            protect_admin_directory(access, &worktree.path());
        }
    }
}

fn protect_admin_directory(access: &mut GitWorktreeAccess, directory: &Path) {
    access.read_only.extend(
        ["config", "config.worktree", "commondir", "gitdir"].map(|name| directory.join(name)),
    );
}

fn standard_repository(directory: &Path) -> bool {
    is_directory(directory)
        && ["hooks", "objects", "refs"]
            .iter()
            .all(|name| is_directory(&directory.join(name)))
        && ["HEAD", "config"]
            .iter()
            .all(|name| is_regular_file(&directory.join(name)))
        && !ambiguous_admin_files(directory)
}

fn linked_directory(marker: &Path) -> Option<(PathBuf, PathBuf)> {
    let pointer = small_file(marker)?;
    let pointer = pointer.strip_prefix("gitdir: ")?;
    let admin = relative_to(marker.parent()?, pointer)?;
    let worktrees = admin.parent()?;
    let common = worktrees.parent()?.to_path_buf();
    if worktrees.file_name()? != "worktrees"
        || common.file_name()? != ".git"
        || !standard_repository(&common)
        || !is_directory(&admin)
        || !is_regular_file(&admin.join("HEAD"))
        || ambiguous_admin_files(&admin)
        || relative_to(&admin, &small_file(&admin.join("commondir"))?)? != common
        || relative_to(&admin, &small_file(&admin.join("gitdir"))?)? != marker
    {
        return None;
    }
    Some((admin, common))
}

fn ambiguous_admin_files(directory: &Path) -> bool {
    [
        "config.worktree",
        "commondir",
        "gitdir",
        "objects/info",
        "modules",
        "worktrees",
    ]
    .iter()
    .any(|name| {
        fs::symlink_metadata(directory.join(name))
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
    })
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn is_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

fn small_file(path: &Path) -> Option<String> {
    if !is_regular_file(path) {
        return None;
    }
    // Git metadata contains a single path. Bound the work on an untrusted marker.
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(4097)
        .read_to_string(&mut text)
        .ok()?;
    let line = text.strip_suffix('\n').unwrap_or(&text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    (text.len() <= 4096 && !line.is_empty() && !line.contains(['\n', '\r', '\0']))
        .then(|| line.to_owned())
}

fn relative_to(directory: &Path, path: &str) -> Option<PathBuf> {
    directory.join(path).canonicalize().ok()
}

#[cfg(test)]
pub(crate) mod tests;
