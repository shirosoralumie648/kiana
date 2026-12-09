//! One-shot internal write marks and the resulting file revisions.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};
use tokio::time::Instant;

use super::{INTERNAL_WRITE_WINDOW_MS, path_forms};
use crate::atomic_file::{AtomicWriteMode, replace_atomic};
use crate::settings::storage::open_settings_file;

struct InternalWrite {
    at: Instant,
    absolute: PathBuf,
    expected: Option<ExpectedWrite>,
}

struct ExpectedWrite {
    previous: Option<FileRevision>,
    len: u64,
    digest: [u8; 32],
}

pub(super) struct InternalWriteMark {
    resolved: PathBuf,
    write: Arc<InternalWrite>,
}

#[derive(Default)]
pub struct InternalWrites {
    armed: Mutex<HashMap<PathBuf, Arc<InternalWrite>>>,
}

impl InternalWrites {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark(&self, path: &Path) {
        self.arm(path, None);
    }

    pub(super) fn mark_contents(&self, path: &Path, contents: &[u8]) -> InternalWriteMark {
        self.arm(
            path,
            Some(ExpectedWrite {
                previous: FileRevision::at(path),
                len: contents.len() as u64,
                digest: Sha256::digest(contents).into(),
            }),
        )
    }

    fn arm(&self, path: &Path, expected: Option<ExpectedWrite>) -> InternalWriteMark {
        let (resolved, absolute) = path_forms(path);
        let at = Instant::now();
        let mut armed = self.unexpired(at);
        // 两种路径形式合并为一条记录；重新标记同一路径对时只刷新它。
        armed.retain(|key, write| !matches_write_path(key, write, &resolved, &absolute));
        let write = Arc::new(InternalWrite {
            at,
            absolute,
            expected,
        });
        armed.insert(resolved.clone(), Arc::clone(&write));
        InternalWriteMark { resolved, write }
    }

    pub fn consume(&self, path: &Path) -> bool {
        let (resolved, absolute) = path_forms(path);
        let mut armed = self.unexpired(Instant::now());
        let previous_len = armed.len();
        armed.retain(|key, write| !matches_write_path(key, write, &resolved, &absolute));
        armed.len() != previous_len
    }

    pub fn armed_len(&self) -> usize {
        self.unexpired(Instant::now()).len()
    }

    pub(super) fn discard(&self, mark: InternalWriteMark) -> bool {
        let mut armed = self.unexpired(Instant::now());
        if armed
            .get(&mark.resolved)
            .is_some_and(|current| Arc::ptr_eq(current, &mark.write))
        {
            armed.remove(&mark.resolved);
            return true;
        }
        false
    }

    pub(super) fn consume_for_event(&self, path: &Path) -> Option<SuppressedWrite> {
        let (resolved, absolute) = path_forms(path);
        let mark = self
            .unexpired(Instant::now())
            .iter()
            .find(|(key, write)| matches_write_path(key, write, &resolved, &absolute))
            .map(|(resolved, write)| InternalWriteMark {
                resolved: resolved.clone(),
                write: Arc::clone(write),
            })?;
        let file = open_settings_file(path).ok()??;
        let revision = FileRevision::from_metadata(&file.metadata().ok()?);
        let expected = mark.write.expected.as_ref();
        // A notification may describe the file from before the replacement. Require the
        // published bytes before consuming the mark, so a concurrent external edit is visible.
        if expected.is_some_and(|expected| {
            Some(&revision) == expected.previous.as_ref() || revision.len != expected.len
        }) {
            return None;
        }
        let suppressed = SuppressedWrite {
            revision,
            digest: expected.map(|expected| expected.digest),
        };
        (suppressed.matches_contents(&file) && self.discard(mark)).then_some(suppressed)
    }

    fn unexpired(&self, now: Instant) -> MutexGuard<'_, HashMap<PathBuf, Arc<InternalWrite>>> {
        let mut armed = self
            .armed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let window = Duration::from_millis(INTERNAL_WRITE_WINDOW_MS);
        armed.retain(|_, write| now.duration_since(write.at) <= window);
        armed
    }
}

fn matches_write_path(key: &Path, write: &InternalWrite, resolved: &Path, absolute: &Path) -> bool {
    [key, write.absolute.as_path()]
        .iter()
        .any(|&candidate| candidate == resolved || candidate == absolute)
}

pub fn global_internal_writes() -> &'static InternalWrites {
    static INTERNAL_WRITES: OnceLock<InternalWrites> = OnceLock::new();
    INTERNAL_WRITES.get_or_init(InternalWrites::new)
}

pub fn mark_internal_write(path: &Path) {
    global_internal_writes().mark(path);
}

pub fn armed_internal_writes() -> usize {
    global_internal_writes().armed_len()
}

pub(in crate::settings) fn replace_with_internal_mark<E: From<io::Error>>(
    path: &Path,
    contents: &[u8],
    mode: AtomicWriteMode,
    before_rename: impl FnOnce() -> Result<(), E>,
) -> Result<io::Result<()>, E> {
    let writes = global_internal_writes();
    let mut mark = None;
    let result = replace_atomic(
        path,
        contents,
        mode,
        || {
            before_rename()?;
            mark = Some(writes.mark_contents(path, contents));
            Ok(())
        },
        |_, error| E::from(error),
    );
    if result.is_err()
        && let Some(mark) = mark
    {
        writes.discard(mark);
    }
    result
}

#[derive(PartialEq, Eq)]
struct FileRevision {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity_and_ctime: (u64, u64, i64, i64),
    #[cfg(windows)]
    created: Option<SystemTime>,
}

impl FileRevision {
    fn at(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok().filter(fs::Metadata::is_file)?;
        Some(Self::from_metadata(&metadata))
    }

    fn from_metadata(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            identity_and_ctime: (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            ),
            #[cfg(windows)]
            created: metadata.created().ok(),
        }
    }
}

pub(super) struct SuppressedWrite {
    revision: FileRevision,
    digest: Option<[u8; 32]>,
}

impl SuppressedWrite {
    pub(super) fn is_current(&self, path: &Path) -> bool {
        FileRevision::at(path).as_ref() == Some(&self.revision)
            && (self.digest.is_none()
                || open_settings_file(path)
                    .ok()
                    .flatten()
                    .is_some_and(|file| self.matches_contents(&file)))
    }

    fn matches_contents(&self, mut file: &fs::File) -> bool {
        let Some(digest) = self.digest else {
            return true;
        };
        let mut contents = Vec::new();
        file.by_ref()
            .take(self.revision.len.saturating_add(1))
            .read_to_end(&mut contents)
            .is_ok()
            && contents.len() as u64 == self.revision.len
            && <[u8; 32]>::from(Sha256::digest(contents)) == digest
            && file
                .metadata()
                .is_ok_and(|metadata| FileRevision::from_metadata(&metadata) == self.revision)
    }
}
