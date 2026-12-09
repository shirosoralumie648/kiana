//! Checks selected commit inputs for sensitive material before publication.

use std::io::{self, Read};

use hyper::StatusCode;
use kiana_core::artifact_store::redact_secrets;
use serde::Serialize;
use serde_json::json;

use super::super::super::{IdeError, files, paths::Directory};
use super::super::{MAX_GIT_OUTPUT, Repository, git_failed, object_id};
use super::SelectedFile;

const MAX_LOCATIONS: usize = 100;

#[derive(Serialize)]
struct Location {
    path: String,
    line: usize,
}

pub(super) fn check_sources(
    message: &str,
    selected: &[SelectedFile],
    worktree: &[&SelectedFile],
) -> Result<(), IdeError> {
    let mut locations = Vec::new();
    scan("<commit-message>", message, &mut locations);
    for file in selected {
        if locations.len() >= MAX_LOCATIONS {
            break;
        }
        let (path, sensitive) = redact_secrets(&file.path);
        if sensitive {
            locations.push(Location { path, line: 1 });
        }
    }
    reject(locations)?;
    let mut locations = Vec::new();
    for file in worktree {
        if locations.len() >= MAX_LOCATIONS {
            break;
        }
        let (_directory, target) = Directory::entry(&file.target)?;
        match target.symlink_metadata() {
            Ok(_) => {
                let source = files::open_regular(&target)?;
                let mut bytes = Vec::new();
                source.take(MAX_GIT_OUTPUT + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > MAX_GIT_OUTPUT {
                    return Err(IdeError::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "E_FILE_TOO_LARGE",
                        "File exceeds the Secret Shield scan limit",
                    ));
                }
                scan(&file.path, &decode(&bytes), &mut locations);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    reject(locations)
}

pub(super) fn check_blobs(
    repository: &Repository,
    files: &[SelectedFile],
    staged: &[Vec<u8>],
) -> Result<(), IdeError> {
    let mut locations = Vec::new();
    for (file, stage) in files.iter().zip(staged) {
        if stage.is_empty() {
            continue;
        }
        let stage = std::str::from_utf8(stage).map_err(|_| git_failed())?;
        let (metadata, path) = stage
            .strip_suffix('\0')
            .and_then(|entry| entry.split_once('\t'))
            .ok_or_else(git_failed)?;
        let mut parts = metadata.split_ascii_whitespace();
        let mode = parts.next();
        let sha = parts
            .next()
            .filter(|sha| object_id(sha))
            .ok_or_else(git_failed)?;
        if !matches!(mode, Some("100644" | "100755"))
            || parts.next() != Some("0")
            || path != file.repository_path
        {
            return Err(IdeError::invalid("Git commits require regular file paths"));
        }
        let blob = repository.run(&["cat-file", "blob", sha])?;
        scan(&file.path, &decode(&blob), &mut locations);
        if locations.len() >= MAX_LOCATIONS {
            break;
        }
    }
    reject(locations)
}

fn decode(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    type ReadCodeUnit = fn([u8; 2]) -> u16;
    let (bytes, read_code_unit): (&[u8], ReadCodeUnit) =
        if let Some(bytes) = bytes.strip_prefix(&[0xff, 0xfe]) {
            (bytes, u16::from_le_bytes)
        } else if let Some(bytes) = bytes.strip_prefix(&[0xfe, 0xff]) {
            (bytes, u16::from_be_bytes)
        } else {
            return String::from_utf8_lossy(bytes);
        };
    let units: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(read_code_unit)
        .collect();
    String::from_utf16_lossy(&units).into()
}

fn scan(path: &str, mut text: &str, locations: &mut Vec<Location>) {
    let mut line = 1;
    while locations.len() < MAX_LOCATIONS {
        let (redacted, changed) = redact_secrets(text);
        if !changed {
            break;
        }
        // The earliest change gives the match's first line even for a PEM block
        // or credential assignment spanning lines. Report each affected start line once.
        let start = text
            .bytes()
            .zip(redacted.bytes())
            .take_while(|(left, right)| left == right)
            .count();
        let skipped = text.as_bytes()[..start]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count();
        line += skipped;
        locations.push(Location {
            path: path.to_owned(),
            line,
        });
        let Some(next) = text.as_bytes()[start..]
            .iter()
            .position(|byte| *byte == b'\n')
        else {
            break;
        };
        text = &text[start + next + 1..];
        line += 1;
    }
}

fn reject(locations: Vec<Location>) -> Result<(), IdeError> {
    if locations.is_empty() {
        Ok(())
    } else {
        Err(IdeError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            body: json!({ "code": "E_SECRET_DETECTED", "locations": locations }),
        })
    }
}
