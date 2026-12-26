//! 为工作区保存根目录身份，并用它判断路径和命令是否仍属于当前允许的空间。

use std::fs::Metadata;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use kiana_core::workspace_path::strip_root;
use kiana_policy::PermissionRequest;

pub(crate) const SPACE_PATH_DENIAL: &str = "Permission denied: path leaves the authorized Space (change the path to stay inside the project, or ask the user to allow access in settings).";
pub(crate) const SPACE_COMMAND_SCOPE_NOTICE: &str =
    "无法确认会影响哪些文件：静态分析无法确定这条命令的读写范围，它可能读写项目以外的文件。";
/// 标记 Space 未知范围命令的高风险审批，供审批 broker 与前端识别（只允许单次批准）。
pub const SPACE_HIGH_RISK_PROMPT_TAG: &str = "space-unverified-command";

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
    /// Space 未知范围命令专用沙箱的缓存（与 `addDirs` 等会话额外可写根隔离）。
    pub(crate) sandbox_cache: Arc<Mutex<Option<Arc<kiana_sandbox::SandboxManager>>>>,
    /// 测试注入沙箱可用/不可用状态；`None` 外层表示未注入。
    #[cfg(test)]
    pub(crate) sandbox_override: Arc<Mutex<Option<Option<Arc<kiana_sandbox::SandboxManager>>>>>,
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
        Self {
            root,
            identity,
            sandbox_cache: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            sandbox_override: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn allows(&self, request: &PermissionRequest) -> bool {
        self.refusal(request).is_none()
    }

    /// Known paths outside the Space still fail closed. Commands whose static
    /// analysis is incomplete are handled by the permission engine instead:
    /// inside a project-only sandbox when the host supports it, or behind a
    /// one-time high-risk approval when it does not.
    pub(crate) fn refusal(&self, request: &PermissionRequest) -> Option<&'static str> {
        if !self.contains(&request.cwd) {
            return Some(SPACE_PATH_DENIAL);
        }
        if request.command.is_some() && request.analysis_incomplete {
            return None;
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
        let allowed = request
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

    #[test]
    fn incomplete_commands_are_delegated_while_known_escapes_stay_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let bound = WorkspaceConfinement::new(root.clone());
        for command in [
            "python3 -m pytest",
            "node index.js",
            "sed -i s/old/new/ note.txt",
            "python3 main.py",
            "python3 --version",
            "source .venv/bin/activate && pytest",
        ] {
            let request = PermissionRequest::from_tool_call(
                "bash",
                &serde_json::json!({"command": command}),
                &root,
            );
            assert!(request.analysis_incomplete, "{command}");
            assert_eq!(bound.refusal(&request), None, "{command}");
        }
        let escape = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": format!("cat '{}'", outside.path().display())}),
            &root,
        );
        assert_eq!(bound.refusal(&escape), Some(SPACE_PATH_DENIAL));
        let outside_cwd = PermissionRequest::from_tool_call(
            "bash",
            &serde_json::json!({"command": "python3 --version"}),
            outside.path(),
        );
        assert_eq!(bound.refusal(&outside_cwd), Some(SPACE_PATH_DENIAL));
        assert!(SPACE_COMMAND_SCOPE_NOTICE.contains("无法确认会影响哪些文件"));
    }
}
