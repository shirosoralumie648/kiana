//! Bounded, scope-local comparison of files observed before a local shell call.
use crate::find::PathFilter;
use crate::read::{ReadScope, fingerprint_bytes};
use std::path::{Path, PathBuf};

const MAX_FILES: usize = 32;
const MAX_BYTES: u64 = 256 * 1024;

type ReadChanges = Option<(std::sync::Arc<crate::read::ReadStateRegistry>, PathFilter)>;

// Only two samplers may be in blocking syscalls at once, including timed-out jobs.
static SAMPLERS: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
    std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(2)));
const SAMPLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

async fn bounded<T: Send + 'static>(
    signal: Option<&tokio_util::sync::CancellationToken>,
    task: impl FnOnce(tokio_util::sync::CancellationToken) -> T + Send + 'static,
) -> Option<T> {
    let permit = SAMPLERS.clone().try_acquire_owned().ok()?;
    let stop = signal.map_or_else(tokio_util::sync::CancellationToken::new, |signal| {
        signal.child_token()
    });
    let _guard = stop.clone().drop_guard();
    let worker_stop = stop.clone();
    let mut worker = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        task(worker_stop)
    });
    let cancelled = async {
        match signal {
            Some(signal) => signal.cancelled().await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        biased;
        _ = cancelled => { stop.cancel(); worker.abort(); None },
        result = &mut worker => result.ok(),
        _ = tokio::time::sleep(SAMPLE_TIMEOUT) => { stop.cancel(); worker.abort(); None },
    }
}

pub(super) async fn begin(
    options: &ReadChanges,
    ctx: &dyn kiana_ext_api::types::ExtensionToolContextApi,
    signal: Option<&tokio_util::sync::CancellationToken>,
) -> Option<Before> {
    let (registry, filter) = options.as_ref()?;
    let scope = registry.for_context(ctx);
    let count = scope.observed_paths().len();
    let filter = filter.clone();
    Some(
        bounded(signal, move |stop| capture(&scope, &filter, &stop))
            .await
            .unwrap_or(Before {
                samples: Vec::new(),
                omitted: count,
            }),
    )
}

pub(super) async fn finish(
    before: Option<Before>,
    options: &ReadChanges,
    signal: Option<&tokio_util::sync::CancellationToken>,
) -> String {
    let (Some(before), Some((_, filter))) = (before, options.as_ref()) else {
        return String::new();
    };
    let total = before.samples.len() + before.omitted;
    let filter = filter.clone();
    bounded(signal, move |stop| compare(before, &filter, &stop)).await.unwrap_or_else(|| {
        if total == 0 { String::new() } else {
            format!("File comparison was incomplete: compared 0; skipped {total} due to cancellation, timeout, or unavailable sampler.")
        }
    })
}

pub(super) fn append(text: String, changes: &str) -> String {
    if changes.is_empty() {
        text
    } else {
        super::append_status(&text, changes)
    }
}

pub(super) struct Before {
    samples: Vec<(PathBuf, Option<u64>)>,
    omitted: usize,
}

fn capture(
    scope: &ReadScope,
    filter: &PathFilter,
    stop: &tokio_util::sync::CancellationToken,
) -> Before {
    let mut before = Before {
        samples: Vec::new(),
        omitted: 0,
    };
    let mut attempts = 0;
    let paths = scope.observed_paths();
    let total = paths.len();
    for (index, path) in paths.into_iter().enumerate() {
        if stop.is_cancelled() {
            before.omitted += total - index;
            break;
        }
        if !filter(&path) || stop.is_cancelled() || attempts >= MAX_FILES {
            before.omitted += 1;
            continue;
        }
        attempts += 1;
        match sample(&path, stop) {
            Ok(hash) => before.samples.push((path, Some(hash))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                before.samples.push((path, None))
            }
            Err(_) => before.omitted += 1,
        }
    }
    before
}

fn compare(
    before: Before,
    filter: &PathFilter,
    stop: &tokio_util::sync::CancellationToken,
) -> String {
    let mut changes = Vec::new();
    let mut omitted = before.omitted;
    let mut compared = 0;
    let total = before.samples.len();
    for (index, (path, old)) in before.samples.into_iter().enumerate() {
        if stop.is_cancelled() {
            omitted += total - index;
            break;
        }
        if !filter(&path) || stop.is_cancelled() {
            omitted += 1;
            continue;
        }
        match sample(&path, stop) {
            Ok(new) => {
                compared += 1;
                match old {
                    Some(old) if new != old => {
                        changes.push(format!("{:?} (content changed)", path))
                    }
                    None => changes.push(format!("{:?} (created)", path)),
                    _ => {}
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                compared += 1;
                if old.is_some() {
                    changes.push(format!("{:?} (deleted)", path));
                }
            }
            Err(_) => omitted += 1,
        }
    }
    let mut notes = Vec::new();
    if !changes.is_empty() {
        notes.push(format!("Previously read files changed during command execution (concurrent changes may be unrelated):\n{}", changes.join("\n")));
    }
    if omitted != 0 {
        notes.push(format!("File comparison was incomplete: compared {compared}; skipped {omitted} due to permissions, limits, or unavailable files."));
    }
    notes.join("\n")
}

// Resolve every component without following symlinks, so a replaced directory cannot
// redirect this background read to a different policy domain. Other platforms skip it.
#[cfg(unix)]
fn sample(path: &Path, stop: &tokio_util::sync::CancellationToken) -> std::io::Result<u64> {
    use std::ffi::CString;
    use std::io::{Error, ErrorKind, Read};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::path::Component;
    if !path.is_absolute() {
        return Err(Error::new(ErrorKind::InvalidInput, "not absolute"));
    }
    let cancelled = || {
        stop.is_cancelled()
            .then(|| Error::new(ErrorKind::Interrupted, "sampling cancelled"))
    };
    if let Some(error) = cancelled() {
        return Err(error);
    }
    let mut dir = std::fs::File::open("/")?;
    let parts: Vec<_> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(p),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        return Err(Error::new(ErrorKind::InvalidInput, "empty path"));
    }
    for (index, part) in parts.iter().enumerate() {
        if let Some(error) = cancelled() {
            return Err(error);
        }
        let name = CString::new(part.as_bytes())
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "nul"))?;
        let last = index + 1 == parts.len();
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if last { 0 } else { libc::O_DIRECTORY };
        // SAFETY: name is NUL-terminated, dir owns a valid descriptor, and successful
        // descriptors are immediately transferred to File.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(Error::last_os_error());
        }
        dir = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    if let Some(error) = cancelled() {
        return Err(error);
    }
    let metadata = dir.metadata()?;
    let same_path = |metadata: &std::fs::Metadata| {
        std::fs::symlink_metadata(path).is_ok_and(|current| {
            current.is_file() && current.dev() == metadata.dev() && current.ino() == metadata.ino()
        })
    };
    if !metadata.is_file() || metadata.len() > MAX_BYTES || !same_path(&metadata) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "not a small regular file",
        ));
    }
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(error) = cancelled() {
            return Err(error);
        }
        let count = dir.read(&mut chunk)?;
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..count]);
        if bytes.len() as u64 > MAX_BYTES {
            break;
        }
    }
    if let Some(error) = cancelled() {
        return Err(error);
    }
    let after = dir.metadata()?;
    if bytes.len() as u64 > MAX_BYTES
        || metadata.len() != after.len()
        || metadata.modified()? != after.modified()?
        || !same_path(&after)
    {
        return Err(Error::new(
            ErrorKind::Interrupted,
            "file changed during sampling",
        ));
    }
    Ok(fingerprint_bytes(&bytes))
}

#[cfg(not(unix))]
fn sample(_path: &Path, _stop: &tokio_util::sync::CancellationToken) -> std::io::Result<u64> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "local comparison unavailable",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_scan_counts_all_unvisited_paths() {
        let dir = tempfile::tempdir().unwrap();
        let scope = ReadScope::default();
        for name in ["a", "b", "c"] {
            let path = dir.path().join(name);
            std::fs::write(&path, "content").unwrap();
            assert!(scope.record_full_read(&path).is_some());
        }
        let stop = tokio_util::sync::CancellationToken::new();
        let cancel = stop.clone();
        let filter: PathFilter = std::sync::Arc::new(move |_| {
            cancel.cancel();
            true
        });
        let before = capture(&scope, &filter, &stop);
        assert_eq!(before.omitted, 3);
        assert!(before.samples.is_empty());
    }
}
