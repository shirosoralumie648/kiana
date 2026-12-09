//! Process-wide worker admission, with round-robin service for waiting sessions.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use kiana_codemode::types::CodemodeAcquireWorker;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

const DEFAULT_MAX_CODEMODE_WORKERS: usize = 2;

static WORKERS: LazyLock<Arc<WorkerPool>> =
    LazyLock::new(|| Arc::new(WorkerPool::new(max_codemode_workers)));

/// Returns the number of reserved or running workers.
#[doc(hidden)]
pub fn active_codemode_workers() -> usize {
    lock(&WORKERS.state).active
}

pub(super) fn max_codemode_workers() -> usize {
    let raw = std::env::var("KIANA_CODEMODE_MAX_WORKERS").unwrap_or_default();
    let value = kiana_json::js_num::parse_js_number(&raw);
    if kiana_json::is_js_integer(value) && value > 0.0 {
        value as usize
    } else {
        DEFAULT_MAX_CODEMODE_WORKERS
    }
}

pub(super) async fn reserve(
    session: Option<Arc<str>>,
    signal: Option<&CancellationToken>,
    timeout: Duration,
) -> Result<WorkerReservation, AdmissionFailure> {
    WORKERS.reserve(session, signal, timeout).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AdmissionFailure {
    Aborted,
    Timeout,
}

#[derive(Default)]
struct WorkerState {
    active: usize,
    active_by_session: HashMap<Arc<str>, usize>,
    waiting: VecDeque<SessionWaiters>,
}

struct SessionWaiters {
    id: Option<Arc<str>>,
    senders: VecDeque<oneshot::Sender<WorkerSlot>>,
}

struct WorkerGrant {
    session: Option<Arc<str>>,
    sender: oneshot::Sender<WorkerSlot>,
}

impl WorkerState {
    fn enqueue(&mut self, id: Option<Arc<str>>, sender: oneshot::Sender<WorkerSlot>) {
        if let Some(group) = self.waiting.iter_mut().find(|group| group.id == id) {
            group.senders.push_back(sender);
        } else {
            self.waiting.push_back(SessionWaiters {
                id,
                senders: VecDeque::from([sender]),
            });
        }
    }

    fn next(&mut self, max_workers: usize) -> Option<WorkerGrant> {
        if self.active >= max_workers {
            return None;
        }
        // Keep one slot available to other sessions when capacity allows it. Context-free callers
        // share a FIFO lane and do not carry a session identity to charge.
        let per_session = max_workers.saturating_sub(1).max(1);
        let index = self.waiting.iter().position(|group| {
            group.id.as_ref().is_none_or(|session| {
                self.active_by_session.get(session).copied().unwrap_or(0) < per_session
            })
        })?;
        let mut group = self.waiting.remove(index)?;
        let sender = group.senders.pop_front()?;
        let session = group.id.clone();
        if !group.senders.is_empty() {
            self.waiting.push_back(group);
        }
        self.active += 1;
        if let Some(session) = &session {
            *self
                .active_by_session
                .entry(Arc::clone(session))
                .or_default() += 1;
        }
        Some(WorkerGrant { session, sender })
    }

    fn release(&mut self, session: Option<&str>) {
        self.active -= 1;
        if let Some(session) = session {
            let count = self
                .active_by_session
                .get_mut(session)
                .expect("every reserved slot has a session charge");
            *count -= 1;
            if *count == 0 {
                self.active_by_session.remove(session);
            }
        }
    }
}

struct WorkerPool {
    state: Mutex<WorkerState>,
    max_workers: fn() -> usize,
}

impl WorkerPool {
    fn new(max_workers: fn() -> usize) -> Self {
        Self {
            state: Mutex::new(WorkerState::default()),
            max_workers,
        }
    }

    fn enqueue(self: &Arc<Self>, session: Option<Arc<str>>) -> Waiting {
        let (sender, receiver) = oneshot::channel();
        lock(&self.state).enqueue(session, sender);
        self.admit();
        Waiting {
            pool: Arc::clone(self),
            receiver,
        }
    }

    fn admit(self: &Arc<Self>) {
        loop {
            let grant = lock(&self.state).next((self.max_workers)());
            let Some(WorkerGrant { session, sender }) = grant else {
                return;
            };
            let slot = WorkerSlot {
                pool: Some(Arc::clone(self)),
                session,
            };
            // Deliver outside the pool lock. A failed send gives this loop its slot back.
            if let Err(mut slot) = sender.send(slot) {
                let _ = slot.release();
            }
        }
    }

    async fn reserve(
        self: &Arc<Self>,
        session: Option<Arc<str>>,
        signal: Option<&CancellationToken>,
        timeout: Duration,
    ) -> Result<WorkerReservation, AdmissionFailure> {
        if signal.is_some_and(CancellationToken::is_cancelled) {
            return Err(AdmissionFailure::Aborted);
        }
        let mut waiting = self.enqueue(session);
        let cancelled = async {
            match signal {
                Some(signal) => signal.cancelled().await,
                None => std::future::pending().await,
            }
        };
        let slot = tokio::select! {
            biased;
            slot = &mut waiting.receiver => slot.map_err(|_| AdmissionFailure::Timeout)?,
            _ = cancelled => return Err(AdmissionFailure::Aborted),
            _ = tokio::time::sleep(timeout) => return Err(AdmissionFailure::Timeout),
        };
        Ok(WorkerReservation(Arc::new(Mutex::new(Some(slot)))))
    }
}

struct Waiting {
    pool: Arc<WorkerPool>,
    receiver: oneshot::Receiver<WorkerSlot>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.receiver.close();
        lock(&self.pool.state).waiting.retain_mut(|group| {
            group.senders.retain(|sender| !sender.is_closed());
            !group.senders.is_empty()
        });
    }
}

struct WorkerSlot {
    pool: Option<Arc<WorkerPool>>,
    session: Option<Arc<str>>,
}

impl WorkerSlot {
    fn release(&mut self) -> Option<Arc<WorkerPool>> {
        let pool = self.pool.take()?;
        lock(&pool.state).release(self.session.as_deref());
        Some(pool)
    }
}

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        if let Some(pool) = self.release() {
            pool.admit();
        }
    }
}

/// Owns a grant until construction transfers it to the worker's exit callback.
pub(super) struct WorkerReservation(Arc<Mutex<Option<WorkerSlot>>>);

impl WorkerReservation {
    pub(super) fn acquire_worker(&self) -> CodemodeAcquireWorker {
        let reservation = Arc::clone(&self.0);
        Arc::new(move || {
            let slot = lock(&reservation)
                .take()
                .expect("The script already settled");
            let active = Mutex::new(Some(slot));
            Box::new(move || {
                let slot = lock(&active).take();
                drop(slot);
            })
        })
    }
}

impl Drop for WorkerReservation {
    fn drop(&mut self) {
        let slot = lock(&self.0).take();
        drop(slot);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_settled_script_keeps_its_slot_until_the_worker_exits() {
        let pool = Arc::new(WorkerPool::new(|| 1));
        let reservation = pool.reserve(None, None, Duration::ZERO).await.unwrap();
        let acquire = reservation.acquire_worker();
        let release = acquire();
        drop(reservation);
        assert_eq!(lock(&pool.state).active, 1);

        let late = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| acquire()));
        assert!(late.is_err());
        assert_eq!(lock(&pool.state).active, 1);

        release();
        assert_eq!(lock(&pool.state).active, 0);
    }

    #[test]
    fn reserves_capacity_for_other_sessions() {
        let pool = Arc::new(WorkerPool::new(|| 2));
        let a = || Some(Arc::from("session-a"));
        let mut first = pool.enqueue(a());
        let active = first.receiver.try_recv().unwrap();
        let mut second = pool.enqueue(a());
        assert!(second.receiver.try_recv().is_err());

        let mut other = pool.enqueue(Some(Arc::from("session-b")));
        let _other = other.receiver.try_recv().unwrap();
        assert!(second.receiver.try_recv().is_err());
        drop(active);
        assert!(second.receiver.try_recv().is_ok());
    }

    #[test]
    fn rotates_contended_sessions_and_preserves_their_internal_order() {
        let pool = Arc::new(WorkerPool::new(|| 1));
        let a = || Some(Arc::from("session-a"));
        let mut holder = pool.enqueue(None);
        let active = holder.receiver.try_recv().unwrap();
        let mut first = pool.enqueue(a());
        let mut second = pool.enqueue(a());
        let mut other = pool.enqueue(Some(Arc::from("session-b")));
        drop(active);

        let active = first.receiver.try_recv().unwrap();
        assert!(second.receiver.try_recv().is_err());
        drop(active);

        let active = other.receiver.try_recv().unwrap();
        assert!(second.receiver.try_recv().is_err());
        drop(active);
        assert!(second.receiver.try_recv().is_ok());
    }
}
