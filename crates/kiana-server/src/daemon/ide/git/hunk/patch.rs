//! Decodes selected hunks and checks that the patch still matches the requested change.

use std::fmt::Write as _;
use std::path::Path;

use super::super::diff::diff_files;
use super::{Action, HunkRequest, IdeError, Repository, git_conflict};

pub(super) enum ChangeKind {
    New(&'static str),
    Delete(&'static str),
    Edit,
}

pub(super) struct SelectedHunk {
    untracked: bool,
    pub(super) kind: ChangeKind,
    pub(super) patch: String,
    pub(super) new_start: u64,
    pub(super) new_lines: u64,
}

impl SelectedHunk {
    pub(super) fn read(
        root: &Path,
        repository: &Repository,
        path: &str,
        request: &HunkRequest,
    ) -> Result<Self, IdeError> {
        let staged = matches!(request.action, Action::Unstage);
        let file = diff_files(root, repository, staged)?
            .into_iter()
            .find(|file| file.path == path)
            .ok_or_else(stale_hunk)?;
        let hunk = file
            .hunks
            .into_iter()
            .find(|hunk| hunk.hunk_id == request.hunk_id)
            .ok_or_else(stale_hunk)?;
        if !file.exact {
            return Err(IdeError::invalid("Git hunk actions require a UTF-8 patch"));
        }
        let mut kind = ChangeKind::Edit;
        for line in file
            .patch
            .lines()
            .take_while(|line| !line.starts_with("@@ "))
        {
            if let Some(mode) = line.strip_prefix("new file mode ") {
                kind = ChangeKind::New(regular_mode(mode)?);
            } else if let Some(mode) = line.strip_prefix("deleted file mode ") {
                kind = ChangeKind::Delete(regular_mode(mode)?);
            } else if let Some(mode) = line
                .strip_prefix("old mode ")
                .or_else(|| line.strip_prefix("new mode "))
            {
                regular_mode(mode)?;
            }
        }
        Ok(Self {
            untracked: file.status == "untracked",
            kind,
            patch: hunk.patch,
            new_start: hunk.new_start,
            new_lines: hunk.new_lines,
        })
    }

    pub(super) fn index_patch(&self, path: &str, executable: bool) -> String {
        let old = quoted('a', path);
        let new = quoted('b', path);
        let mut patch = format!("diff --git {old} {new}\n");
        match self.kind {
            ChangeKind::New(mode) => {
                let mode = if self.untracked && executable {
                    "100755"
                } else {
                    mode
                };
                let _ = write!(patch, "new file mode {mode}\n--- /dev/null\n+++ {new}\n");
            }
            ChangeKind::Delete(mode) => {
                let _ = write!(
                    patch,
                    "deleted file mode {mode}\n--- {old}\n+++ /dev/null\n"
                );
            }
            ChangeKind::Edit => {
                let _ = write!(patch, "--- {old}\n+++ {new}\n");
            }
        }
        patch.push_str(&self.patch);
        patch
    }
}

fn regular_mode(mode: &str) -> Result<&'static str, IdeError> {
    match mode {
        "100644" => Ok("100644"),
        "100755" => Ok("100755"),
        _ => Err(IdeError::invalid("Git hunk actions require regular files")),
    }
}

fn quoted(prefix: char, path: &str) -> String {
    // Git patch paths use C quoting independently of how the Git CLI is invoked.
    let mut quoted = format!("\"{prefix}/");
    for byte in path.bytes() {
        match byte {
            b' '..=b'~' if byte != b'"' && byte != b'\\' => quoted.push(char::from(byte)),
            _ => {
                let _ = write!(quoted, "\\{byte:03o}");
            }
        }
    }
    quoted.push('"');
    quoted
}

pub(super) fn stale_hunk() -> IdeError {
    git_conflict("The hunk no longer matches the Git diff")
}
