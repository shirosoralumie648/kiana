use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Weak;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::{Duration, Instant};

use crate::remote::context::AbortSubscription;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::client::Inner;
use super::wire::{CANCEL, ERROR, EVENT, RESULT, frame};
use super::*;

// Small synchronous PTY writes may arrive in bursts. Limit the payload memory separately.
pub(super) const STDIN_CAPACITY: usize = 4096;
const STDIN_BYTES: usize = 64 * 1024 * 1024;
const MAX_PENDING: usize = 8192;
// The daemon may spend two seconds terminating a process group and one second draining output.
const CANCEL_GRACE: Duration = Duration::from_secs(4);

pub(super) type Events = mpsc::Sender<(Json, Vec<u8>)>;

pub(super) struct Session {
    pub(super) id: u64,
    stdin: mpsc::Sender<Outgoing>,
    stdin_budget: Arc<Semaphore>,
    pending: Mutex<HashMap<u32, Pending>>,
    runtime: tokio::runtime::Handle,
    pub(super) stopped: CancellationToken,
    pub(super) reaped: CancellationToken,
    pub(super) hello_received: AtomicBool,
    pub(super) read_backpressure: AtomicBool,
    pub(super) last_seen: AtomicI64,
    pub(super) exit_code: Mutex<Option<Option<i32>>>,
    pub(super) failure: Mutex<Option<RemoteError>>,
}

pub(super) struct Outgoing {
    pub(super) bytes: Vec<u8>,
    _size: OwnedSemaphorePermit,
}

struct WritePermit<'a> {
    slot: mpsc::Permit<'a, Outgoing>,
    size: OwnedSemaphorePermit,
}

impl WritePermit<'_> {
    fn send(self, bytes: Vec<u8>) {
        self.slot.send(Outgoing {
            bytes,
            _size: self.size,
        });
    }
}

#[derive(Clone, Copy)]
pub(super) enum CancelMode {
    Abort,
    Kill,
}

enum RequestPhase {
    Starting(Option<CancelMode>),
    Sent,
}

struct Pending {
    reply: oneshot::Sender<Result<ReceivedReply, RemoteError>>,
    callback: Option<EventCallback>,
    events: Option<Events>,
    close_abandoned_handle: bool,
    hello: bool,
    phase: RequestPhase,
    abort_ack: Option<AbortAck>,
}

struct AbortAck(Arc<CancellationToken>);

impl Drop for AbortAck {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

type CancelDispatch = Result<Option<Arc<CancellationToken>>, ()>;

/// A handle-bearing reply can be abandoned even after its sender has delivered it. Keep its cleanup
/// armed inside the reply until the caller fetches it.
struct ReceivedReply {
    reply: Option<Reply>,
    cleanup: Option<(Weak<Inner>, u64, u64)>,
}

impl ReceivedReply {
    fn take(mut self) -> Reply {
        self.cleanup = None;
        self.reply.take().expect("request reply is present")
    }
}

impl Drop for ReceivedReply {
    fn drop(&mut self) {
        if let Some((inner, session, handle)) = self.cleanup.take()
            && let Some(inner) = inner.upgrade()
        {
            drop(inner.close_handle_now(session, handle));
        }
    }
}

pub(super) struct Started {
    receiver: oneshot::Receiver<Result<ReceivedReply, RemoteError>>,
    _subscription: Option<AbortSubscription>,
}

impl Started {
    pub(super) async fn wait(self) -> Result<Reply, RemoteError> {
        self.receiver
            .await
            .map_err(|_| lost())?
            .map(ReceivedReply::take)
    }
}

impl Session {
    pub(super) fn new(id: u64, stdin: mpsc::Sender<Outgoing>) -> Self {
        Self {
            id,
            stdin,
            stdin_budget: Arc::new(Semaphore::new(STDIN_BYTES)),
            pending: Mutex::new(HashMap::new()),
            runtime: tokio::runtime::Handle::current(),
            stopped: CancellationToken::new(),
            reaped: CancellationToken::new(),
            hello_received: AtomicBool::new(false),
            read_backpressure: AtomicBool::new(false),
            last_seen: AtomicI64::new(now_ms()),
            exit_code: Mutex::new(None),
            failure: Mutex::new(None),
        }
    }

    pub(super) fn is_live(&self) -> bool {
        !self.stopped.is_cancelled()
    }

    pub(super) fn stop(&self, error: RemoteError) -> bool {
        let requests = {
            let mut pending = lock(&self.pending);
            if !self.is_live() {
                return false;
            }
            *lock(&self.failure) = Some(error.clone());
            self.stopped.cancel();
            std::mem::take(&mut *pending)
        };
        for request in requests.into_values() {
            let _ = request.reply.send(Err(error.clone()));
        }
        true
    }

    pub(super) async fn send(
        self: &Arc<Self>,
        inner: &Arc<Inner>,
        op: &str,
        bytes: Vec<u8>,
        options: RequestOptions,
        events: Option<Events>,
        close_abandoned_handle: bool,
    ) -> Result<Reply, RemoteError> {
        let signal = options.signal.as_ref();
        let permit = tokio::select! {
            biased;
            () = self.stopped.cancelled() => return Err(lost()),
            permit = self.reserve_write(bytes.len()) => permit?,
            () = async { signal.expect("abort signal present").token().cancelled().await },
                if signal.is_some() => return Err(local_error("aborted", "aborted")),
        };
        self.begin_send(
            inner,
            op,
            permit,
            bytes,
            options,
            events,
            close_abandoned_handle,
        )?
        .wait()
        .await
    }

    pub(super) fn begin_now(
        self: &Arc<Self>,
        inner: &Arc<Inner>,
        op: &str,
        bytes: Vec<u8>,
        options: RequestOptions,
    ) -> Result<Started, RemoteError> {
        let permit = self.try_reserve_write(bytes.len())?;
        self.begin_send(inner, op, permit, bytes, options, None, false)
    }

    async fn reserve_write(&self, bytes: usize) -> Result<WritePermit<'_>, RemoteError> {
        let size = self
            .stdin_budget
            .clone()
            .acquire_many_owned(frame_size(bytes))
            .await
            .map_err(|_| lost())?;
        let slot = self.stdin.reserve().await.map_err(|_| lost())?;
        Ok(WritePermit { slot, size })
    }

    fn try_reserve_write(&self, bytes: usize) -> Result<WritePermit<'_>, RemoteError> {
        let full = || local_error("EAGAIN", "kiana-env stdin queue full");
        let size = self
            .stdin_budget
            .clone()
            .try_acquire_many_owned(frame_size(bytes))
            .map_err(|_| full())?;
        let slot = self.stdin.try_reserve().map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => full(),
            mpsc::error::TrySendError::Closed(_) => lost(),
        })?;
        Ok(WritePermit { slot, size })
    }

    fn try_write(&self, bytes: Vec<u8>) -> Result<(), RemoteError> {
        self.try_reserve_write(bytes.len())?.send(bytes);
        Ok(())
    }

    // The permit is acquired before on_start and the frame is committed afterward. A concurrent
    // cancellation can record its intent during that callback, but cannot overtake the request.
    #[allow(clippy::too_many_arguments)]
    fn begin_send(
        self: &Arc<Self>,
        inner: &Arc<Inner>,
        op: &str,
        permit: WritePermit<'_>,
        mut bytes: Vec<u8>,
        options: RequestOptions,
        events: Option<Events>,
        close_abandoned_handle: bool,
    ) -> Result<Started, RemoteError> {
        #[cfg(test)]
        test_hooks::run(&test_hooks::BEFORE_PENDING, op);

        let (reply, receiver) = oneshot::channel();
        let id = self.insert_pending(
            inner,
            Pending {
                reply,
                callback: options.on_event,
                events,
                close_abandoned_handle,
                hello: op == "hello",
                phase: RequestPhase::Starting(None),
                abort_ack: None,
            },
        )?;
        let subscription = self.subscribe(inner, id, options.signal.as_ref());
        if let Some(callback) = options.on_start
            && let Err(panic) = catch_unwind(AssertUnwindSafe(|| callback(id, self.id)))
        {
            lock(&self.pending).remove(&id);
            resume_unwind(panic);
        }
        if options.signal.as_ref().is_some_and(AbortSignal::is_aborted) {
            self.cancel(inner, id, CancelMode::Abort);
        }
        bytes[5..9].copy_from_slice(&id.to_be_bytes());
        let dispatch = self.commit_request(id, bytes, permit);
        self.finish_cancel_dispatch(inner, id, dispatch);
        Ok(Started {
            receiver,
            _subscription: subscription,
        })
    }

    fn insert_pending(&self, inner: &Inner, request: Pending) -> Result<u32, RemoteError> {
        let mut pending = lock(&self.pending);
        if !self.is_live() {
            return Err(lost());
        }
        if pending.len() >= MAX_PENDING {
            return Err(local_error(
                "EAGAIN",
                "Too many in-flight kiana-env requests",
            ));
        }
        loop {
            let id = inner.next_id.fetch_add(1, Ordering::Relaxed);
            if id != 0
                && let std::collections::hash_map::Entry::Vacant(entry) = pending.entry(id)
            {
                entry.insert(request);
                return Ok(id);
            }
        }
    }

    fn subscribe(
        self: &Arc<Self>,
        inner: &Arc<Inner>,
        id: u32,
        signal: Option<&AbortSignal>,
    ) -> Option<AbortSubscription> {
        signal.map(|signal| {
            let weak = Arc::downgrade(inner);
            let session = Arc::downgrade(self);
            signal.on_abort(move |_| {
                if let (Some(inner), Some(session)) = (weak.upgrade(), session.upgrade()) {
                    session.cancel(&inner, id, CancelMode::Abort);
                }
            })
        })
    }

    fn commit_request(&self, id: u32, bytes: Vec<u8>, permit: WritePermit<'_>) -> CancelDispatch {
        let mut pending = lock(&self.pending);
        let Some(request) = pending.get_mut(&id) else {
            return Ok(None);
        };
        let previous = std::mem::replace(&mut request.phase, RequestPhase::Sent);
        permit.send(bytes);
        match previous {
            RequestPhase::Starting(Some(mode)) => self.enqueue_cancel(request, id, mode),
            _ => Ok(None),
        }
    }

    pub(super) fn cancel(self: &Arc<Self>, inner: &Arc<Inner>, id: u32, mode: CancelMode) {
        let dispatch = {
            let mut pending = lock(&self.pending);
            let Some(request) = pending.get_mut(&id) else {
                return;
            };
            match &mut request.phase {
                RequestPhase::Starting(queued) => {
                    if queued.is_none() || matches!(mode, CancelMode::Abort) {
                        *queued = Some(mode);
                    }
                    Ok(None)
                }
                RequestPhase::Sent => self.enqueue_cancel(request, id, mode),
            }
        };
        self.finish_cancel_dispatch(inner, id, dispatch);
    }

    fn enqueue_cancel(&self, request: &mut Pending, id: u32, mode: CancelMode) -> CancelDispatch {
        if request.abort_ack.is_some() {
            return Ok(None);
        }
        let mut json = Json::new();
        if matches!(mode, CancelMode::Kill) {
            json.insert("mode".to_owned(), Value::String("kill".to_owned()));
        }
        let bytes = frame(CANCEL, id, json, &[]).expect("fixed-size cancellation frame");
        self.try_write(bytes).map_err(|_| ())?;
        if matches!(mode, CancelMode::Abort) {
            let token = Arc::new(CancellationToken::new());
            request.abort_ack = Some(AbortAck(token.clone()));
            Ok(Some(token))
        } else {
            Ok(None)
        }
    }

    fn finish_cancel_dispatch(
        self: &Arc<Self>,
        inner: &Arc<Inner>,
        id: u32,
        dispatch: CancelDispatch,
    ) {
        match dispatch {
            Ok(Some(ack)) => {
                let weak = Arc::downgrade(inner);
                let session = Arc::downgrade(self);
                self.runtime.spawn(async move {
                    if tokio::time::timeout(CANCEL_GRACE, ack.cancelled())
                        .await
                        .is_err()
                        && let (Some(inner), Some(session)) = (weak.upgrade(), session.upgrade())
                        && session.is_abort_pending(id, &ack)
                    {
                        inner.teardown(
                            &session,
                            RemoteError::lost("kiana-env cancellation timed out"),
                        );
                    }
                });
            }
            Ok(None) => {}
            Err(()) => inner.teardown(self, RemoteError::lost("kiana-env cancellation queue full")),
        }
    }

    fn is_abort_pending(&self, id: u32, ack: &Arc<CancellationToken>) -> bool {
        lock(&self.pending)
            .get(&id)
            .and_then(|request| request.abort_ack.as_ref())
            .is_some_and(|request_ack| Arc::ptr_eq(&request_ack.0, ack))
    }

    pub(super) fn ping(&self, bytes: Vec<u8>) {
        // Traffic already queued ahead of the ping also keeps the daemon alive.
        let _ = self.try_write(bytes);
    }

    pub(super) async fn dispatch(
        &self,
        inner: &Weak<Inner>,
        kind: u8,
        id: u32,
        json: Json,
        payload: Vec<u8>,
    ) {
        match kind {
            EVENT => self.dispatch_event(id, json, payload).await,
            RESULT | ERROR => self.complete(inner, kind, id, json, payload),
            _ => {}
        }
    }

    async fn dispatch_event(&self, id: u32, json: Json, payload: Vec<u8>) {
        let receiver = lock(&self.pending)
            .get(&id)
            .map(|request| (request.callback.clone(), request.events.clone()));
        match receiver {
            Some((_, Some(sender))) => {
                self.read_backpressure.store(true, Ordering::Release);
                tokio::select! {
                    biased;
                    () = self.stopped.cancelled() => {}
                    _ = sender.send((json, payload)) => {}
                }
                self.last_seen.store(now_ms(), Ordering::Relaxed);
                self.read_backpressure.store(false, Ordering::Release);
            }
            Some((Some(callback), None)) => callback(json, payload),
            _ => {}
        }
    }

    fn complete(&self, inner: &Weak<Inner>, kind: u8, id: u32, json: Json, payload: Vec<u8>) {
        let request = lock(&self.pending).remove(&id);
        let Some(request) = request else { return };
        let result = if kind == RESULT {
            if request.hello {
                self.hello_received.store(true, Ordering::Release);
            }
            let cleanup = request
                .close_abandoned_handle
                .then(|| handle_id(&json))
                .flatten()
                .map(|handle| (inner.clone(), self.id, handle));
            Ok(ReceivedReply {
                reply: Some(Reply {
                    json,
                    payload,
                    session: self.id,
                }),
                cleanup,
            })
        } else {
            Err(RemoteError::new(json))
        };
        let _ = request.reply.send(result);
    }
}

fn handle_id(json: &Json) -> Option<u64> {
    json.get("handle").and_then(Value::as_u64)
}

pub(super) fn now_ms() -> i64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as i64
}

fn frame_size(bytes: usize) -> u32 {
    u32::try_from(bytes).expect("protocol frame size fits u32")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stdin_byte_budget_is_enforced_before_the_frame_count_limit() {
        let (sender, _receiver) = mpsc::channel(STDIN_CAPACITY);
        let session = Session::new(1, sender);
        let max_frame_size = super::super::wire::MAX_FRAME + 4;
        let mut permits = Vec::new();
        for _ in 0..3 {
            permits.push(
                session
                    .try_reserve_write(max_frame_size)
                    .expect("frame fits the budget"),
            );
        }
        let error = session
            .try_reserve_write(max_frame_size)
            .err()
            .expect("the fourth frame would exceed 64 MiB");
        assert_eq!(error.code, "EAGAIN");
        drop(permits.pop());
        assert!(session.try_reserve_write(max_frame_size).is_ok());
    }
}
