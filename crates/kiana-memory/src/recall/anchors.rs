use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

use crate::config::ScopePaths;
use crate::entry::{
    MAX_REFERENCES, MemoryEntry, MemoryReference, MemoryReferenceLocator, MemoryVolatility,
    REFERENCE_VERSION, ReferenceRequest, ReferenceTarget, content_digest, digest_hex,
    is_reference_path, is_symbol,
};
use crate::error::{MemoryError, MemoryResult};
use crate::store::Manifest;

const MAX_ANCHOR_FILE_BYTES: u64 = 1024 * 1024;

/// Returns whether the entry requires live verification. Missing observations
/// count as unverifiable whenever an expected HEAD or file digest is recorded.
pub fn check_state_anchors(
    entry: &MemoryEntry,
    current_git_head: Option<&str>,
    current_file_shas: &BTreeMap<String, String>,
) -> bool {
    entry.state_anchors.as_ref().is_some_and(|anchors| {
        anchors.git_head.as_ref().is_some_and(|expected| {
            current_git_head.is_none_or(|observed| !expected.eq_ignore_ascii_case(observed))
        }) || anchors.file_sha256s.iter().any(|(path, expected)| {
            current_file_shas
                .get(path)
                .is_none_or(|observed| !expected.eq_ignore_ascii_case(observed))
        })
    })
}

pub(super) struct AnchorState {
    workspace: Option<PathBuf>,
    fingerprint: OnceLock<Option<String>>,
    head: OnceLock<Option<String>>,
    file_shas: BTreeMap<String, String>,
    source_files: BTreeMap<String, Option<String>>,
}

impl AnchorState {
    pub(super) fn new(
        workspace: Option<&Path>,
        fingerprint: Option<&str>,
        manifest: &Manifest,
    ) -> Self {
        let workspace = workspace
            .map(Path::to_path_buf)
            .or_else(|| project_workspace(manifest));
        let fingerprint = fingerprint.map_or_else(OnceLock::new, |value| {
            OnceLock::from(Some(value.to_owned()))
        });
        Self {
            workspace,
            fingerprint,
            head: OnceLock::new(),
            file_shas: BTreeMap::new(),
            source_files: BTreeMap::new(),
        }
    }

    pub(super) fn verification_tool(&mut self, entry: &MemoryEntry) -> Option<String> {
        if !entry.references.is_empty() {
            return (!self.references_match(entry)).then(|| "a live code check".to_owned());
        }
        if entry.volatility == MemoryVolatility::Volatile && entry.state_anchors.is_none() {
            return Some("a live state check".to_owned());
        }
        let anchors = entry.state_anchors.as_ref()?;
        let root = self.workspace.as_deref();
        let head = if anchors.git_head.is_some() {
            self.head.get_or_init(|| root.and_then(git_head)).as_deref()
        } else {
            None
        };
        if let Some(root) = root {
            for path in anchors.file_sha256s.keys() {
                if !self.file_shas.contains_key(path)
                    && let Some(sha) = file_sha256(root, Path::new(path))
                {
                    self.file_shas.insert(path.clone(), sha);
                }
            }
        }
        check_state_anchors(entry, head, &self.file_shas).then(|| {
            anchors
                .verify_tool
                .as_deref()
                .map(str::trim)
                .filter(|tool| {
                    !tool.is_empty()
                        && tool.len() <= 64
                        && tool.bytes().all(|ch| {
                            ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_' | b'.')
                        })
                })
                .map(str::to_owned)
                .unwrap_or_else(|| "a live state check".to_owned())
        })
    }

    fn references_match(&mut self, entry: &MemoryEntry) -> bool {
        let Some(root) = self.workspace.as_deref() else {
            return false;
        };
        let Some(expected) = entry.repo_fingerprint.as_deref() else {
            return false;
        };
        let fingerprint = self
            .fingerprint
            .get_or_init(|| ScopePaths::project_at(root).reference_fingerprint());
        if fingerprint.as_deref() != Some(expected)
            || self.head.get_or_init(|| git_head(root)).is_none()
        {
            return false;
        }
        entry.references.iter().all(|reference| {
            let source = self
                .source_files
                .entry(reference.file_path.clone())
                .or_insert_with(|| read_source(root, &reference.file_path));
            source
                .as_deref()
                .is_some_and(|source| locator_matches(source, &reference.symbol_or_line_hash))
        })
    }
}

pub(crate) fn verify_entry_anchors(
    entry: &MemoryEntry,
    workspace: Option<&Path>,
    fingerprint: Option<&str>,
) -> bool {
    AnchorState::new(workspace, fingerprint, &Manifest::default())
        .verification_tool(entry)
        .is_none()
}

pub(crate) fn capture_references(
    workspace: &Path,
    requests: &[ReferenceRequest],
) -> MemoryResult<Vec<MemoryReference>> {
    let commit_sha = git_head(workspace).ok_or_else(|| {
        MemoryError::InvalidArgument("code references require a resolved repository HEAD".into())
    })?;
    capture_references_at(workspace, &commit_sha, requests)
}

fn capture_references_at(
    workspace: &Path,
    commit_sha: &str,
    requests: &[ReferenceRequest],
) -> MemoryResult<Vec<MemoryReference>> {
    if requests.is_empty() || requests.len() > MAX_REFERENCES {
        return Err(MemoryError::InvalidArgument(
            "provide between 1 and 16 code references".into(),
        ));
    }
    let mut sources = BTreeMap::<&str, Option<String>>::new();
    let mut references = Vec::with_capacity(requests.len());
    for request in requests {
        let source = sources
            .entry(&request.file_path)
            .or_insert_with(|| read_source(workspace, &request.file_path))
            .as_deref()
            .ok_or_else(|| {
                MemoryError::InvalidArgument(
                    "reference file must be a bounded, readable workspace-relative source file"
                        .into(),
                )
            })?;
        let locator = match &request.target {
            ReferenceTarget::Symbol(name) if is_symbol(name) => unique_symbol_line(source, name)
                .map(|line| MemoryReferenceLocator::Symbol {
                    name: name.clone(),
                    line_hash: line_hash(line),
                }),
            ReferenceTarget::Symbol(_) => None,
            ReferenceTarget::Line(line) => line
                .checked_sub(1)
                .and_then(|index| source.lines().nth(index))
                .filter(|line| !line.trim().is_empty())
                .map(|line| MemoryReferenceLocator::LineHash(line_hash(line))),
        }
        .filter(|locator| locator_matches(source, locator))
        .ok_or_else(|| {
            MemoryError::InvalidArgument(
                "reference must resolve to a unique symbol or nonempty source line".into(),
            )
        })?;
        let reference = MemoryReference {
            anchor_version: REFERENCE_VERSION,
            file_path: request.file_path.clone(),
            commit_sha: commit_sha.to_owned(),
            symbol_or_line_hash: locator,
        };
        if !references.contains(&reference) {
            references.push(reference);
        }
    }
    Ok(references)
}

pub(crate) fn refresh_references(entry: &mut MemoryEntry, workspace: &Path) -> MemoryResult<()> {
    let head = git_head(workspace).ok_or_else(|| {
        MemoryError::InvalidArgument("code references require a resolved repository HEAD".into())
    })?;
    for reference in &mut entry.references {
        reference.commit_sha.clone_from(&head);
    }
    Ok(())
}

fn unique_symbol_line<'a>(source: &'a str, symbol: &str) -> Option<&'a str> {
    let mut matches = source.lines().flat_map(|line| {
        line.split(|ch: char| !(ch.is_alphanumeric() || matches!(ch, '_' | '$')))
            .filter(move |token| *token == symbol)
            .map(move |_| line)
    });
    let line = matches.next()?;
    matches.next().is_none().then_some(line)
}

fn line_hash(line: &str) -> String {
    content_digest(line.trim().as_bytes())
}

fn locator_matches(source: &str, locator: &MemoryReferenceLocator) -> bool {
    match locator {
        MemoryReferenceLocator::Symbol {
            name,
            line_hash: expected,
        } => unique_symbol_line(source, name).is_some_and(|line| line_hash(line) == *expected),
        MemoryReferenceLocator::LineHash(expected) => {
            source
                .lines()
                .filter(|line| line_hash(line) == *expected)
                .take(2)
                .count()
                == 1
        }
    }
}

fn read_source(workspace: &Path, path: &str) -> Option<String> {
    if !is_reference_path(path) {
        return None;
    }
    let mut source = String::new();
    let file = open_workspace_file(workspace, Path::new(path))?;
    file.take(MAX_ANCHOR_FILE_BYTES + 1)
        .read_to_string(&mut source)
        .ok()?;
    (source.len() as u64 <= MAX_ANCHOR_FILE_BYTES).then_some(source)
}

fn project_workspace(manifest: &Manifest) -> Option<PathBuf> {
    let home = dirs::home_dir();
    manifest.entries.iter().find_map(|entry| {
        let mut root = entry.path.as_path();
        let relative = Path::new(&entry.relative_path);
        if relative.is_absolute() || !root.ends_with(relative) {
            return None;
        }
        for _ in relative.components() {
            root = root.parent()?;
        }
        if !root.ends_with(Path::new(".kiana").join("memory")) {
            return None;
        }
        let workspace = root.parent()?.parent()?;
        (home.as_deref() != Some(workspace)).then(|| workspace.to_path_buf())
    })
}

#[expect(
    clippy::disallowed_methods,
    reason = "kiana-memory 不依赖 kiana-core；git 子进程需保留参数、工作目录与输出解析"
)]
fn git_head(workspace: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(workspace)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let head = String::from_utf8(output.stdout).ok()?;
    Some(head.trim().to_owned())
}

fn open_workspace_file(workspace: &Path, path: &Path) -> Option<File> {
    let root = workspace.canonicalize().ok()?;
    let relative = if path.is_absolute() {
        path.strip_prefix(workspace)
            .or_else(|_| path.strip_prefix(&root))
            .ok()?
    } else {
        path
    };
    open_relative_file(&root, relative)
}

#[cfg(unix)]
fn open_relative_file(root: &Path, relative: &Path) -> Option<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    let mut current = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)
        .ok()?;
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        let name = match component {
            Component::Normal(name) => CString::new(name.as_bytes()).ok()?,
            Component::CurDir => continue,
            _ => return None,
        };
        let directory = if components.peek().is_some() {
            libc::O_DIRECTORY
        } else {
            0
        };
        let flags =
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK | directory;
        // SAFETY: current is open and name is a NUL-terminated path component.
        let next = unsafe { libc::openat(current.as_raw_fd(), name.as_ptr(), flags) };
        if next < 0 {
            return None;
        }
        // SAFETY: successful openat returns a new descriptor owned by this call.
        current = unsafe { File::from_raw_fd(next) };
    }
    current.metadata().ok()?.is_file().then_some(current)
}

#[cfg(not(unix))]
fn open_relative_file(root: &Path, relative: &Path) -> Option<File> {
    let mut candidate = root.to_path_buf();
    for component in relative.components() {
        match component {
            Component::Normal(name) => candidate.push(name),
            Component::CurDir => continue,
            _ => return None,
        }
        if is_reparse_point(&fs::symlink_metadata(&candidate).ok()?) {
            return None;
        }
    }
    if !candidate.canonicalize().ok()?.starts_with(root)
        || !fs::symlink_metadata(&candidate).ok()?.is_file()
    {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(candidate).ok()?;
    let metadata = file.metadata().ok()?;
    (metadata.is_file() && !is_reparse_point(&metadata)).then_some(file)
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(any(unix, windows)))]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.is_symlink()
}

fn file_sha256(workspace: &Path, path: &Path) -> Option<String> {
    let file = open_workspace_file(workspace, path)?;
    if file.metadata().ok()?.len() > MAX_ANCHOR_FILE_BYTES {
        return None;
    }
    let mut file = file.take(MAX_ANCHOR_FILE_BYTES + 1);
    let mut sha = Sha256::new();
    let mut buffer = [0; 8_192];
    let mut bytes_read = 0u64;
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            return Some(digest_hex(&sha.finalize()));
        }
        bytes_read += read as u64;
        if bytes_read > MAX_ANCHOR_FILE_BYTES {
            return None;
        }
        sha.update(&buffer[..read]);
    }
}

#[cfg(test)]
mod tests;
