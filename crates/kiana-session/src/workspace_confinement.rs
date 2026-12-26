//! 为工作区保存根目录身份，并用它判断路径和命令是否仍属于当前允许的空间。

use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};

use kiana_core::workspace_path::strip_root;
use kiana_policy::PermissionRequest;

pub(crate) const SPACE_PATH_DENIAL: &str = "Permission denied: path leaves the authorized Space";
pub(crate) const SPACE_COMMAND_DENIAL: &str = "Permission denied: the Host cannot verify that this command stays within the authorized Space. No approval was requested.";

tokio::task_local! {
    /// 合并后检查在临时 worktree 里执行时，临时把工具边界重映射到检查所在目录。
    static TOOL_ROOT_OVERRIDE: PathBuf;
    /// 合并后检查的工作区根，用于安全地板等不经过 Space 限制的路径判断。
    static WORKSPACE_ROOT_OVERRIDE: PathBuf;
}

pub(crate) async fn with_tool_root_override<F>(root: PathBuf, future: F) -> F::Output
where
    F: std::future::Future,
{
    TOOL_ROOT_OVERRIDE.scope(root, future).await
}

pub(crate) fn current_tool_root_override() -> Option<PathBuf> {
    TOOL_ROOT_OVERRIDE.try_with(Clone::clone).ok()
}

pub(crate) async fn with_workspace_root_override<F>(root: PathBuf, future: F) -> F::Output
where
    F: std::future::Future,
{
    WORKSPACE_ROOT_OVERRIDE.scope(root, future).await
}

pub(crate) fn current_workspace_root_override() -> Option<PathBuf> {
    WORKSPACE_ROOT_OVERRIDE.try_with(Clone::clone).ok()
}

#[derive(Clone)]
pub(crate) struct WorkspaceConfinement {
    root: PathBuf,
    identity: Option<RootIdentity>,
}

// Holding the Unix directory open prevents reuse of its inode after replacement.
#[cfg(unix)]
type RootIdentity = std::sync::Arc<std::fs::File>;
#[cfg(not(unix))]
type RootIdentity = std::time::SystemTime;

// Recheck the root itself before considering any path below it. On Windows
// an ordinary Host cwd and its canonical form have distinct path prefixes.
fn verified_root(root: &Path) -> Option<PathBuf> {
    let canonical = root.canonicalize().ok()?;
    strip_root(root, &canonical)?
        .as_os_str()
        .is_empty()
        .then_some(canonical)
}

impl WorkspaceConfinement {
    pub(crate) fn new(root: PathBuf) -> Self {
        let identity = verified_root(&root).and_then(|canonical| root_identity(&canonical));
        Self { root, identity }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn allows(&self, request: &PermissionRequest) -> bool {
        self.refusal(request).is_none()
    }

    /// A command with unknown effects cannot be granted by a UI decision.
    /// Distinguish that uncertainty from an actual out-of-Space path.
    pub(crate) fn refusal(&self, request: &PermissionRequest) -> Option<&'static str> {
        if request.analysis_incomplete && request.command.is_some() {
            return Some(SPACE_COMMAND_DENIAL);
        }
        if request.builtin
            && request.tool_name == "read"
            && let Some(path) = request.args["path"].as_str()
        {
            let Some(cwd) = request.cwd.to_str() else {
                return Some(SPACE_PATH_DENIAL);
            };
            if !self.contains(&kiana_tools::path_utils::resolve_read_path(path, cwd)) {
                return Some(SPACE_PATH_DENIAL);
            }
        }
        let allowed = self.contains(&request.cwd)
            && request
                .paths
                .iter()
                .chain(&request.read_paths)
                .all(|path| self.contains(path));
        (!allowed).then_some(SPACE_PATH_DENIAL)
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        let Some(canonical) = verified_root(&self.root) else {
            return false;
        };
        // Traverse in the request's namespace. Ordinary Windows paths and
        // extended-length ones can interpret trailing spaces differently.
        let mut target = canonical.clone();
        #[cfg(windows)]
        if !path.starts_with(&target) {
            target = kiana_core::workspace_path::for_session(target);
        }
        let Ok(relative) = path.strip_prefix(&target) else {
            return false;
        };
        if !self.identity.as_ref().is_some_and(|identity| {
            canonical
                .metadata()
                .is_ok_and(|current| same_root(identity, &current))
        }) {
            return false;
        }
        if !safe_suffix(relative) {
            return false;
        }
        for component in relative {
            target.push(component);
            match target.symlink_metadata() {
                Ok(meta) if meta.is_symlink() || cfg!(windows) => {
                    let Ok(resolved) = target.canonicalize() else {
                        return false;
                    };
                    if !resolved.strip_prefix(&canonical).is_ok_and(safe_suffix) {
                        return false;
                    }
                    // Keep Windows component normalization identical to the
                    // actual tool call even after checking an intermediate link.
                    if !cfg!(windows) {
                        target = resolved;
                    }
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
                Err(_) => return false,
            }
        }
        true
    }
}

fn safe_suffix(path: &Path) -> bool {
    path.components().all(|part| {
        let Component::Normal(name) = part else {
            return false;
        };
        let name = name.to_string_lossy();
        #[cfg(windows)]
        let name = name.trim_end_matches([' ', '.']);
        !name.eq_ignore_ascii_case(".git")
    })
}

#[cfg(unix)]
fn root_identity(path: &Path) -> Option<RootIdentity> {
    let file = std::fs::File::open(path).ok()?;
    file.metadata()
        .ok()?
        .is_dir()
        .then(|| std::sync::Arc::new(file))
}

#[cfg(unix)]
fn same_root(identity: &RootIdentity, current: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;

    current.is_dir()
        && identity
            .metadata()
            .is_ok_and(|bound| (bound.dev(), bound.ino()) == (current.dev(), current.ino()))
}

#[cfg(not(unix))]
fn root_identity(path: &Path) -> Option<RootIdentity> {
    let meta = path.metadata().ok()?;
    meta.is_dir().then(|| meta.created().ok()).flatten()
}

#[cfg(not(unix))]
fn same_root(identity: &RootIdentity, current: &Metadata) -> bool {
    current.is_dir() && current.created().as_ref().ok() == Some(identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn host_cwd_allows_only_the_bound_project_in_both_spellings() {
        let dir = tempfile::tempdir().unwrap();
        let canonical = dir.path().canonicalize().unwrap();
        let cwd = kiana_core::workspace_path::for_session(canonical.clone());
        let other = tempfile::tempdir().unwrap();
        fs::write(cwd.join("note.txt"), "before").unwrap();
        for root in [&cwd, &canonical] {
            let bound = WorkspaceConfinement::new(root.clone());
            for project in [&cwd, &canonical] {
                assert!(bound.contains(project));
                assert!(bound.contains(&project.join("note.txt")));
                assert!(bound.contains(&project.join("new.txt")));
                assert!(!bound.contains(&project.join(".git").join("config")));
                for tool in ["read", "write"] {
                    let request = PermissionRequest::from_tool_call(
                        tool,
                        &serde_json::json!({"path":"note.txt"}),
                        project,
                    );
                    assert_eq!(bound.refusal(&request), None, "{tool} in {project:?}");
                }
            }
            assert!(!bound.contains(&other.path().join("note.txt")));
        }
    }

    #[cfg(unix)]
    #[test]
    fn checks_missing_ancestors_links_and_replaced_roots() {
        use std::os::unix::fs::symlink;
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().canonicalize().unwrap().join("space");
        let other = tempfile::tempdir().unwrap();
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        symlink(other.path(), root.join("external")).unwrap();
        symlink(&root, root.join("internal")).unwrap();
        symlink(root.join(".git"), root.join("git-link")).unwrap();
        symlink(root.join("missing"), root.join("dangling")).unwrap();
        let confinement = WorkspaceConfinement::new(root.clone());
        assert!(confinement.contains(&root.join("nested/new.txt")));
        assert!(confinement.contains(&root.join("internal/new.txt")));
        for path in [
            "external/new.txt",
            "../new.txt",
            "git-link/file",
            "dangling/file",
        ] {
            assert!(!confinement.contains(&root.join(path)), "{path}");
        }
        let moved = root.with_file_name("old-space");
        fs::rename(&root, &moved).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(!confinement.contains(&root.join("new.txt")));
    }
}
