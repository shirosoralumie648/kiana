//! Returns workspace search matches and line spans for IDE clients.

mod fallback;
mod pattern;

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use hyper::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::daemon::{has_query_param, query_param};

use super::paths::{Directory, relative_path, resolve, wire_path};
use super::{IdeError, required_query};

const DEFAULT_LIMIT: usize = 500;
const MAX_PATTERN_BYTES: usize = 4096;
const MAX_EVENT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

struct SearchQuery {
    q: String,
    regex: bool,
    case_sensitive: bool,
    glob: String,
    limit: usize,
}

#[derive(Serialize)]
struct FileMatches {
    path: String,
    matches: Vec<LineMatch>,
}

#[derive(Serialize)]
struct LineMatch {
    line: usize,
    col: usize,
    preview: String,
    submatches: Vec<Span>,
}

#[derive(Deserialize, Serialize)]
struct Span {
    start: usize,
    end: usize,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RgEvent {
    Match {
        data: RgMatch,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct RgMatch {
    path: RgText,
    lines: RgText,
    line_number: usize,
    submatches: Vec<Span>,
}

#[derive(Deserialize)]
struct RgText {
    text: Option<String>,
}

pub(super) fn search(root: &Path, query: Option<&str>) -> Result<Value, IdeError> {
    let query = SearchQuery::parse(query)?;
    let glob = (!query.glob.is_empty())
        .then(|| pattern::glob(&query.glob, false))
        .transpose()?;
    let path_matches = |path: &str| glob.as_ref().is_none_or(|matches| matches(path));
    let mut files = BTreeMap::<String, Vec<LineMatch>>::new();
    let mut remaining = query.limit;
    let mut size = 0usize;
    let mut collect = |path: String, row: LineMatch| {
        size = size.saturating_add(path.len() + row.preview.len() + 32 * row.submatches.len() + 64);
        if size > MAX_RESPONSE_BYTES {
            return Err(response_limit());
        }
        files.entry(path).or_default().push(row);
        remaining -= 1;
        Ok(remaining > 0)
    };
    if !run_rg(root, &query, false, |path, hit| {
        if !path_matches(&path) {
            return Ok(true);
        }
        match hit.into_line() {
            Some(row) => collect(path, row),
            None => Ok(true),
        }
    })? {
        fallback::search(root, &query, path_matches, collect)?;
    }
    Ok(json!(
        files
            .into_iter()
            .map(|(path, matches)| FileMatches { path, matches })
            .collect::<Vec<_>>()
    ))
}

pub(super) fn matching_files(
    root: &Path,
    q: &str,
    maximum: usize,
) -> Result<BTreeSet<PathBuf>, IdeError> {
    let query = SearchQuery {
        q: q.to_owned(),
        regex: false,
        case_sensitive: true,
        glob: String::new(),
        limit: maximum,
    };
    let mut paths = BTreeSet::new();
    let mut collect = |path: String| {
        paths.insert(relative_path(&path)?);
        if paths.len() > maximum {
            return Err(IdeError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "E_REPLACE_LIMIT",
                "Too many matches to replace in one transaction",
            ));
        }
        Ok(true)
    };
    if !run_rg(root, &query, true, |path, _| collect(path))? {
        fallback::matching_files(root, q, collect)?;
    }
    Ok(paths)
}

impl SearchQuery {
    fn parse(query: Option<&str>) -> Result<Self, IdeError> {
        let q = required_query(query, "q")?;
        let glob = optional_query(query, "glob")?.unwrap_or_default();
        if [q.as_str(), glob.as_str()]
            .iter()
            .any(|value| value.len() > MAX_PATTERN_BYTES || value.contains('\0'))
        {
            return Err(IdeError::invalid(
                "Search pattern exceeds the supported size or contains NUL",
            ));
        }
        if q.contains('\n') {
            return Err(IdeError::invalid("Search requires a single-line query"));
        }
        let limit = optional_query(query, "limit")?
            .map_or(Ok(DEFAULT_LIMIT), |value| value.parse::<usize>())
            .ok()
            .filter(|limit| *limit > 0)
            .ok_or_else(|| IdeError::invalid("Search limit must be a positive integer"))?;
        Ok(Self {
            q,
            regex: bool_query(query, "regex")?,
            case_sensitive: bool_query(query, "case")?,
            glob,
            limit,
        })
    }
}

fn optional_query(query: Option<&str>, name: &str) -> Result<Option<String>, IdeError> {
    let value = query_param(query, name);
    if value.is_none() && has_query_param(query, name) {
        return Err(IdeError::invalid("Duplicate search query parameter"));
    }
    Ok(value)
}

fn bool_query(query: Option<&str>, name: &str) -> Result<bool, IdeError> {
    match optional_query(query, name)?.as_deref() {
        None | Some("false") => Ok(false),
        Some("true") => Ok(true),
        _ => Err(IdeError::invalid(
            "Search options regex and case must be true or false",
        )),
    }
}

impl RgMatch {
    fn into_line(self) -> Option<LineMatch> {
        let mut preview = self.lines.text?;
        let end = preview
            .strip_suffix('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line).len());
        if let Some(end) = end {
            preview.truncate(end);
        }
        let mut submatches = self.submatches;
        submatches.retain(|span| span.start <= span.end && span.end <= preview.len());
        Some(LineMatch {
            line: self.line_number,
            col: submatches.first()?.start + 1,
            preview,
            submatches,
        })
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "rg 搜索子进程需保留参数与流式输出/取消语义"
)]
fn run_rg(
    root: &Path,
    query: &SearchQuery,
    paths_only: bool,
    mut collect: impl FnMut(String, RgMatch) -> Result<bool, IdeError>,
) -> Result<bool, IdeError> {
    let directory = Directory::pin(root)?;
    let path = env::var_os("PATH");
    let name = if cfg!(windows) { "rg.exe" } else { "rg" };
    let Some(binary) = path
        .as_deref()
        .into_iter()
        .flat_map(env::split_paths)
        .filter(|path| path.is_absolute())
        .map(|path| path.join(name))
        .find(|path| path.is_file())
    else {
        return Ok(false);
    };
    let mut command = Command::new(binary);
    command
        .current_dir(directory.path())
        .env_clear()
        .args([
            "--json",
            "--no-config",
            "--no-require-git",
            "--sort",
            "path",
        ])
        .arg(if query.case_sensitive {
            "--case-sensitive"
        } else {
            "--ignore-case"
        })
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if !query.regex {
        command.arg("--fixed-strings");
    }
    if paths_only {
        command.arg("--max-count=1");
        if query.q.contains('\n') {
            command.arg("--multiline");
        }
    } else {
        command.arg("--crlf");
    }
    #[cfg(windows)]
    for key in ["SystemRoot", "WINDIR"] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = match command.args(["--", &query.q, "."]).spawn() {
        Ok(child) => child,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error.into()),
    };
    let mut reader = BufReader::new(child.stdout.take().expect("piped ripgrep output"));
    let mut buffer = Vec::new();
    let result = loop {
        buffer.clear();
        match (&mut reader)
            .take(MAX_EVENT_BYTES + 1)
            .read_until(b'\n', &mut buffer)
        {
            Ok(0) => break Ok(true),
            Ok(size) if size as u64 <= MAX_EVENT_BYTES => {}
            Ok(_) => break Err(response_limit()),
            Err(error) => break Err(error.into()),
        }
        if let Ok(RgEvent::Match { data }) = serde_json::from_slice(&buffer)
            && let Some(path) = data
                .path
                .text
                .as_deref()
                .and_then(|path| checked_path(root, path))
        {
            match collect(path, data) {
                Ok(true) => {}
                stop => break stop,
            }
        }
    };
    if !matches!(result, Ok(true)) {
        let _ = child.kill();
        let _ = child.wait();
        return result.map(|_| true);
    }
    match child.wait()?.code() {
        Some(0 | 1) => Ok(true),
        _ => Err(IdeError::invalid(
            "Ripgrep could not execute this workspace search",
        )),
    }
}

fn checked_path(root: &Path, path: &str) -> Option<String> {
    #[cfg(windows)]
    let normalized = path.replace('\\', "/");
    #[cfg(windows)]
    let path = normalized.as_str();
    let relative = relative_path(path).ok()?;
    let target = resolve(root, &relative, false).ok()?;
    if target != root.join(&relative) || !target.symlink_metadata().ok()?.is_file() {
        return None;
    }
    Some(wire_path(&relative))
}

fn response_limit() -> IdeError {
    IdeError::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "E_SEARCH_OUTPUT_LIMIT",
        "Workspace search output exceeds the response limit",
    )
}

#[cfg(test)]
mod tests;
