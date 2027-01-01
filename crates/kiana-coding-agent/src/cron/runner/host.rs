//! 一个账本同一时间只允许一个会话调度。任务认领和结算仍由账本负责。

use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::cron::security_fs;

pub(crate) struct SchedulerHost {
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl SchedulerHost {
    pub(crate) fn start<F, Fut>(
        root: PathBuf,
        interval: Duration,
        waiting: impl FnOnce() + 'static,
        failed: impl FnOnce(io::Error) + 'static,
        run: F,
    ) -> Self
    where
        F: FnOnce(watch::Receiver<bool>, bool) -> Fut + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        let (shutdown, mut stop) = watch::channel(false);
        let task = tokio::task::spawn_local(async move {
            let lease = acquire(&root, interval, &mut stop, waiting).await;
            match lease {
                Ok(Some((_lease, takeover))) if !*stop.borrow() => run(stop, takeover).await,
                Ok(_) => {}
                Err(error) => failed(error),
            }
        });
        Self { shutdown, task }
    }

    pub(crate) async fn finish(mut self) {
        self.shutdown.send_replace(true);
        let result = match tokio::time::timeout(Duration::from_secs(3), &mut self.task).await {
            Ok(result) => result,
            Err(_) => {
                kiana_core::tracing::warn!("Cron scheduler shutdown timed out");
                self.task.abort();
                (&mut self.task).await
            }
        };
        if let Err(error) = result
            && !error.is_cancelled()
        {
            kiana_core::tracing::warn!("Cron scheduler stopped unexpectedly: {error}");
        }
    }
}

impl Drop for SchedulerHost {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn acquire(
    root: &Path,
    interval: Duration,
    stop: &mut watch::Receiver<bool>,
    waiting: impl FnOnce(),
) -> io::Result<Option<(File, bool)>> {
    let mut waiting = Some(waiting);
    while !*stop.borrow() {
        let directory = root.to_owned();
        let result = tokio::task::spawn_blocking(move || try_acquire(&directory))
            .await
            .map_err(io::Error::other)??;
        if let Some(file) = result {
            return Ok(Some((file, waiting.is_none())));
        }
        if let Some(notify) = waiting.take() {
            notify();
        }
        tokio::select! {
            biased;
            _ = stop.changed() => break,
            () = tokio::time::sleep(interval) => {}
        }
    }
    Ok(None)
}

fn try_acquire(root: &Path) -> io::Result<Option<File>> {
    security_fs::ensure_private_directory(root)?;
    // 独立于账本的短事务锁。保留文件，避免接手时两个进程锁住不同的 inode。
    let mut options = security_fs::read_options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".scheduler.lock"))?;
    let metadata = file.metadata()?;
    security_fs::validate_file(&metadata)?;
    security_fs::validate_trusted_permissions(&metadata)?;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    fn session(
        root: &Path,
        interval: Duration,
    ) -> (
        SchedulerHost,
        oneshot::Receiver<()>,
        oneshot::Receiver<bool>,
    ) {
        let (waiting, queued) = oneshot::channel();
        let (running, entered) = oneshot::channel();
        let host = SchedulerHost::start(
            root.to_owned(),
            interval,
            move || waiting.send(()).expect("waiting observer"),
            |error| panic!("lock: {error}"),
            move |mut stop, takeover| async move {
                running.send(takeover).expect("entry observer");
                stop.changed().await.expect("shutdown");
                assert!(*stop.borrow());
            },
        );
        (host, queued, entered)
    }

    #[tokio::test]
    async fn one_owner_per_directory_and_waiter_takes_over_after_finish() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let temp = tempfile::tempdir().unwrap();
                let root = temp.path().join("first");
                let interval = Duration::from_millis(1);
                let (first, _queued, entered) = session(&root, interval);
                assert!(!entered.await.unwrap());
                let (second, queued, mut entered) = session(&root, interval);
                queued.await.unwrap();
                let (other, _queued, independent) = session(&temp.path().join("other"), interval);
                assert!(!independent.await.unwrap());
                assert_eq!(entered.try_recv(), Err(oneshot::error::TryRecvError::Empty));
                first.finish().await;
                assert!(entered.await.unwrap());
                assert!(try_acquire(&root).unwrap().is_none());
                second.finish().await;
                assert!(try_acquire(&root).unwrap().is_some());
                other.finish().await;
            })
            .await;
    }

    #[tokio::test]
    async fn stopping_waiter_never_enters_or_releases_owner_lock() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let temp = tempfile::tempdir().unwrap();
                let root = temp.path().join("queue");
                let owner = try_acquire(&root).unwrap().unwrap();
                let (waiting, queued, entered) = session(&root, Duration::from_secs(3600));
                queued.await.unwrap();
                waiting.finish().await;
                assert!(entered.await.is_err());
                assert!(try_acquire(&root).unwrap().is_none());
                drop(owner);
                assert!(try_acquire(&root).unwrap().is_some());
            })
            .await;
    }

    #[test]
    fn lock_rejects_links_and_does_not_contend_with_store_transactions() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("queue");
        let _lease = try_acquire(&root).unwrap().unwrap();
        let _transaction =
            kiana_core::file_lock::FileLock::try_acquire_exclusive(root.join(".lock"))
                .unwrap()
                .unwrap();
        let other = temp.path().join("other");
        std::fs::create_dir(&other).unwrap();
        let entry = other.join(".scheduler.lock");
        std::os::unix::fs::symlink(root.join(".scheduler.lock"), &entry).unwrap();
        assert!(try_acquire(&other).is_err());
        std::fs::remove_file(&entry).unwrap();
        std::fs::hard_link(root.join(".scheduler.lock"), &entry).unwrap();
        assert!(try_acquire(&other).is_err());
    }
}
