//! Bounded before/after observations for black-box tools.

use super::*;

/// Metadata snapshot of a single regular workspace file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotFileEntry {
    pub sha256: String,
    pub len: u64,
    pub text: Option<String>,
}

/// Bounded snapshot of regular files in a workspace for black-box tool delta detection.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceFileSnapshot {
    pub files: BTreeMap<String, SnapshotFileEntry>,
    pub truncated: bool,
}

/// Net file delta computed between two [`WorkspaceFileSnapshot`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotDelta {
    pub path: String,
    pub kind: FileChangeKind,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    pub before_text: Option<String>,
    pub after_text: Option<String>,
}

impl WorkspaceFileSnapshot {
    /// Walks `workdir` within strict file-count and byte budgets, never following symlinks
    /// and skipping `.git`, `target`, `targets`, `node_modules`, and `.kiana`.
    pub fn capture(workdir: &Path) -> Self {
        let root = canonical_or_owned(workdir);
        let mut snapshot = Self::default();
        let mut stack = vec![root.clone()];
        let mut total_bytes = 0u64;

        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                snapshot.truncated = true;
                continue;
            };
            for entry in entries {
                let Ok(entry) = entry else {
                    snapshot.truncated = true;
                    continue;
                };
                let name = entry.file_name();
                if is_ignored_snapshot_dir(&name) {
                    continue;
                }
                let path = entry.path();
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    snapshot.truncated = true;
                    continue;
                };
                if metadata.file_type().is_symlink() {
                    snapshot.truncated = true;
                    continue;
                }
                if metadata.is_dir() {
                    stack.push(path);
                    continue;
                }
                if !metadata.is_file() {
                    snapshot.truncated = true;
                    continue;
                }
                if snapshot.files.len() >= MAX_SNAPSHOT_FILES {
                    snapshot.truncated = true;
                    return snapshot;
                }
                let len = metadata.len();
                if len > MAX_SNAPSHOT_FILE_BYTES {
                    snapshot.truncated = true;
                    continue;
                }
                if total_bytes.saturating_add(len) > MAX_SNAPSHOT_TOTAL_BYTES {
                    snapshot.truncated = true;
                    continue;
                }
                let Ok(relative) = normalize_workspace_relative(&root, &path) else {
                    snapshot.truncated = true;
                    continue;
                };
                let Some(bytes) = bounded_read(&path, len) else {
                    snapshot.truncated = true;
                    continue;
                };
                total_bytes = total_bytes.saturating_add(bytes.len() as u64);
                let sha256 = sha256_hex(&bytes);
                let text = (bytes.len() <= MAX_TEXT_DIFF_BYTES && !bytes.contains(&0))
                    .then(|| String::from_utf8(bytes).ok())
                    .flatten();
                snapshot
                    .files
                    .insert(relative, SnapshotFileEntry { sha256, len, text });
            }
        }
        snapshot
    }

    /// Missing entries in a partial scan do not prove creation or deletion.
    /// Computes net `Create`, `Modify`, and `Delete` deltas between `self` (before) and `after`.
    pub fn diff_against(&self, after: &Self) -> Vec<SnapshotDelta> {
        let mut deltas = Vec::new();
        for (path, after_entry) in &after.files {
            match self.files.get(path) {
                None if self.truncated => {}
                None => deltas.push(SnapshotDelta {
                    path: path.clone(),
                    kind: FileChangeKind::Create,
                    before_sha256: None,
                    after_sha256: Some(after_entry.sha256.clone()),
                    before_text: None,
                    after_text: after_entry.text.clone(),
                }),
                Some(before_entry) if before_entry.sha256 != after_entry.sha256 => {
                    deltas.push(SnapshotDelta {
                        path: path.clone(),
                        kind: FileChangeKind::Modify,
                        before_sha256: Some(before_entry.sha256.clone()),
                        after_sha256: Some(after_entry.sha256.clone()),
                        before_text: before_entry.text.clone(),
                        after_text: after_entry.text.clone(),
                    });
                }
                Some(_) => {}
            }
        }
        for (path, before_entry) in &self.files {
            if !after.truncated && !after.files.contains_key(path) {
                deltas.push(SnapshotDelta {
                    path: path.clone(),
                    kind: FileChangeKind::Delete,
                    before_sha256: Some(before_entry.sha256.clone()),
                    after_sha256: None,
                    before_text: before_entry.text.clone(),
                    after_text: None,
                });
            }
        }
        deltas
    }
}

fn is_ignored_snapshot_dir(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    name.starts_with(crate::checkpoint::guarded::STAGE_PREFIX)
        || [".git", "target", "targets", "node_modules", ".kiana"]
            .iter()
            .any(|skip| name.eq_ignore_ascii_case(skip))
}

fn bounded_read(path: &Path, len: u64) -> Option<Vec<u8>> {
    use std::io::Read as _;
    let mut buf = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(len + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() as u64 == len).then_some(buf)
}
