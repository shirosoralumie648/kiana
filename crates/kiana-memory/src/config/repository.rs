use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::content_digest;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Repository {
    pub workspace: PathBuf,
    pub common_dir: Option<PathBuf>,
    pub fingerprint: Option<String>,
    checkouts: Vec<PathBuf>,
}

impl Repository {
    pub fn for_workspace(path: &Path) -> Self {
        let (workspace, common_dir) = checkout_locations(resolved_path(path));
        let fingerprint = common_dir
            .as_ref()
            .and_then(|_| repository_fingerprint(&workspace));
        let checkouts = common_dir
            .as_ref()
            .map(|_| worktree_roots(&workspace))
            .unwrap_or_default();
        Self {
            workspace,
            common_dir,
            fingerprint,
            checkouts,
        }
    }

    pub fn local_key(&self) -> String {
        let path = self.common_dir.as_deref().unwrap_or(&self.workspace);
        let mut identity = b"kiana-local-project-v1\0".to_vec();
        identity.extend_from_slice(path.as_os_str().as_encoded_bytes());
        content_digest(&identity)
    }

    pub fn matches_workspace(&self, path: &Path) -> bool {
        let path = resolved_path(path);
        if path == self.workspace {
            return true;
        }
        let (workspace, common_dir) = checkout_locations(path);
        match (&self.common_dir, &common_dir) {
            (Some(current), Some(other)) => current == other,
            (None, None) => self.workspace == workspace,
            _ => false,
        }
    }

    pub fn main_checkout(&self) -> Option<&Path> {
        self.common_dir
            .as_deref()
            .filter(|path| path.file_name() == Some(OsStr::new(".git")))
            .and_then(Path::parent)
    }

    pub fn external_to_checkout(&self, path: &Path) -> bool {
        !path.starts_with(&self.workspace)
            && self.checkouts.iter().all(|root| !path.starts_with(root))
            && self
                .main_checkout()
                .is_none_or(|main| !path.starts_with(main))
            && self
                .common_dir
                .as_ref()
                .is_none_or(|common| !path.starts_with(common))
    }
}

fn checkout_locations(path: PathBuf) -> (PathBuf, Option<PathBuf>) {
    let workspace = git_output(&path, &["rev-parse", "--show-toplevel"])
        .map(|root| resolved_path(Path::new(&root)))
        .unwrap_or(path);
    let common_dir = git_output(
        &workspace,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(|root| resolved_path(Path::new(&root)));
    (workspace, common_dir)
}

fn worktree_roots(workspace: &Path) -> Vec<PathBuf> {
    let output = git_output(workspace, &["worktree", "list", "--porcelain", "-z"])
        .or_else(|| git_output(workspace, &["worktree", "list", "--porcelain"]));
    output
        .iter()
        .flat_map(|fields| {
            let separator = if fields.contains('\0') { '\0' } else { '\n' };
            fields.split(separator)
        })
        .filter_map(|field| field.strip_prefix("worktree "))
        .map(|path| resolved_path(Path::new(path)))
        .collect()
}

/// Resolve symlinks in existing ancestors as well as existing final paths.
pub(super) fn resolved_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut current = absolute.as_path();
    let mut suffix = Vec::new();
    while let (Some(parent), Some(name)) = (current.parent(), current.file_name()) {
        suffix.push(name);
        current = parent;
        if let Ok(mut canonical) = current.canonicalize() {
            for name in suffix.iter().rev() {
                canonical.push(name);
            }
            return canonical;
        }
    }
    absolute
}

fn repository_fingerprint(workspace: &Path) -> Option<String> {
    if git_output(workspace, &["rev-parse", "--is-shallow-repository"]).as_deref() != Some("false")
    {
        return None;
    }
    let remote = normalize_remote(&git_output(workspace, &["remote", "get-url", "origin"])?)?;
    let roots = git_output(workspace, &["rev-list", "--max-parents=0", "--all", "HEAD"])?;
    let mut roots: Vec<_> = roots.lines().collect();
    if roots.is_empty()
        || roots.iter().any(|root| {
            !matches!(root.len(), 40 | 64) || !root.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    {
        return None;
    }
    roots.sort_unstable();
    roots.dedup();
    let mut identity = format!("kiana-repo-fingerprint-v1\0{remote}\0");
    for root in roots {
        identity.push_str(root);
        identity.push('\0');
    }
    Some(format!("sha256:{}", content_digest(identity.as_bytes())))
}

#[expect(
    clippy::disallowed_methods,
    reason = "kiana-memory 不依赖 kiana-core；git 子进程需保留参数、工作目录与输出解析"
)]
fn git_output(workspace: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(workspace)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_NAMESPACE")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let output = String::from_utf8(output.stdout).ok()?;
    let output = output.trim_end_matches(['\r', '\n']);
    (!output.is_empty()).then(|| output.to_owned())
}

fn normalize_remote(remote: &str) -> Option<String> {
    let base = remote.split(['?', '#']).next()?;
    let (host, path) = if let Some((scheme, rest)) = base.split_once("://") {
        let default_port = match scheme.to_ascii_lowercase().as_str() {
            "http" => ":80",
            "https" => ":443",
            "ssh" => ":22",
            "git" => ":9418",
            _ => return None,
        };
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        (host.strip_suffix(default_port).unwrap_or(host), path)
    } else {
        let (authority, path) = base.split_once(':')?;
        (authority.rsplit('@').next()?, path)
    };
    if host.len() < 2
        || !host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-:[]".contains(&byte))
    {
        return None;
    }
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if path.is_empty()
        || path.split('/').any(|part| {
            part.is_empty()
                || matches!(part, "." | "..")
                || part
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace() || "\\:".contains(ch))
        })
    {
        return None;
    }
    Some(format!("{}/{path}", host.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::normalize_remote;

    #[test]
    fn remote_identity_ignores_authentication_transport_and_queries() {
        let canonical = Some("example.com/group/repo".to_owned());
        assert_eq!(
            normalize_remote("https://user:token@EXAMPLE.COM:443/group/repo.git?a=b"),
            canonical
        );
        assert_eq!(
            normalize_remote("git@Example.COM:group/repo.git"),
            canonical
        );
        assert_eq!(
            normalize_remote("ssh://git@example.com:22/group/repo"),
            canonical
        );
        assert_eq!(normalize_remote("file:///tmp/local/repo"), None);
        assert_eq!(normalize_remote("/tmp/local/repo"), None);
        assert_eq!(normalize_remote("C:\\repos\\local"), None);
    }
}
