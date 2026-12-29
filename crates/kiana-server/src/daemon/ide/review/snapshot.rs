//! Bounded Space scans and exact file states for review.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, Permissions};
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

use super::super::{IdeError, files, git, paths};

const MAX_FILES: usize = 20_000;
const MAX_DEPTH: usize = 64;
const CONTENT_BUDGET: usize = 32 * 1024 * 1024;
const SCAN_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) files: BTreeMap<String, State>,
    pub(super) preexisting: BTreeMap<String, &'static str>,
    pub(super) incomplete: bool,
    missing: BTreeSet<String>,
    failed: BTreeSet<String>,
    pub(super) git: bool,
    pub(super) git_status: git::ReviewStatus,
    pub(super) unsupported: BTreeSet<String>,
}

impl Snapshot {
    pub(super) fn known(&self, path: &str) -> bool {
        !self.failed.contains(path)
            && (self.files.contains_key(path)
                || self.unsupported.contains(path)
                || self.missing.contains(path)
                || !self.incomplete)
    }
}

#[derive(Clone)]
pub(super) struct State {
    pub(super) etag: String,
    pub(super) bytes: Option<Vec<u8>>,
    pub(super) permissions: Permissions,
}

impl State {
    pub(super) fn kind(&self) -> &'static str {
        match self.bytes.as_deref() {
            Some(bytes) if !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() => "text",
            Some(_) => "binary",
            None => "large",
        }
    }
}

pub(super) fn scan(root: &Path, baseline: Option<&Snapshot>) -> Result<Snapshot, IdeError> {
    let mut snapshot = Snapshot::default();
    let paths = match git::review_paths(root)? {
        Some(paths) => {
            snapshot.git = true;
            let facts = git::facts(root, false)?;
            snapshot.git_status = facts.review_signatures();
            snapshot.preexisting = facts.labels;
            paths
        }
        None => {
            let mut paths = BTreeSet::new();
            walk(root, root, &mut paths, &mut snapshot.incomplete, 0)?;
            paths
        }
    };
    snapshot.incomplete |= paths.len() > MAX_FILES;
    let mut paths = paths;
    if let Some(baseline) = baseline {
        paths.extend(baseline.files.keys().cloned());
        paths.extend(baseline.unsupported.iter().cloned());
    }
    snapshot.incomplete |= paths.len() > MAX_FILES;
    let mut budget = CONTENT_BUDGET;
    let mut read_budget = SCAN_BYTES;
    for path in paths.into_iter().take(MAX_FILES) {
        match read(root, &path, &mut budget, &mut read_budget) {
            Ok(Some(state)) => {
                snapshot.files.insert(path, state);
            }
            Ok(None) => {
                snapshot.missing.insert(path);
            }
            Err(error) if error.body["code"] == "E_REVIEW_FILE_KIND" => {
                snapshot.unsupported.insert(path);
            }
            Err(_) => {
                snapshot.incomplete = true;
                snapshot.failed.insert(path);
            }
        }
    }
    Ok(snapshot)
}

fn walk(
    root: &Path,
    directory: &Path,
    files: &mut BTreeSet<String>,
    incomplete: &mut bool,
    depth: usize,
) -> Result<(), IdeError> {
    if depth >= MAX_DEPTH || files.len() >= MAX_FILES {
        *incomplete = true;
        return Ok(());
    }
    let pinned = paths::Directory::pin(directory)?;
    for entry in fs::read_dir(pinned.path())? {
        if files.len() >= MAX_FILES {
            *incomplete = true;
            break;
        }
        let entry = entry?;
        let name = entry.file_name();
        if paths::is_git_metadata(&name) {
            continue;
        }
        let target = directory.join(&name);
        let entry_type = entry.file_type()?;
        if entry_type.is_dir() {
            walk(root, &target, files, incomplete, depth + 1)?;
        } else if entry_type.is_file() || entry_type.is_symlink() {
            let relative = target.strip_prefix(root).map_err(|_| IdeError::outside())?;
            if relative.to_str().is_none() {
                *incomplete = true;
                continue;
            }
            files.insert(paths::wire_path(relative));
        }
    }
    Ok(())
}

fn read(
    root: &Path,
    path: &str,
    budget: &mut usize,
    read_budget: &mut u64,
) -> Result<Option<State>, IdeError> {
    let relative = files::file_path(path)?;
    let target = root.join(relative);
    let (_parent, entry) = match paths::Directory::entry(&target) {
        Ok(anchored) => anchored,
        Err(error) if error.status == hyper::StatusCode::NOT_FOUND => return Ok(None),
        Err(error) => return Err(error),
    };
    match entry.symlink_metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(IdeError::new(
                hyper::StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "E_REVIEW_FILE_KIND",
                "Only regular workspace files have content snapshots",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let file = files::open_regular(&entry)?;
    let metadata = file.metadata()?;
    let size = metadata.len();
    if size > *read_budget {
        return Err(IdeError::invalid(
            "Workspace review scan size limit reached",
        ));
    }
    let mut file = file.take(size + 1);
    let mut digest = Sha256::new();
    let bytes = if size <= files::MAX_PREVIEW.min(*budget) as u64 {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        digest.update(&bytes);
        *budget -= bytes.len().min(*budget);
        Some(bytes)
    } else {
        let mut buffer = [0; 32 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        None
    };
    if file.limit() != 1 {
        return Err(IdeError::invalid(
            "Workspace file changed during the review scan",
        ));
    }
    *read_budget -= size;
    Ok(Some(State {
        etag: format!("sha256:{}", hex::encode(digest.finalize())),
        bytes,
        permissions: metadata.permissions(),
    }))
}

#[cfg(test)]
mod tests {
    use super::Snapshot;

    #[test]
    fn failed_and_unchecked_paths_are_unknown_but_confirmed_missing_is_known() {
        let mut snapshot = Snapshot::default();
        snapshot.failed.insert("failed".into());
        snapshot.missing.insert("missing".into());
        snapshot.incomplete = true;
        assert!(!snapshot.known("failed"));
        assert!(!snapshot.known("unchecked"));
        assert!(snapshot.known("missing"));
        snapshot.incomplete = false;
        assert!(!snapshot.known("failed"));
        assert!(snapshot.known("unchecked"));
    }
}
