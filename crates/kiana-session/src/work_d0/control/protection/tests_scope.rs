//! A bounded final-state comparison. A partial directory listing is never a baseline.
use super::{Digest, FileState, MAX_PROTECTED, Outcome, WorkspaceRoot};
use std::{collections::BTreeMap, path::Path};

pub(super) fn observe(cwd: &Path, root: Option<&WorkspaceRoot>, limit: usize) -> FileState {
    let Some(root) = root else {
        return FileState::Unknown;
    };
    snapshot(cwd, root, limit).map_or(FileState::Unknown, FileState::TestsV1)
}

fn snapshot(cwd: &Path, root: &WorkspaceRoot, limit: usize) -> Option<BTreeMap<String, Digest>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![String::new()];
    let mut budget = 10_000usize;
    while let Some(parent) = pending.pop() {
        if !parent.is_empty() {
            root.open_directory(Path::new(&parent)).ok()?;
        }
        for entry in std::fs::read_dir(cwd.join(&parent)).ok()? {
            budget = budget.checked_sub(1)?;
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let path = if parent.is_empty() {
                name.clone()
            } else {
                format!("{parent}/{name}")
            };
            let kind = entry.file_type().ok()?;
            if kind.is_symlink() {
                return None;
            }
            if kind.is_dir() {
                if !matches!(name.as_str(), ".git" | "__pycache__" | ".pytest_cache") {
                    pending.push(path);
                }
                continue;
            }
            if !(crate::agent_session::goal::is_test_path(&path)
                || path.starts_with("__tests__/")
                || path.starts_with("testdata/")
                || matches!(name.as_str(), "conftest.py" | "tests.py" | "tests.rs"))
            {
                continue;
            }
            if files.len() >= limit || !kind.is_file() {
                return None;
            }
            let FileState::Present(digest) = super::observe(Some(root), &path) else {
                return None;
            };
            files.insert(path, digest);
        }
    }
    Some(files)
}

pub(super) fn compare(
    before: Option<&FileState>,
    cwd: Option<&Path>,
    root: Option<&WorkspaceRoot>,
) -> (Outcome, Option<String>) {
    let Some(FileState::TestsV1(before)) = before else {
        return (Outcome::MissingBaseline, None);
    };
    let Some(cwd) = cwd else {
        return (Outcome::Unavailable, None);
    };
    let FileState::TestsV1(after) = observe(cwd, root, MAX_PROTECTED) else {
        return (Outcome::Unavailable, None);
    };
    for (path, old) in before {
        match after.get(path) {
            Some(new) if new == old => {}
            Some(_) => return (Outcome::Changed, Some(format!("不通过：改了 {path}"))),
            None => return (Outcome::Deleted, Some(format!("不通过：删除了 {path}"))),
        }
    }
    if let Some(path) = after.keys().find(|path| !before.contains_key(*path)) {
        return (Outcome::Created, Some(format!("不通过：新增了 {path}")));
    }
    if before.is_empty() {
        return (Outcome::Unavailable, None);
    }
    (Outcome::Unchanged, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_promote_empty_partial_or_historical_baselines() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let root = WorkspaceRoot::open(cwd).unwrap();
        let empty = observe(cwd, Some(&root), 1);
        let check = |before| compare(before, Some(cwd), Some(&root)).0;
        assert_eq!(check(None), Outcome::MissingBaseline);
        assert_eq!(check(Some(&empty)), Outcome::Unavailable);
        let old: FileState = serde_json::from_str(r#""absent""#).unwrap();
        assert_eq!(check(Some(&old)), Outcome::MissingBaseline);
        std::fs::write(cwd.join("test_one.py"), "one").unwrap();
        let initial = observe(cwd, Some(&root), 1);
        let persisted = kiana_json::stringify_native(&serde_json::json!(initial));
        assert!(persisted.contains("testsV1"));
        assert_eq!(
            serde_json::from_str::<FileState>(&persisted).unwrap(),
            initial
        );
        std::fs::write(cwd.join("test_two.py"), "two").unwrap();
        assert_eq!(observe(cwd, Some(&root), 1), FileState::Unknown);
        assert_eq!(check(Some(&FileState::Unknown)), Outcome::MissingBaseline);
    }
}
