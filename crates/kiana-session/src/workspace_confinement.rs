//! 为工作区保存根目录身份，并用它判断路径和命令是否仍属于当前允许的空间。

use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};

use kiana_policy::PermissionRequest;

pub(crate) const SPACE_PATH_DENIAL: &str = "Permission denied: path leaves the authorized Space";
pub(crate) const SPACE_COMMAND_DENIAL: &str = "Permission denied: the Host cannot verify that this command stays within the authorized Space. No approval was requested.";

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

impl WorkspaceConfinement {
    pub(crate) fn new(root: PathBuf) -> Self {
        let identity = (root.canonicalize().as_ref().ok() == Some(&root))
            .then(|| root_identity(&root))
            .flatten();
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
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return false;
        };
        if self.root.canonicalize().as_ref().ok() != Some(&self.root)
            || !self.identity.as_ref().is_some_and(|identity| {
                self.root
                    .metadata()
                    .is_ok_and(|current| same_root(identity, &current))
            })
        {
            return false;
        }
        if !safe_suffix(relative) {
            return false;
        }
        let mut target = self.root.clone();
        for component in relative {
            target.push(component);
            match target.symlink_metadata() {
                Ok(meta) if meta.is_symlink() || cfg!(windows) => {
                    let Ok(resolved) = target.canonicalize() else {
                        return false;
                    };
                    if !resolved.strip_prefix(&self.root).is_ok_and(safe_suffix) {
                        return false;
                    }
                    target = resolved;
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

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn checks_missing_ancestors_links_and_replaced_roots() {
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
