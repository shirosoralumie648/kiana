//! Projects Git changes into file and hunk records for IDE review.

use std::collections::BTreeMap;
use std::path::Path;

use kiana_session::subagent::result::sha256_hex;
use serde::Serialize;
use serde_json::{Value, json};

use crate::daemon::query_param;

use super::super::{IdeError, files, paths};
use super::{Change, Repository, facts, status_label};

const MAX_UNTRACKED_BYTES: usize = 2 * 1024 * 1024;

#[derive(Serialize)]
pub(super) struct DiffFile {
    pub(super) path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    old_path: Option<String>,
    pub(super) status: &'static str,
    additions: usize,
    deletions: usize,
    pub(super) patch: String,
    pub(super) hunks: Vec<Hunk>,
    verified: bool,
    #[serde(skip)]
    pub(super) exact: bool,
}

#[derive(Serialize)]
pub(in crate::daemon::transport::ide) struct Hunk {
    pub(in crate::daemon::transport::ide) hunk_id: String,
    old_start: u64,
    old_lines: u64,
    pub(super) new_start: u64,
    pub(super) new_lines: u64,
    pub(in crate::daemon::transport::ide) patch: String,
}

#[derive(Clone, Copy)]
enum Group {
    Logical,
    Tree,
}

pub(in crate::daemon::transport::ide) fn diff(
    root: &Path,
    query: Option<&str>,
) -> Result<Value, IdeError> {
    let scope = query_param(query, "scope").unwrap_or_else(|| "worktree".to_owned());
    let group = match query_param(query, "group").as_deref().unwrap_or("logical") {
        "logical" => Group::Logical,
        "tree" => Group::Tree,
        _ => return Err(IdeError::invalid("Diff group must be logical or tree")),
    };
    let staged = match scope.as_str() {
        "worktree" => false,
        "staged" => true,
        scope if valid_work_scope(scope) => return Ok(json!({ "groups": [] })),
        _ => return Err(IdeError::invalid("Invalid Git diff scope")),
    };
    let Some(repository) = Repository::discover(root)? else {
        return Ok(json!({ "groups": [] }));
    };
    Ok(group_files(diff_files(root, &repository, staged)?, group))
}

pub(super) fn diff_files(
    root: &Path,
    repository: &Repository,
    staged: bool,
) -> Result<Vec<DiffFile>, IdeError> {
    let mut args = vec![
        "diff",
        "--patch-with-raw",
        "-z",
        "--relative",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-submodules=all",
        "--no-indent-heuristic",
    ];
    if staged {
        args.push("--cached");
    }
    args.extend(["--", "."]);
    let output = repository.run(&args)?;
    let mut entries = parse_diff(&output);
    if !staged {
        append_untracked(root, &mut entries)?;
    }
    Ok(entries)
}

fn valid_work_scope(scope: &str) -> bool {
    scope
        .strip_prefix("work:")
        .is_some_and(|uid| !uid.is_empty() && !uid.chars().any(char::is_whitespace))
}

fn parse_diff(output: &[u8]) -> Vec<DiffFile> {
    let mut changes = Vec::new();
    let mut raw = output.split(|byte| *byte == 0);
    while let Some(record) = raw.next() {
        if record.is_empty() {
            break;
        }
        let Some(status) = record
            .rsplit(|byte| *byte == b' ')
            .next()
            .and_then(|status| status.first())
            .copied()
        else {
            break;
        };
        let first = raw.next().and_then(relative_name);
        let (old_path, path) = if matches!(status, b'R' | b'C') {
            (first, raw.next().and_then(relative_name))
        } else {
            (None, first)
        };
        changes.push((status, old_path, path));
    }
    let patch = raw.next().unwrap_or_default();
    changes
        .into_iter()
        .zip(patch_sections(patch))
        .filter_map(|((status, old_path, path), patch)| {
            path.map(|path| diff_file(path, old_path, status_label(status), patch))
        })
        .collect()
}

fn relative_name(path: &[u8]) -> Option<String> {
    let path = paths::relative_path(std::str::from_utf8(path).ok()?).ok()?;
    (!path.as_os_str().is_empty()).then(|| paths::wire_path(&path))
}

fn patch_sections(patch: &[u8]) -> impl Iterator<Item = &[u8]> {
    let start = |line: &[u8]| {
        line.starts_with(b"diff --git ")
            || line.starts_with(b"diff --cc ")
            || line.starts_with(b"diff --combined ")
    };
    let mut lines = patch
        .split_inclusive(|byte| *byte == b'\n')
        .scan(0, move |offset, line| {
            let current = *offset;
            *offset += line.len();
            Some((current, line))
        })
        .filter_map(move |(offset, line)| start(line).then_some(offset))
        .chain(std::iter::once(patch.len()));
    let mut previous = lines.next().unwrap_or_default();
    lines.map(move |end| {
        let section = &patch[previous..end];
        previous = end;
        section
    })
}

fn diff_file(
    path: String,
    old_path: Option<String>,
    status: &'static str,
    patch: &[u8],
) -> DiffFile {
    let patch = String::from_utf8_lossy(patch);
    let hunks = hunks(&path, &patch);
    let mut additions = 0;
    let mut deletions = 0;
    for hunk in &hunks {
        for line in hunk.patch.lines() {
            additions += usize::from(line.starts_with('+'));
            deletions += usize::from(line.starts_with('-'));
        }
    }
    DiffFile {
        path,
        old_path,
        status,
        additions,
        deletions,
        exact: matches!(patch, std::borrow::Cow::Borrowed(_)),
        patch: patch.into_owned(),
        hunks,
        verified: false,
    }
}

pub(in crate::daemon::transport::ide) fn hunks(path: &str, patch: &str) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    let mut current: Option<Hunk> = None;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("@@ ") {
            if let Some(hunk) = current.take() {
                hunks.push(hunk);
            }
            current = parse_hunk(line);
        }
        if let Some(hunk) = &mut current {
            hunk.patch.push_str(line);
        }
    }
    if let Some(hunk) = current {
        hunks.push(hunk);
    }
    for hunk in &mut hunks {
        hunk.hunk_id = format!(
            "h_{}",
            &sha256_hex(format!("{path}\0{}", hunk.patch).as_bytes())[..32]
        );
    }
    hunks
}

fn parse_hunk(line: &str) -> Option<Hunk> {
    let mut ranges = line.split_ascii_whitespace().skip(1);
    let (old_start, old_lines) = parse_range(ranges.next()?.strip_prefix('-')?)?;
    let (new_start, new_lines) = parse_range(ranges.next()?.strip_prefix('+')?)?;
    Some(Hunk {
        hunk_id: String::new(),
        old_start,
        old_lines,
        new_start,
        new_lines,
        patch: String::new(),
    })
}

fn parse_range(range: &str) -> Option<(u64, u64)> {
    let (start, length) = range.split_once(',').unwrap_or((range, "1"));
    Some((start.parse().ok()?, length.parse().ok()?))
}

fn append_untracked(root: &Path, entries: &mut Vec<DiffFile>) -> Result<(), IdeError> {
    let mut bytes = MAX_UNTRACKED_BYTES;
    for Change { path, code, .. } in facts(root, false)?.changed {
        if code != *b".?" {
            continue;
        }
        let patch = files::preview_text(root, &path, bytes).map_or_else(String::new, |content| {
            bytes = bytes.saturating_sub(content.len());
            new_file_patch(&path, &content)
        });
        entries.push(diff_file(path, None, "untracked", patch.as_bytes()));
    }
    Ok(())
}

fn new_file_patch(path: &str, content: &str) -> String {
    if content.is_empty() {
        return format!("diff --git a/{path} b/{path}\nnew file mode 100644\n");
    }
    let lines = content.lines().count();
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{lines} @@\n"
    );
    for line in content.split_inclusive('\n') {
        patch.push('+');
        patch.push_str(line);
    }
    if !content.ends_with('\n') {
        patch.push_str("\n\\ No newline at end of file\n");
    }
    patch
}

fn group_files(files: Vec<DiffFile>, group: Group) -> Value {
    let mut groups: BTreeMap<String, Vec<DiffFile>> = BTreeMap::new();
    for file in files {
        let path = Path::new(&file.path);
        let title = match group {
            Group::Logical => path
                .components()
                .next()
                .filter(|_| path.components().count() > 1)
                .map(|component| component.as_os_str().to_string_lossy().into_owned()),
            Group::Tree => path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(paths::wire_path),
        }
        .unwrap_or_else(|| "Workspace root".into());
        groups.entry(title).or_default().push(file);
    }
    let groups: Vec<_> = groups.into_iter().map(|(title, files)| {
        let additions: usize = files.iter().map(|file| file.additions).sum();
        let deletions: usize = files.iter().map(|file| file.deletions).sum();
        json!({ "title": title, "summary": format!("{} files, +{additions} −{deletions}", files.len()), "files": files })
    }).collect();
    json!({ "groups": groups })
}
