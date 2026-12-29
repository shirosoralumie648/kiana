//! A launch token authorizes one take in this isolated profile. The controller
//! and the child lock different files, so recovery serializes even if the
//! controller died between persisting the token and spawning the child.

use crate::cli::setup::Output;
use kiana_core::file_lock::FileLock;
use std::future::Future;
use std::path::Path;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

pub(crate) const ARG: &str = "--internal-work-auto-take";
const WORKER: &str = "take-worker.lock";
const PARENT: &str = "take-parent.lock";
const POLL: Duration = Duration::from_millis(50);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

tokio::task_local! {
    static STOP_TAKE: CancellationToken;
}

/// Only the guarded take has a controller that can request cancellation.
pub(crate) async fn cancelled() {
    if let Ok(stop) = STOP_TAKE.try_with(Clone::clone) {
        stop.cancelled().await;
    } else {
        std::future::pending().await
    }
}

pub(super) fn controller(dir: &Path) -> Result<FileLock, String> {
    try_lock(dir, "auto-controller.lock")?.ok_or_else(|| {
        "Another work auto command owns this state directory. Retry after it exits.".into()
    })
}

pub(super) fn parent(dir: &Path) -> Result<FileLock, String> {
    try_lock(dir, PARENT)?
        .ok_or_else(|| "A previous work auto launch still owns its parent lease.".into())
}

pub(super) async fn wait_for_worker(
    dir: &Path,
    limit: Duration,
) -> Result<(Option<FileLock>, u64), String> {
    let lock = try_lock(dir, WORKER)?;
    if lock.is_some() || limit.is_zero() {
        return Ok((lock, 0));
    }
    let started = Instant::now();
    let wait = async {
        loop {
            tokio::time::sleep(POLL).await;
            if let Some(lock) = try_lock(dir, WORKER)? {
                return Ok::<_, String>(lock);
            }
        }
    };
    let lock = tokio::time::timeout(limit.min(Duration::from_secs(5)), wait)
        .await
        .ok()
        .transpose()?;
    Ok((lock, started.elapsed().as_millis() as u64))
}

pub(crate) struct Worker {
    _lease: FileLock,
}

impl Worker {
    pub(crate) fn enter(args: &[String]) -> Result<Option<Self>, String> {
        let [dir, token, work, take, id, ..] = args else {
            return Err("Invalid internal work auto take arguments.".into());
        };
        if work != "work" || take != "take" {
            return Err("The internal work auto launch must take a handoff.".into());
        }
        let dir = Path::new(dir);
        let Some(lease) = try_lock(dir, WORKER)? else {
            return Ok(None);
        };
        let state = super::state::load(dir)?.ok_or("No work auto state exists for this take.")?;
        if !state
            .pending_take
            .is_some_and(|pending| pending.ticket == *id && pending.token == *token)
        {
            return Err("This work auto take is no longer authorized by its launch record.".into());
        }
        if try_lock(dir, PARENT)?.is_some() {
            return Err("The parent of this work auto take has exited.".into());
        }
        Ok(Some(Self { _lease: lease }))
    }

    pub(crate) async fn run(&self, dir: &Path, entry: impl Future<Output = i32>) -> i32 {
        let stop = CancellationToken::new();
        let entry = STOP_TAKE.scope(stop.clone(), entry);
        tokio::pin!(entry);
        tokio::select! {
            biased;
            result = self.watch_parent(dir) => {
                let error = result.err().unwrap_or_else(|| "The work auto controller exited.".into());
                Output::process().write_line_stderr(&error);
                stop.cancel();
                if tokio::time::timeout(SHUTDOWN_GRACE, entry).await.is_err() {
                    Output::process().write_line_stderr("The work auto worker did not finish shutdown in time.");
                }
                1
            }
            code = &mut entry => code,
        }
    }

    async fn watch_parent(&self, dir: &Path) -> Result<(), String> {
        // A new controller must acquire the worker lease before issuing a
        // different launch, so it cannot take the parent lease seen here.
        loop {
            if try_lock(dir, PARENT)?.is_some() {
                return Ok(());
            }
            tokio::time::sleep(POLL).await;
        }
    }
}

fn try_lock(dir: &Path, name: &str) -> Result<Option<FileLock>, String> {
    let path = dir.join(name);
    FileLock::try_acquire_exclusive(&path).map_err(|error| format!("{}: {error}", path.display()))
}
