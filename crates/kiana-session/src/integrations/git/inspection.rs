//! Permission scope shared by the parent session and its Git reviewers.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use kiana_policy::{
    PermissionDecision, PermissionEngine, PermissionRequest, resolve_literal_relative_path,
};

/// Prove the checkout layout for legacy reviewer access using only metadata inside the
/// authorized directory. Do not follow .git pointers or look for a parent repository.
pub(crate) fn primary_git_dir(cwd: &Path, workspace: &Path) -> Option<PathBuf> {
    let workspace = workspace.canonicalize().ok()?;
    let cwd = cwd.canonicalize().ok()?;
    if !cwd.starts_with(&workspace) {
        return None;
    }
    let git_dir = cwd.join(".git");
    if !fs::symlink_metadata(&git_dir).ok()?.is_dir()
        || !fs::symlink_metadata(git_dir.join("HEAD")).ok()?.is_file()
        || !fs::symlink_metadata(git_dir.join("refs")).ok()?.is_dir()
        || !missing_entry(&git_dir.join("commondir"))
        || !regular_file_or_missing(&git_dir.join("config"))
        || !has_local_objects(&git_dir)
    {
        return None;
    }
    Some(git_dir)
}

fn has_local_objects(git_dir: &Path) -> bool {
    let objects = git_dir.join("objects");
    if !fs::symlink_metadata(&objects).is_ok_and(|metadata| metadata.is_dir()) {
        return false;
    }
    let info = objects.join("info");
    match fs::symlink_metadata(&info) {
        Ok(metadata) if metadata.is_dir() => missing_entry(&info.join("alternates")),
        Err(error) if error.kind() == ErrorKind::NotFound => true,
        _ => false,
    }
}

fn regular_file_or_missing(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) => metadata.is_file(),
        Err(error) => error.kind() == ErrorKind::NotFound,
    }
}

fn missing_entry(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

/// An allowed call with an unknown administrative directory cannot be checked
/// against all relevant path restrictions. Fail closed rather than infer a scope.
pub(crate) fn require_known_git_scope(
    request: &PermissionRequest,
    known: bool,
    decision: PermissionDecision,
) -> PermissionDecision {
    if !known && decision.is_allow() {
        PermissionDecision::Deny {
            reason: format!(
                "Permission denied: the Git administration scope for '{}' could not be verified.",
                request.tool_name
            ),
        }
    } else {
        decision
    }
}

/// Only the documented literal diff filter narrows output. Include the administrative
/// directory when known, since all Git queries also consult repository metadata.
pub(crate) fn git_inspection_restriction(
    engine: &PermissionEngine,
    request: &PermissionRequest,
    workspace: &Path,
    git_dir: Option<PathBuf>,
) -> Option<PermissionDecision> {
    let path = match request
        .args
        .get("path")
        .filter(|_| request.tool_name == "git_diff")
    {
        None => request.cwd.clone(),
        Some(value) => match value
            .as_str()
            .and_then(|raw| resolve_literal_relative_path(&request.cwd, raw))
        {
            Some(path) => path,
            None => {
                return Some(PermissionDecision::Deny {
                    reason: format!(
                        "Permission denied: git inspection path filter for '{}' must be a literal relative path inside the working directory.",
                        request.tool_name
                    ),
                });
            }
        },
    };
    let mut scope = vec![path];
    scope.extend(git_dir);
    engine.path_scope_restriction(request, workspace, &scope)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_fixture(path: &Path, content: &[u8]) {
        kiana_core::atomic_file::write_atomic(
            path,
            content,
            kiana_core::atomic_file::AtomicWriteMode::Private,
        )
        .unwrap();
    }

    #[test]
    fn only_the_current_primary_checkout_can_use_reviewer_access() {
        let temp = tempfile::tempdir().unwrap();
        let checkout = temp.path().canonicalize().unwrap().join("checkout");
        let subdir = checkout.join("subdir");
        let git_dir = checkout.join(".git");
        let object_info = git_dir.join("objects/info");
        fs::create_dir_all(&subdir).unwrap();
        fs::create_dir_all(&object_info).unwrap();
        write_fixture(&git_dir.join("HEAD"), b"ref: refs/heads/main\n");
        assert_eq!(primary_git_dir(&checkout, &checkout), None);
        fs::create_dir(git_dir.join("refs")).unwrap();
        assert_eq!(primary_git_dir(&checkout, &checkout), Some(git_dir));
        assert_eq!(primary_git_dir(&subdir, &subdir), None);
        assert_eq!(primary_git_dir(&checkout, &subdir), None);

        write_fixture(&object_info.join("alternates"), b"../other\n");
        assert_eq!(primary_git_dir(&checkout, &checkout), None);

        let linked = temp.path().join("linked");
        fs::create_dir(&linked).unwrap();
        write_fixture(
            &linked.join(".git"),
            b"gitdir: ../checkout/.git/worktrees/linked\n",
        );
        assert_eq!(primary_git_dir(&linked, &linked), None);
    }
}
