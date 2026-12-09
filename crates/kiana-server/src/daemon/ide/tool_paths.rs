//! Confinement checks for file tool paths supplied through the IDE.

use std::path::{Component, Path};
use std::sync::Arc;

use kiana_agent_core::types::{BeforeToolCallContext, BeforeToolCallResult};
use kiana_session::agent_session::AgentSession;

use super::paths;

pub(in crate::daemon) fn confine_file_tools(session: &AgentSession) {
    let agent = session.agent();
    let before = agent.before_tool_call();
    let root = Arc::new(session.session_cwd());
    let scope = Arc::new(session.permission_request_resolver());
    agent.set_before_tool_call(Some(Arc::new(move |context, signal| {
        let root = Arc::clone(&root);
        let scope = Arc::clone(&scope);
        let before = before.clone();
        Box::pin(async move {
            let check = |context: &BeforeToolCallContext| {
                let tool = &context.tool_call.name;
                let args = context.args.get();
                let request = scope(tool, args, false)?;
                if request.builtin
                    && tool == "read"
                    && let Some(path) = request.args["path"].as_str()
                {
                    let resolved =
                        kiana_tools::path_utils::resolve_read_path(path, request.cwd.to_str()?);
                    if !inside(Path::new(root.as_str()), &resolved) {
                        return None;
                    }
                }
                request
                    .paths
                    .iter()
                    .chain(&request.read_paths)
                    .chain(std::iter::once(&request.cwd))
                    .all(|path| inside(Path::new(root.as_str()), path))
                    .then_some(())
            };
            if check(&context).is_none() {
                return Some(refusal());
            }
            let result = match before {
                Some(before) => before(context.clone(), signal).await,
                None => None,
            };
            // Permission and extension hooks may rewrite arguments.
            if result
                .as_ref()
                .is_none_or(|result| result.block != Some(true))
                && check(&context).is_none()
            {
                return Some(refusal());
            }
            result
        })
    })));
}

fn refusal() -> BeforeToolCallResult {
    BeforeToolCallResult {
        block: Some(true),
        reason: Some("Permission denied: path leaves the authorized Space".into()),
        ..BeforeToolCallResult::default()
    }
}

fn inside(root: &Path, path: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return false;
    }
    // The ordinary IDE resolver rejects escaping links and detects a replaced root.
    // New directories and files may be written later, so check their nearest ancestor.
    for parent in relative.ancestors() {
        match paths::resolve(root, parent, true) {
            Ok(resolved) => return resolved.starts_with(root),
            Err(error) if error.status() == hyper::StatusCode::NOT_FOUND => continue,
            Err(_) => return false,
        }
    }
    false
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use super::super::tests::TempDir;
    use super::*;

    #[test]
    fn checks_new_paths_and_symlinks_against_the_bound_space() {
        let space = TempDir::new();
        let other = TempDir::new();
        let root = space.path();
        symlink(other.path(), root.join("outside")).unwrap();
        symlink(root, root.join("inside")).unwrap();
        assert!(!inside(root, other.path()));
        assert!(!inside(root, &root.join("outside/new.txt")));
        assert!(!inside(root, &root.join("../new.txt")));
        assert!(inside(root, &root.join("inside/new.txt")));
        assert!(inside(root, &root.join("new-dir/new.txt")));
    }
}
