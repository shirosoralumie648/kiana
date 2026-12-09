//! Remote filesystem watches. A live watcher retries lost connections and reports an overflow
//! after reattaching. Closing or dropping it cancels the active watch and stops reconnecting.

use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use crate::remote::context::{AbortSignal, Context};
use crate::remote::env::{
    FileError, FileErrorCode, WatchCallback, WatchChange, WatchMode, WatchTarget,
};
use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::remote::SharedResult;
use crate::remote::connection::{
    Connection, Json, RemoteError, ReplyNow, RequestOptions, closed_error, is_connection_lost,
};
use crate::remote::errors::{EnvError, to_file_error};
use crate::remote::js_string_of;

mod body;
use body::watch_body;

const RECONNECT_FIRST: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

type Opening = oneshot::Sender<Result<(), RemoteError>>;
type Ready = Mutex<Option<oneshot::Sender<()>>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Optional daemon-side watch settings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RemoteWatchOptions {
    /// Watch mode. The daemon chooses a default when omitted and may fall back to polling.
    pub mode: Option<WatchMode>,
    /// Interval between polling snapshots in milliseconds. The daemon defaults to 2000.
    pub poll_interval_ms: Option<f64>,
    /// Directory budget shared by all targets. The daemon defaults to 10,000.
    pub max_directories: Option<usize>,
}

struct WatcherState {
    connection: Arc<Connection>,
    targets: Vec<WatchTarget>,
    on_change: WatchCallback,
    options: RemoteWatchOptions,
    mode: Mutex<WatchMode>,
    stop: CancellationToken,
    registration: Mutex<()>,
}

impl WatcherState {
    fn deliver(&self, change: WatchChange) {
        if !self.stop.is_cancelled() {
            let _ =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.on_change)(change)));
        }
    }

    fn stop(&self) {
        let _registration = lock(&self.registration);
        self.stop.cancel();
    }
}

/// A daemon-backed filesystem watch. Dropping it cancels the watch, including during startup.
pub struct RemoteWatcher {
    state: Arc<WatcherState>,
    finished: SharedResult<()>,
}

impl std::fmt::Debug for RemoteWatcher {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RemoteWatcher")
            .field("mode", &self.mode())
            .finish_non_exhaustive()
    }
}

impl RemoteWatcher {
    /// Start watching already resolved absolute paths. Returns after the daemon reports readiness.
    pub async fn open(
        connection: Arc<Connection>,
        targets: Vec<WatchTarget>,
        on_change: WatchCallback,
        options: RemoteWatchOptions,
    ) -> Result<RemoteWatcher, RemoteError> {
        let (opening, ready) = oneshot::channel();
        let stop = CancellationToken::new();
        let state = Arc::new(WatcherState {
            connection,
            targets,
            on_change,
            options,
            mode: Mutex::new(WatchMode::Native),
            stop: stop.clone(),
            registration: Mutex::new(()),
        });
        let (done, finished) = SharedResult::new();
        let weak = Arc::downgrade(&state);
        let watcher = Self { state, finished };
        tokio::spawn(async move {
            watch_loop(weak, stop, opening).await;
            done.send(());
        });
        ready.await.map_err(|_| closed_error())??;
        Ok(watcher)
    }

    /// The mode last reported by the daemon.
    pub fn mode(&self) -> WatchMode {
        *lock(&self.state.mode)
    }

    /// Cancel the watch and wait for its request to settle. This is idempotent.
    pub async fn close(&self) {
        self.state.stop();
        let _ = self.finished.wait().await;
    }
}

impl Drop for RemoteWatcher {
    fn drop(&mut self) {
        self.state.stop();
    }
}

#[async_trait]
impl crate::remote::env::FileWatcher for RemoteWatcher {
    fn mode(&self) -> WatchMode {
        RemoteWatcher::mode(self)
    }

    async fn close(&self, _context: &dyn Context) {
        RemoteWatcher::close(self).await;
    }
}

async fn watch_loop(state: Weak<WatcherState>, stop: CancellationToken, opening: Opening) {
    let mut opening = Some(opening);
    let mut delay = RECONNECT_FIRST;
    loop {
        let Err(error) = watch_once(&state, &stop, &mut opening, &mut delay).await else {
            return;
        };
        if let Some(opening) = opening.take() {
            let _ = opening.send(Err(error));
            return;
        }
        if !is_connection_lost(&error) {
            if let Some(state) = state.upgrade() {
                state.deliver(WatchChange::Error(to_file_error(
                    EnvError::Remote(error),
                    None,
                )));
            }
            return;
        }
        tokio::select! {
            () = stop.cancelled() => return,
            () = tokio::time::sleep(delay) => delay = (delay * 2).min(RECONNECT_MAX),
        }
    }
}

async fn watch_once(
    state: &Weak<WatcherState>,
    stop: &CancellationToken,
    opening: &mut Option<Opening>,
    delay: &mut Duration,
) -> Result<(), RemoteError> {
    let (ready, mut started) = oneshot::channel();
    let ready = Arc::new(Mutex::new(Some(ready)));
    let abort = AbortSignal::new();
    let Some(mut reply) = register_watch(state, Arc::clone(&ready), abort.clone()).await? else {
        return Ok(());
    };
    let settled = tokio::select! {
        biased;
        () = stop.cancelled() => {
            abort.abort_without_reason();
            let _ = reply.await;
            return Ok(());
        }
        started = &mut started => {
            started.map_err(|_| closed_error())?;
            None
        }
        result = &mut reply => {
            if started.try_recv().is_err() {
                result?;
                return Err(RemoteError::new(Json::from_iter([
                    ("code".to_owned(), Value::from("EPROTO")),
                    ("message".to_owned(), Value::from("Watch request completed without a ready event")),
                ])));
            }
            Some(result)
        }
    };
    if let Some(opening) = opening.take() {
        let _ = opening.send(Ok(()));
    } else if let Some(state) = state.upgrade() {
        state.deliver(WatchChange::Overflow);
    }
    *delay = RECONNECT_FIRST;
    if let Some(result) = settled {
        return result.map(|_| ());
    }
    tokio::select! {
        biased;
        () = stop.cancelled() => {
            abort.abort_without_reason();
            let _ = reply.await;
            Ok(())
        }
        result = &mut reply => result.map(|_| ()),
    }
}

async fn register_watch(
    state: &Weak<WatcherState>,
    ready: Arc<Ready>,
    abort: AbortSignal,
) -> Result<Option<ReplyNow>, RemoteError> {
    let Some(state) = state.upgrade() else {
        return Ok(None);
    };
    let session = tokio::select! {
        () = state.stop.cancelled() => return Ok(None),
        session = state.connection.session() => session?,
    };
    let _registration = lock(&state.registration);
    if state.stop.is_cancelled() {
        return Ok(None);
    }
    let callback_state = Arc::downgrade(&state);
    Ok(Some(state.connection.request_now(
        session,
        "watch",
        watch_body(&state),
        RequestOptions {
            signal: Some(abort),
            on_event: Some(Arc::new(move |event, _| {
                if let Some(state) = callback_state.upgrade() {
                    watch_event(&state, &ready, &event);
                }
            })),
            ..RequestOptions::default()
        },
    )))
}

fn watch_event(state: &WatcherState, ready: &Ready, event: &Json) {
    let polling = event.get("mode").and_then(Value::as_str) == Some("polling");
    match event.get("kind").and_then(Value::as_str) {
        Some("ready") => {
            *lock(&state.mode) = if polling {
                WatchMode::Polling
            } else {
                WatchMode::Native
            };
            if let Some(ready) = lock(ready).take() {
                let _ = ready.send(());
            }
        }
        Some("change") => {
            if polling {
                *lock(&state.mode) = WatchMode::Polling;
            }
            if event.get("overflow") == Some(&Value::Bool(true)) {
                state.deliver(WatchChange::Overflow);
            } else {
                let paths = event.get("paths").and_then(Value::as_array);
                let paths = paths.into_iter().flatten().filter_map(Value::as_str);
                state.deliver(WatchChange::Paths(paths.map(str::to_owned).collect()));
            }
        }
        Some("error") => {
            let code = if event.get("code").and_then(Value::as_str) == Some("permission_denied") {
                FileErrorCode::PermissionDenied
            } else {
                FileErrorCode::Invalid
            };
            state.deliver(WatchChange::Error(FileError::new(
                code,
                js_string_of(event.get("message")),
            )));
            state.stop();
        }
        _ => {}
    }
}
