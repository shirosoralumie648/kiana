//! Searches matching workspace files when the external search command is unavailable.

use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use super::super::files::open_regular;
use super::super::paths::{Directory, relative_path, wire_path};
use super::pattern::{self, PathMatcher};
use super::{IdeError, LineMatch, MAX_EVENT_BYTES, SearchQuery, response_limit};

const MAX_IGNORE_BYTES: u64 = 256 * 1024;

struct IgnoreRule {
    directory: PathBuf,
    directories_only: bool,
    ignored: bool,
    matches: PathMatcher,
}

pub(super) fn search(
    root: &Path,
    query: &SearchQuery,
    path_matches: impl Fn(&str) -> bool,
    mut collect: impl FnMut(String, LineMatch) -> Result<bool, IdeError>,
) -> Result<(), IdeError> {
    let matches = pattern::content(&query.q, query.regex, query.case_sensitive)?;
    walk(root, Path::new(""), &mut Vec::new(), &mut |path, file| {
        if !path_matches(path) {
            return Ok(true);
        }
        let mut reader = BufReader::new(open_regular(file)?);
        let mut bytes = Vec::new();
        let mut line_number = 0usize;
        loop {
            bytes.clear();
            let size = (&mut reader)
                .take(MAX_EVENT_BYTES + 1)
                .read_until(b'\n', &mut bytes)?;
            if size == 0 || bytes.contains(&0) {
                break;
            }
            if size as u64 > MAX_EVENT_BYTES {
                return Err(response_limit());
            }
            line_number += 1;
            let Ok(line) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let line = line
                .strip_suffix('\n')
                .map(|line| line.strip_suffix('\r').unwrap_or(line))
                .unwrap_or(line);
            let submatches = matches(line)?;
            if let Some(first) = submatches.first()
                && !collect(
                    path.to_owned(),
                    LineMatch {
                        line: line_number,
                        col: first.start + 1,
                        preview: line.to_owned(),
                        submatches,
                    },
                )?
            {
                return Ok(false);
            }
        }
        Ok(true)
    })?;
    Ok(())
}

pub(super) fn matching_files(
    root: &Path,
    q: &str,
    mut collect: impl FnMut(String) -> Result<bool, IdeError>,
) -> Result<(), IdeError> {
    walk(root, Path::new(""), &mut Vec::new(), &mut |path, file| {
        if file_matches(file, q)? {
            return collect(path.to_owned());
        }
        Ok(true)
    })?;
    Ok(())
}

fn walk(
    root: &Path,
    relative: &Path,
    rules: &mut Vec<IgnoreRule>,
    visit: &mut impl FnMut(&str, &Path) -> Result<bool, IdeError>,
) -> Result<bool, IdeError> {
    let directory = Directory::pin(&root.join(relative))?;
    let inherited = rules.len();
    for name in [".gitignore", ".ignore"] {
        add_rules(&directory.path().join(name), relative, rules)?;
    }
    let mut entries = fs::read_dir(directory.path())?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_unstable_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') || relative_path(name).is_err() {
            continue;
        }
        let relative = relative.join(name);
        let kind = entry.file_type()?;
        if rules
            .iter()
            .rev()
            .find(|rule| rule.applies(&relative, kind.is_dir()))
            .is_some_and(|rule| rule.ignored)
        {
            continue;
        }
        let keep_going = if kind.is_dir() {
            walk(root, &relative, rules, visit)?
        } else if kind.is_file() {
            visit(&wire_path(&relative), &entry.path())?
        } else {
            true
        };
        if !keep_going {
            return Ok(false);
        }
    }
    rules.truncate(inherited);
    Ok(true)
}

impl IgnoreRule {
    fn applies(&self, path: &Path, is_dir: bool) -> bool {
        (!self.directories_only || is_dir)
            && path
                .strip_prefix(&self.directory)
                .is_ok_and(|path| (self.matches)(&wire_path(path)))
    }
}

fn add_rules(file: &Path, directory: &Path, rules: &mut Vec<IgnoreRule>) -> Result<(), IdeError> {
    match file.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let mut contents = Vec::new();
    open_regular(file)?
        .take(MAX_IGNORE_BYTES + 1)
        .read_to_end(&mut contents)?;
    if contents.len() as u64 > MAX_IGNORE_BYTES {
        return Err(IdeError::invalid(
            "A workspace ignore file exceeds the supported size",
        ));
    }
    let contents = String::from_utf8_lossy(&contents);
    for raw in contents
        .strip_prefix('\u{feff}')
        .unwrap_or(&contents)
        .lines()
    {
        let line = trim_unescaped_spaces(raw);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (line, ignored) = line
            .strip_prefix('!')
            .map_or((line, true), |line| (line, false));
        let directories_only = line.ends_with('/');
        let line = line.strip_suffix('/').unwrap_or(line);
        if !line.is_empty()
            && let Ok(matches) = pattern::glob(line, true)
        {
            rules.push(IgnoreRule {
                directory: directory.to_path_buf(),
                directories_only,
                ignored,
                matches,
            });
        }
    }
    Ok(())
}

fn trim_unescaped_spaces(mut line: &str) -> &str {
    while let Some(prefix) = line.strip_suffix(' ') {
        if prefix
            .bytes()
            .rev()
            .take_while(|byte| *byte == b'\\')
            .count()
            % 2
            == 1
        {
            break;
        }
        line = prefix;
    }
    line
}

fn file_matches(file: &Path, query: &str) -> Result<bool, IdeError> {
    let mut reader = BufReader::new(open_regular(file)?);
    let mut window = Vec::with_capacity(query.len() + reader.capacity());
    let mut matched = false;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok(matched);
        }
        if chunk.contains(&0) {
            return Ok(false);
        }
        let size = chunk.len();
        if !matched {
            window.extend_from_slice(chunk);
            matched = String::from_utf8_lossy(&window).contains(query);
            let processed = window.len().saturating_sub(query.len() - 1);
            window.copy_within(processed.., 0);
            window.truncate(window.len() - processed);
        }
        reader.consume(size);
    }
}
