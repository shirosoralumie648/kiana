//! Resolves the workspace repository and routes IDE Git commands through it.

mod blame;
mod commit;
mod diff;
mod hunk;
mod index;
mod status_output;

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
use status_output::git_output_with_diagnostics;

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
    submodule_scan_complete: bool,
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
    submodule: Option<[u8; 4]>,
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
    facts_with_submodules(root, read_ignored, false, false)
}

fn facts_with_submodules(
    root: &Path,
    read_ignored: bool,
    include_pointers: bool,
    scan_submodules: bool,
) -> Result<Facts, IdeError> {
    let Some(repository) = Repository::discover(root)? else {
        return Ok(Facts::default());
    };
    let ignored = if read_ignored {
        "--ignored=matching"
    } else {
        "--ignored=no"
    };
    let query = |submodules| {
        git_output_with_diagnostics(repository.command(&repository.directory).args([
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
            submodules,
            ignored,
            "--",
            ".",
        ]))
    };
    // An inaccessible submodule must not hide the parent's staged pointer.
    // The response marks internal scope unknown if the scan fails.
    let (output, complete) = if !include_pointers {
        (query("--ignore-submodules=all")?.0, false)
    } else if !scan_submodules {
        (query("--ignore-submodules=dirty")?.0, false)
    } else {
        match query("--ignore-submodules=none") {
            Ok((output, diagnostic)) => (output, !diagnostic),
            Err(error) if error.status() == StatusCode::BAD_REQUEST => {
                (query("--ignore-submodules=dirty")?.0, false)
            }
            Err(error) => return Err(error),
        }
    };
    let mut facts = parse_status(&repository, &output);
    facts.submodule_scan_complete = complete;
    Ok(facts)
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
            submodule: None,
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
    let sub = fields.next()?;
    let submodule = (sub.first() == Some(&b'S'))
        .then(|| sub.try_into().ok())
        .flatten();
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
        submodule,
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

pub(super) fn status(root: &Path, include_submodules: bool) -> Result<Value, IdeError> {
    let facts = facts_with_submodules(root, false, true, include_submodules)?;
    let mut submodules = Vec::new();
    if include_submodules && let Some(repository) = Repository::discover(root)? {
        let index = repository.run(&["ls-files", "--stage", "-z", "--full-name", "--", "."])?;
        for entry in index.split(|byte| *byte == 0) {
            let Some(path) = entry
                .strip_prefix(b"160000 ")
                .and_then(|entry| {
                    entry
                        .iter()
                        .position(|byte| *byte == b'\t')
                        .map(|i| (&entry[..i], &entry[i + 1..]))
                })
                .and_then(|(_, path)| repository.relative(path))
            else {
                continue;
            };
            if submodules.iter().any(|item: &Value| item["path"] == path) {
                continue;
            }
            let change = facts.changed.iter().find(|change| change.path == path);
            let flags = change.and_then(|change| change.submodule);
            let pointer_changed = flags.is_some_and(|f| f[1] == b'C')
                || change.is_some_and(|change| change.code[0] != b'.');
            let sub_path = root.join(&path);
            let initialized = sub_path
                .canonicalize()
                .ok()
                .filter(|actual| *actual == sub_path)
                .and_then(|_| Directory::pin(&sub_path).ok())
                .and_then(|directory| git_text(&directory, &["rev-parse", "--show-toplevel"]))
                .and_then(|top| Path::new(&top).canonicalize().ok())
                .is_some_and(|top| top == sub_path);
            let scope = if facts.submodule_scan_complete && initialized {
                "checked"
            } else {
                "unknown"
            };
            submodules.push(json!({"path": path, "pointer_changed": pointer_changed, "tracked_modified": flags.is_some_and(|f| f[2] == b'M'), "untracked": flags.is_some_and(|f| f[3] == b'U'), "scope": scope}));
        }
    }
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
    let mut result = json!({"branch": facts.branch, "ahead": facts.ahead, "behind": facts.behind, "changelists": changelists});
    if include_submodules {
        result["submodules"] = json!(submodules);
    }
    Ok(result)
}

#[cfg(test)]
mod tests;
