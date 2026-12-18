//! Legacy aliases predate per-session Work storage IDs. Their ledger carries no
//! project identity, so never attach it when transcripts disagree on the owner.
use super::headers::read_header;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) const LEGACY_CONFLICT: &str = "Ambiguous legacy Work owner: this session ID occurs in multiple projects. Work is disabled for this session. Start a new session to use Work.";

// SessionManager generates lowercase UUIDv7 IDs, falling back to UUIDv4.
// These IDs are already globally unique and must not cause a history scan.
fn generated_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, byte)| match i {
            8 | 13 | 18 | 23 => byte == b'-',
            14 => matches!(byte, b'4' | b'7'),
            19 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
            _ => byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'),
        })
}

fn observe(owners: &mut BTreeMap<String, BTreeSet<String>>, header: &Value) {
    if header.get("workStorageId").is_some() {
        return;
    }
    if let Some(id) = header["id"].as_str()
        && let Some(projects) = owners.get_mut(id)
        && let Some(cwd) = header["cwd"].as_str().filter(|cwd| !cwd.is_empty())
    {
        projects.insert(kiana_core::paths::resolve_path(
            cwd,
            cwd,
            &Default::default(),
        ));
    }
}

fn entries(dir: &Path) -> io::Result<impl Iterator<Item = io::Result<fs::DirEntry>>> {
    match fs::read_dir(dir) {
        Ok(read) => Ok(Some(read).into_iter().flatten()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            Ok(None::<fs::ReadDir>.into_iter().flatten())
        }
        Err(err) => Err(err),
    }
}

/// Inspect each accessible transcript directory at most once per request,
/// including the parent of an explicitly selected file outside the normal tree.
pub(crate) fn ambiguous_owners<'a>(
    agent: &Path,
    extra_dirs: impl IntoIterator<Item = &'a Path>,
    selected: impl IntoIterator<Item = (&'a str, &'a Value, Option<&'a Path>)>,
) -> io::Result<BTreeSet<String>> {
    let mut owners = BTreeMap::new();
    let mut dirs = BTreeSet::<PathBuf>::new();
    for (id, header, transcript) in selected {
        if header.get("workStorageId").is_some() || generated_id(id) {
            continue;
        }
        owners.entry(id.to_owned()).or_default();
        observe(&mut owners, header);
        if let Some(dir) = transcript.and_then(Path::parent) {
            dirs.insert(dir.to_owned());
        }
    }
    if owners.is_empty() {
        return Ok(BTreeSet::new());
    }
    dirs.extend(
        extra_dirs
            .into_iter()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(Path::to_owned),
    );
    for entry in entries(&agent.join("sessions"))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            dirs.insert(entry.path());
        }
    }
    for dir in dirs {
        for entry in entries(&dir)? {
            let entry = entry?;
            if entry.path().extension().is_some_and(|ext| ext == "jsonl")
                && entry.file_type()?.is_file()
                && let Ok(header) = read_header(&entry.path())
            {
                observe(&mut owners, &header);
            }
        }
    }
    Ok(owners
        .into_iter()
        .filter_map(|(id, projects)| (projects.len() > 1).then_some(id))
        .collect())
}
