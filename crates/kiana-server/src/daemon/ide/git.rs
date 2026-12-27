//! Resolves the workspace repository and routes IDE Git commands through it.

mod blame;
mod commit;
mod diff;
mod hunk;
mod index;

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use hyper::StatusCode;
use serde::Serialize;
use serde_json::{Value, json};

use super::IdeError;
use super::paths::{Directory, relative_path, wire_path};

pub(super) use blame::blame;
pub(super) use commit::commit;
pub(super) use diff::{Hunk, diff, hunks};
pub(super) use hunk::{UndoStack, hunk, patch_sides, undo};
use index::{object_id, output_line};

const MAX_GIT_OUTPUT: u64 = 16 * 1024 * 1024;

struct Repository {
    directory: Directory,
    top: Directory,
    prefix: PathBuf,
    filters: BTreeSet<String>,
}

impl Repository {
    fn discover(root: &Path) -> Result<Option<Self>, IdeError> {
        if root.canonicalize()? != root {
            return Err(IdeError::outside());
        }
        let directory = Directory::pin(root)?;
        let Some(top) = git_text(&directory, &["rev-parse", "--show-toplevel"]) else {
            return Ok(None);
        };
        let top = Path::new(&top).canonicalize()?;
        let prefix = root
            .strip_prefix(&top)
            .map_err(|_| IdeError::outside())?
            .to_path_buf();
        let filters = filter_names(&directory)?;
        Ok(Some(Self {
            directory,
            top: Directory::pin(&top)?,
            prefix,
            filters,
        }))
    }

    fn run(&self, args: &[&str]) -> Result<Vec<u8>, IdeError> {
        git_output(self.command(&self.directory).args(args))
    }

    fn command(&self, directory: &Directory) -> Command {
        let mut command = git_command(directory);
        for filter in &self.filters {
            for (key, value) in [
                ("clean", ""),
                ("smudge", ""),
                ("process", ""),
                ("required", "false"),
            ] {
                command.args(["-c", &format!("filter.{filter}.{key}={value}")]);
            }
        }
        command
    }

    fn root_command(&self) -> Command {
        self.command(&self.top)
    }

    fn relative(&self, path: &[u8]) -> Option<String> {
        let relative = relative_path(std::str::from_utf8(path).ok()?).ok()?;
        let relative = relative.strip_prefix(&self.prefix).ok()?;
        (!relative.as_os_str().is_empty()).then(|| wire_path(relative))
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "IDE 集成 git 子进程需保留参数、工作目录与输出解析"
)]
fn git_command(directory: &Directory) -> Command {
    // Only trust absolute executable search directories supplied by the host.
    let paths: Vec<_> = env::var_os("PATH")
        .as_deref()
        .into_iter()
        .flat_map(env::split_paths)
        .filter(|path| path.is_absolute())
        .collect();
    let executable_name = if cfg!(windows) { "git.exe" } else { "git" };
    let fallback = if cfg!(windows) {
        "C:\\Program Files\\Git\\cmd\\git.exe"
    } else {
        "/usr/bin/git"
    };
    let executable = paths
        .iter()
        .map(|path| path.join(executable_name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from(fallback));
    let mut command = Command::new(executable);
    command.current_dir(directory.path()).env_clear();
    if let Ok(path) = env::join_paths(paths) {
        command.env("PATH", path);
    }
    #[cfg(windows)]
    for key in ["SystemRoot", "WINDIR"] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    let null_device = if cfg!(windows) { "NUL" } else { "/dev/null" };
    command
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null_device)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args(["--no-optional-locks", "--no-pager", "--literal-pathspecs"])
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "submodule.recurse=false",
        ])
        .args([
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.quotePath=false",
        ])
        .args(["-c", &format!("core.hooksPath={null_device}")])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    command
}

fn git_output(command: &mut Command) -> Result<Vec<u8>, IdeError> {
    let mut child = command.spawn().map_err(|_| git_failed())?;
    read_output(&mut child)
}

fn git_input(command: &mut Command, input: &[u8]) -> Result<Vec<u8>, IdeError> {
    let mut child = command
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| git_failed())?;
    let mut stdin = child.stdin.take().expect("Git stdin is piped");
    std::thread::scope(|scope| {
        let write = scope.spawn(move || stdin.write_all(input));
        let output = read_output(&mut child)?;
        write
            .join()
            .map_err(|_| git_failed())?
            .map_err(|_| git_failed())?;
        Ok(output)
    })
}

fn read_output(child: &mut std::process::Child) -> Result<Vec<u8>, IdeError> {
    let mut bytes = Vec::new();
    let output = child.stdout.take().expect("Git stdout is piped");
    let read = output.take(MAX_GIT_OUTPUT + 1).read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > MAX_GIT_OUTPUT {
        let _ = child.kill();
        let _ = child.wait();
        return Err(IdeError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "E_GIT_OUTPUT_LIMIT",
            "Git output exceeds the response limit",
        ));
    }
    child
        .wait()
        .ok()
        .filter(|status| status.success())
        .ok_or_else(git_failed)?;
    Ok(bytes)
}

fn git_failed() -> IdeError {
    IdeError::new(
        StatusCode::BAD_REQUEST,
        "E_GIT",
        "Git could not complete the workspace operation",
    )
}

fn git_conflict(message: &'static str) -> IdeError {
    IdeError::new(StatusCode::CONFLICT, "E_GIT_CONFLICT", message)
}

fn workspace_file(root: &Path, path: &str, missing: bool) -> Result<(PathBuf, PathBuf), IdeError> {
    let relative = super::files::file_path(path)?;
    let target = super::paths::resolve(root, &relative, missing)?;
    if target != root.join(&relative) {
        return Err(IdeError::outside());
    }
    match target.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(IdeError::invalid("Git requires a regular file path")),
        Err(error) if missing && error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok((relative, target))
}

fn git_text(directory: &Directory, args: &[&str]) -> Option<String> {
    let output = git_output(git_command(directory).args(args)).ok()?;
    let text = String::from_utf8(output).ok()?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    (!text.is_empty()).then(|| text.to_owned())
}

fn filter_names(directory: &Directory) -> Result<BTreeSet<String>, IdeError> {
    let output =
        git_output(git_command(directory).args(["config", "--null", "--list", "--name-only"]))?;
    let mut filters = BTreeSet::new();
    for entry in output.split(|byte| *byte == 0) {
        let Some((name, key)) = std::str::from_utf8(entry)
            .ok()
            .and_then(|entry| entry.strip_prefix("filter."))
            .and_then(|entry| entry.rsplit_once('.'))
        else {
            continue;
        };
        if matches!(key, "clean" | "smudge" | "process" | "required") {
            // An interpretation mismatch between a config key and an argv override
            // could let Git execute a workspace-provided content filter.
            if name.contains(['=', '\r', '\n']) || filters.len() >= 128 && !filters.contains(name) {
                return Err(git_failed());
            }
            filters.insert(name.to_owned());
        }
    }
    Ok(filters)
}

pub(super) fn metadata(root: &Path) -> (Option<String>, bool) {
    let Ok(directory) = Directory::pin(root) else {
        return (None, false);
    };
    let branch = git_text(&directory, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
    let worktree = git_text(
        &directory,
        &["rev-parse", "--path-format=absolute", "--git-dir"],
    );
    let common = git_text(
        &directory,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let linked = worktree
        .zip(common)
        .is_some_and(|(directory, common)| directory != common);
    (branch, linked)
}

#[derive(Default)]
pub(super) struct Facts {
    branch: Option<String>,
    ahead: u64,
    behind: u64,
    changed: Vec<Change>,
    pub(super) labels: BTreeMap<String, &'static str>,
    pub(super) ignored: BTreeSet<String>,
}

pub(super) type ReviewStatus = BTreeMap<String, ([u8; 2], Option<String>)>;

impl Facts {
    pub(super) fn review_signatures(&self) -> ReviewStatus {
        self.changed
            .iter()
            .map(|item| (item.path.clone(), (item.code, item.old_path.clone())))
            .collect()
    }
}

struct Change {
    path: String,
    old_path: Option<String>,
    code: [u8; 2],
}

#[derive(Serialize)]
struct StatusFile<'a> {
    path: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    old_path: Option<&'a str>,
    status: &'static str,
    staged: bool,
}

/// Tracked files and non-ignored untracked files, relative to this Space.
pub(super) fn review_paths(root: &Path) -> Result<Option<BTreeSet<String>>, IdeError> {
    let Some(repository) = Repository::discover(root)? else {
        return Ok(None);
    };
    let output = repository.run(&[
        "ls-files",
        "-z",
        "--full-name",
        "-co",
        "--exclude-standard",
        "--",
        ".",
    ])?;
    Ok(Some(
        output
            .split(|b| *b == 0)
            .filter_map(|path| repository.relative(path))
            .collect(),
    ))
}

pub(super) fn stage_review_file(
    root: &Path,
    relative: &Path,
    verify_worktree: impl Fn() -> Result<(), IdeError>,
) -> Result<(), IdeError> {
    let repository = Repository::discover(root)?.ok_or_else(git_failed)?;
    let mut lock = index::IndexLock::acquire(&repository)?;
    let copy = lock.current()?;
    let path = wire_path(&repository.prefix.join(relative));
    let old = git_output(index::index_command(&repository, &copy).args([
        "diff",
        "--cached",
        "--no-ext-diff",
        "--no-renames",
        "--name-only",
        "--",
        &path,
    ]))?;
    if !old.is_empty() {
        return Err(git_conflict("This file already has staged changes"));
    }
    verify_worktree()?;
    git_output(index::index_command(&repository, &copy).args(["add", "-A", "--", &path]))?;
    verify_worktree()?;
    lock.prepare(&copy)?;
    lock.install()
}

pub(super) fn facts(root: &Path, read_ignored: bool) -> Result<Facts, IdeError> {
    let Some(repository) = Repository::discover(root)? else {
        return Ok(Facts::default());
    };
    let ignored = if read_ignored {
        "--ignored=matching"
    } else {
        "--ignored=no"
    };
    let output = repository.run(&[
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--untracked-files=all",
        "--ignore-submodules=all",
        ignored,
        "--",
        ".",
    ])?;
    Ok(parse_status(&repository, &output))
}

fn parse_status(repository: &Repository, output: &[u8]) -> Facts {
    let mut facts = Facts::default();
    let mut records = output.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix(b"# ") {
            parse_branch(&mut facts, header);
        } else if let Some(path) = record.strip_prefix(b"! ") {
            if let Some(path) = repository.relative(path) {
                facts.ignored.insert(path);
            }
        } else if let Some(change) = parse_change(repository, record, &mut records) {
            let label = status_label(if change.code[1] == b'.' {
                change.code[0]
            } else {
                change.code[1]
            });
            facts.labels.insert(change.path.clone(), label);
            facts.changed.push(change);
        }
    }
    facts
}

fn parse_branch(facts: &mut Facts, header: &[u8]) {
    if let Some(branch) = header.strip_prefix(b"branch.head ") {
        facts.branch = std::str::from_utf8(branch)
            .ok()
            .filter(|branch| *branch != "(detached)")
            .map(str::to_owned);
    } else if let Some(counts) = header
        .strip_prefix(b"branch.ab ")
        .and_then(|counts| std::str::from_utf8(counts).ok())
        && let Some((ahead, behind)) = counts.split_once(' ')
    {
        facts.ahead = ahead.trim_start_matches('+').parse().unwrap_or(0);
        facts.behind = behind.trim_start_matches('-').parse().unwrap_or(0);
    }
}

fn parse_change<'a>(
    repository: &Repository,
    record: &'a [u8],
    records: &mut impl Iterator<Item = &'a [u8]>,
) -> Option<Change> {
    if let Some(path) = record.strip_prefix(b"? ") {
        return Some(Change {
            path: repository.relative(path)?,
            old_path: None,
            code: *b".?",
        });
    }
    let fields = match *record.first()? {
        b'1' => 9,
        b'2' => 10,
        b'u' => 11,
        _ => return None,
    };
    let old_path = if fields == 10 {
        records.next().and_then(|path| repository.relative(path))
    } else {
        None
    };
    let mut fields = record.splitn(fields, |byte| *byte == b' ');
    let kind = fields.next()?;
    let xy = fields.next()?;
    let code = if kind == b"u" {
        *b"UU"
    } else {
        xy.try_into().ok()?
    };
    let path = repository.relative(fields.last()?)?;
    Some(Change {
        path,
        old_path,
        code,
    })
}

fn status_label(code: u8) -> &'static str {
    match code {
        b'A' => "added",
        b'D' => "deleted",
        b'R' => "renamed",
        b'C' => "copied",
        b'T' => "type_changed",
        b'U' => "conflicted",
        b'?' => "untracked",
        _ => "modified",
    }
}

pub(super) fn status(root: &Path) -> Result<Value, IdeError> {
    let facts = facts(root, false)?;
    let mut staged = Vec::new();
    let mut worktree = Vec::new();
    for change in &facts.changed {
        for (index, list) in [(0, &mut staged), (1, &mut worktree)] {
            if change.code[index] == b'.' || index == 0 && change.code == *b"UU" {
                continue;
            }
            list.push(StatusFile {
                path: &change.path,
                old_path: change.old_path.as_deref(),
                status: status_label(change.code[index]),
                staged: index == 0,
            });
        }
    }
    let changelists: Vec<_> = [
        ("staged", "Staged", staged),
        ("worktree", "Working Tree", worktree),
    ]
    .into_iter()
    .filter(|(_, _, files)| !files.is_empty())
    .map(|(id, label, files)| json!({ "id": id, "label": label, "files": files }))
    .collect();
    Ok(
        json!({"branch": facts.branch, "ahead": facts.ahead, "behind": facts.behind, "changelists": changelists}),
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::daemon::transport::ide::tests::TempDir;

    #[test]
    fn git_endpoints_read_a_branch_ignored_paths_and_untracked_hunks() {
        let directory = TempDir::new();
        let root = directory.path();
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::create_dir_all(root.join(".git/refs/heads")).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/fixture\n").unwrap();
        fs::write(
            root.join(".git/config"),
            "[core]\nrepositoryformatversion = 0\n",
        )
        .unwrap();
        fs::write(root.join(".gitignore"), "*.tmp\n").unwrap();
        fs::create_dir_all(root.join("src/nested")).unwrap();
        fs::write(root.join("src/nested/source + file.rs"), "one\ntwo\n").unwrap();
        fs::write(root.join("src/file.tmp"), "ignored").unwrap();

        assert_eq!(metadata(root), (Some("fixture".to_owned()), false));
        let facts = facts(root, true).unwrap();
        assert_eq!(facts.labels["src/nested/source + file.rs"], "untracked");
        assert!(facts.ignored.contains("src/file.tmp"));
        let diff = diff(root, Some("group=tree")).unwrap();
        let group = diff["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|group| group["title"] == "src/nested")
            .unwrap();
        let file = &group["files"][0];
        assert_eq!(file["path"], "src/nested/source + file.rs");
        assert_eq!(file["additions"], 2);
        assert_eq!(file["hunks"][0]["old_start"], 0);
        assert_eq!(file["hunks"][0]["new_lines"], 2);
    }
}
