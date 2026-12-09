use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use super::{BoxError, RECLAIM_SUFFIX, file_durability};
use crate::storage::JsonValue;

#[derive(Debug, thiserror::Error)]
#[error("JSONL {action} failed: {cause}")]
struct FileError {
    action: String,
    #[source]
    cause: io::Error,
}

pub(super) fn file_error(action: impl Into<String>, cause: io::Error) -> BoxError {
    Box::new(FileError {
        action: action.into(),
        cause,
    })
}

pub(super) fn sync_directory(directory: &Path) -> Result<(), BoxError> {
    file_durability::sync_directory(directory)
        .map_err(|error| file_error("parent directory sync", error))
}

pub(super) struct ParsedFile<T> {
    pub(super) lines: Vec<ParsedLine<T>>,
    pub(super) tail: Option<usize>,
}

pub(super) struct ParsedLine<T> {
    pub(super) start: usize,
    pub(super) value: T,
}

pub(super) fn read_lines<T>(
    path: &Path,
    name: &str,
    parse: impl Fn(JsonValue, &str) -> Result<T, BoxError>,
) -> Result<ParsedFile<T>, BoxError> {
    let bytes = match require_regular_file(path).and_then(|_| fs::read(path)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(file_error(format!("read of {name}"), error)),
    };
    let mut result = ParsedFile {
        lines: Vec::new(),
        tail: None,
    };
    let mut first_malformed: Option<BoxError> = None;
    let mut start = 0;
    for (index, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let Some(line) = line.strip_suffix(b"\n") else {
            result.tail.get_or_insert(start);
            break;
        };
        let description = format!("{name} line {}", index + 1);
        match parse_line(line, &description) {
            Ok(value) => {
                if let Some(error) = first_malformed {
                    return Err(error);
                }
                let value = parse(value, &description)?;
                result.lines.push(ParsedLine { start, value });
            }
            Err(error) => {
                first_malformed.get_or_insert(error);
                result.tail.get_or_insert(start);
            }
        }
        start += line.len() + 1;
    }
    Ok(result)
}

fn require_regular_file(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_file() && !file_durability::is_path_link(&metadata) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a regular file",
        ))
    }
}

fn parse_line(line: &[u8], description: &str) -> Result<JsonValue, BoxError> {
    let text = std::str::from_utf8(line)
        .map_err(|_| format!("Invalid UTF-8 in complete {description}"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    kiana_json::js_parse::parse(text)
        .map_err(|_| format!("Malformed complete {description}").into())
}

pub(super) fn truncate(path: &Path, name: &str, offset: usize) -> Result<(), BoxError> {
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| {
            file.set_len(offset as u64)?;
            file.sync_all()
        })
        .map_err(|error| file_error(format!("tail truncation of {name}"), error))
}

pub(super) fn append(path: &Path, line: &str, fsync: bool) -> Result<bool, BoxError> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut options = OpenOptions::new();
    options.append(true);
    let (mut file, created) = match options.clone().create_new(true).open(path) {
        Ok(file) => (file, true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let file = require_regular_file(path)
                .and_then(|_| options.open(path))
                .map_err(|error| file_error(format!("append to {name}"), error))?;
            (file, false)
        }
        Err(error) => return Err(file_error(format!("append to {name}"), error)),
    };
    file.write_all(line.as_bytes())
        .map_err(|error| file_error(format!("append to {name}"), error))?;
    if fsync {
        file.sync_all()
            .map_err(|error| file_error(format!("flush of {name}"), error))?;
    }
    Ok(created)
}

pub(super) fn sync_file(path: &Path) -> io::Result<()> {
    OpenOptions::new().write(true).open(path)?.sync_all()
}

pub(super) fn replace(directory: &Path, name: &str, content: &str, fsync: bool) -> io::Result<()> {
    let path = directory.join(name);
    if content.is_empty() {
        match fs::remove_file(path) {
            Ok(()) => return file_durability::sync_directory(directory),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    let temporary = directory.join(format!("{name}{RECLAIM_SUFFIX}"));
    // A failed recovery can leave its own staging file behind.
    match fs::remove_file(&temporary) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    file.write_all(content.as_bytes())?;
    if fsync {
        file.sync_all()?;
    }
    drop(file);
    let result = file_durability::replace_file(&temporary, &path);
    let synced = file_durability::sync_directory(directory);
    result.and(synced)
}
