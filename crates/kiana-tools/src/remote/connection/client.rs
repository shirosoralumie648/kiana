use std::sync::atomic::AtomicU32;

use tokio_util::sync::CancellationToken;

use super::session::{CancelMode, Events, Outgoing, Session};
use super::start::SshStartup;
use super::wire::{close_body, request_frame};
use super::*;
use crate::remote::SharedResult;
use crate::remote::ssh::{SshOperationControl, SshTarget};

#[derive(Clone)]
pub(super) struct Ready {
    pub(super) info: RemoteInfo,
    pub(super) session: Arc<Session>,
}

type Starting = SharedResult<Result<Ready, RemoteError>>;

#[derive(Default)]
struct State {
    session: Option<Arc<Session>>,
    ready: Option<Ready>,
    starting: Option<Starting>,
    sessions: u64,
    reaping: Vec<CancellationToken>,
}

pub(super) struct Inner {
    options: ConnectionOptions,
    ssh_startup: Option<Arc<SshStartup>>,
    state: Mutex<State>,
    pub(super) next_id: AtomicU32,
    shutdown: CancellationToken,
}

/// 惰性连接到一个 kiana-env daemon。连接丢失后，未绑定会话的请求可以重连。
///
/// 可用 `Arc<Connection>` 共享连接。最后一个所有者被释放时关闭传输并回收子进程。
pub struct Connection {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Connection").finish_non_exhaustive()
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

impl Connection {
    /// 只保存启动选项，首次请求时再启动 daemon。
    pub fn new(options: impl Into<ConnectionOptions>) -> Self {
        Self::with_startup(options.into(), None)
    }

    pub(in crate::remote) fn with_ssh_startup(
        options: ConnectionOptions,
        target: SshTarget,
        control: SshOperationControl,
    ) -> Self {
        Self::with_startup(options, Some(Arc::new(SshStartup { target, control })))
    }

    fn with_startup(options: ConnectionOptions, ssh_startup: Option<Arc<SshStartup>>) -> Self {
        Self {
            inner: Arc::new(Inner {
                options,
                ssh_startup,
                state: Mutex::new(State::default()),
                next_id: AtomicU32::new(1),
                shutdown: CancellationToken::new(),
            }),
        }
    }

    #[cfg(all(test, unix))]
    pub(super) fn set_next_id(&self, id: u32) {
        self.inner
            .next_id
            .store(id, std::sync::atomic::Ordering::Relaxed);
    }

    /// 按需建立连接，返回握手信息。
    pub async fn info(&self) -> Result<RemoteInfo, RemoteError> {
        self.info_and_session().await.map(|(info, _)| info)
    }

    /// 按需建立连接，返回当前 daemon 的会话 ID。
    pub async fn session(&self) -> Result<u64, RemoteError> {
        Ok(self.inner.connect().await?.session.id)
    }

    pub(in crate::remote) async fn info_and_session(
        &self,
    ) -> Result<(RemoteInfo, u64), RemoteError> {
        let ready = self.inner.connect().await?;
        Ok((ready.info, ready.session.id))
    }

    /// 查看当前会话是否已完成握手并仍然存活。
    pub fn is_alive(&self) -> bool {
        !self.inner.shutdown.is_cancelled()
            && lock(&self.inner.state)
                .ready
                .as_ref()
                .is_some_and(|ready| ready.session.is_live())
    }

    /// 发一个请求。指定会话时，只允许在该会话发送。
    pub async fn request(
        &self,
        op: &str,
        json: Json,
        options: RequestOptions,
    ) -> Result<Reply, RemoteError> {
        self.request_with_events(op, json, options, None).await
    }

    pub(in crate::remote) async fn request_with_events(
        &self,
        op: &str,
        json: Json,
        mut options: RequestOptions,
        events: Option<Events>,
    ) -> Result<Reply, RemoteError> {
        let bytes = request_frame(op, json, options.payload.take())?;
        self.request_session(options.session)
            .await?
            .send(&self.inner, op, bytes, options, events, false)
            .await
    }

    pub(in crate::remote) async fn request_with_abandoned_handle(
        &self,
        op: &str,
        json: Json,
        mut options: RequestOptions,
    ) -> Result<Reply, RemoteError> {
        let bytes = request_frame(op, json, options.payload.take())?;
        self.request_session(options.session)
            .await?
            .send(&self.inner, op, bytes, options, None, true)
            .await
    }

    async fn request_session(&self, session_id: Option<u64>) -> Result<Arc<Session>, RemoteError> {
        match session_id {
            Some(id) => self.inner.session(id).ok_or_else(lost),
            None => Ok(self.inner.connect().await?.session),
        }
    }

    /// 永久关闭连接。子进程的信号升级与回收由后台任务完成。
    pub fn close(&self) {
        self.inner.close();
    }

    pub(in crate::remote) async fn close_and_wait(&self) {
        self.close();
        let (starting, reaping) = {
            let state = lock(&self.inner.state);
            (state.starting.clone(), state.reaping.clone())
        };
        if let Some(starting) = starting {
            starting.wait().await;
        }
        for reaped in reaping {
            reaped.cancelled().await;
        }
    }

    /// 终止 exec 的进程组，保留 daemon 返回的退出状态。
    pub fn kill(&self, id: u32, session: u64) {
        self.inner.cancel(id, session, CancelMode::Kill);
    }

    pub(in crate::remote) fn cancel(&self, id: u32, session: u64) {
        self.inner.cancel(id, session, CancelMode::Abort);
    }

    /// 同步入队，返回只等待结果的 future。连续调用按入队顺序发送。
    pub(in crate::remote) fn request_now(
        &self,
        session_id: u64,
        op: &str,
        json: Json,
        options: RequestOptions,
    ) -> ReplyNow {
        self.inner.request_now(session_id, op, json, options, false)
    }

    pub(in crate::remote) fn close_handle_now(&self, session_id: u64, handle_id: u64) -> ReplyNow {
        self.inner.close_handle_now(session_id, handle_id)
    }

    /// 同步入队，丢弃回复。终端输入的队列失效时关闭会话，让调用方看见断连。
    pub(in crate::remote) fn request_detached(
        &self,
        op: &str,
        json: Json,
        options: RequestOptions,
    ) {
        if let Some(id) = options.session {
            drop(self.inner.request_now(id, op, json, options, true));
        }
    }
}

impl Inner {
    async fn connect(self: &Arc<Self>) -> Result<Ready, RemoteError> {
        let starting = {
            let mut state = lock(&self.state);
            if self.shutdown.is_cancelled() {
                return Err(closed());
            }
            if let Some(ready) = &state.ready
                && ready.session.is_live()
            {
                return Ok(ready.clone());
            }
            if let Some(starting) = &state.starting {
                starting.clone()
            } else {
                let (sender, starting) = SharedResult::new();
                state.starting = Some(starting.clone());
                let weak = Arc::downgrade(self);
                let options = self.options.clone();
                let ssh_startup = self.ssh_startup.clone();
                let shutdown = self.shutdown.clone();
                tokio::spawn(async move {
                    let result =
                        super::start::run(weak.clone(), options, ssh_startup, shutdown).await;
                    if let Some(inner) = weak.upgrade() {
                        inner.finish_start(&result);
                    }
                    sender.send(result);
                });
                starting
            }
        };
        starting.wait().await.unwrap_or_else(|| Err(lost()))
    }

    fn finish_start(&self, result: &Result<Ready, RemoteError>) {
        let mut state = lock(&self.state);
        state.starting = None;
        if let Ok(ready) = result
            && ready.session.is_live()
        {
            state.ready = Some(ready.clone());
        }
    }

    fn close(&self) {
        self.shutdown.cancel();
        let session = lock(&self.state).session.clone();
        if let Some(session) = session {
            self.teardown(&session, closed());
        }
    }

    fn session(&self, id: u64) -> Option<Arc<Session>> {
        lock(&self.state)
            .session
            .as_ref()
            .filter(|session| session.id == id && session.is_live())
            .cloned()
    }

    pub(super) fn install(
        &self,
        stdin: tokio::sync::mpsc::Sender<Outgoing>,
    ) -> Result<Arc<Session>, RemoteError> {
        let mut state = lock(&self.state);
        if self.shutdown.is_cancelled() {
            return Err(closed());
        }
        state.sessions += 1;
        let session = Arc::new(Session::new(state.sessions, stdin));
        state.reaping.retain(|token| !token.is_cancelled());
        state.reaping.push(session.reaped.clone());
        state.session = Some(session.clone());
        Ok(session)
    }

    pub(super) fn teardown(&self, session: &Arc<Session>, error: RemoteError) {
        if !session.stop(error.clone()) {
            return;
        }
        let mut state = lock(&self.state);
        if state
            .session
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, session))
        {
            state.session = None;
            state.ready = None;
        }
    }

    fn cancel(self: &Arc<Self>, id: u32, session: u64, mode: CancelMode) {
        if let Some(session) = self.session(session) {
            session.cancel(self, id, mode);
        }
    }

    pub(super) fn begin_hello(
        self: &Arc<Self>,
        session: &Arc<Session>,
        bytes: Vec<u8>,
    ) -> ReplyNow {
        let started = session.begin_now(self, "hello", bytes, RequestOptions::default());
        Box::pin(async move { started?.wait().await })
    }

    pub(super) fn close_handle_now(self: &Arc<Self>, session: u64, handle: u64) -> ReplyNow {
        self.request_now(
            session,
            "close",
            close_body(handle),
            RequestOptions::default(),
            true,
        )
    }

    fn request_now(
        self: &Arc<Self>,
        session: u64,
        op: &str,
        json: Json,
        mut options: RequestOptions,
        required: bool,
    ) -> ReplyNow {
        let result = (|| {
            let bytes = request_frame(op, json, options.payload.take())?;
            let session = self.session(session).ok_or_else(lost)?;
            let result = session.begin_now(self, op, bytes, options);
            if required && let Err(error) = &result {
                self.teardown(&session, RemoteError::lost(error.message().to_owned()));
            }
            result
        })();
        Box::pin(async move { result?.wait().await })
    }
}
