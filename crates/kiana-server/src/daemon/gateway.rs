//! Adapts HTTP, SSE, and WebSocket connections to the v3 control dispatcher.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use kiana_ext_api::types::ExtensionMode;
use kiana_session::agent_session::{AgentSession, AgentSessionUnsubscribe, ExtensionBindings};
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_session_core::work_protocol::{errors::ErrorCode, hello::Limits};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore, mpsc, oneshot};
use tokio::task::{JoinSet, LocalSet};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use crate::event_feed::EventFeed;
use crate::logging::stderr_line;
use crate::v3_control::{Connection, LiveAdapter, V3Dispatcher};
use crate::v3_control::{dispatcher::error_frame, traits::wire_error};

use super::control::ControlClock;
use super::transport::{
    IdeError, LocalHttp, SpaceSessionFactory,
    cockpit::Cockpit,
    fleet_api::{self, FleetApi, FleetRequest},
    tool_paths,
};
use super::ui_bridge::HttpExtensionUiContext;
use super::work_http::{WorkRequest, space_session_unavailable};

#[path = "local_control.rs"]
pub(super) mod local_control;
use local_control::LocalControl;

const MAX_DISPATCHES: usize = 16;
const MAX_QUEUED_REQUESTS: usize = 64;
const CONTROL_TICK_INTERVAL: Duration = Duration::from_secs(1);

type Dispatcher = V3Dispatcher<LiveAdapter, ControlClock>;

enum Dispatch {
    Standard(Box<Dispatcher>),
    Local(Box<LocalSessions>),
}

pub(super) struct ControlGateway(mpsc::Sender<ControlRequest>);

struct ControlRequest {
    input: ControlInput,
    client: Arc<Connection>,
    cancel: CancellationToken,
    response: oneshot::Sender<ControlOutput>,
}

enum ControlInput {
    Rpc(Value),
    Work(WorkRequest),
    Fleet(FleetRequest),
}

enum ControlOutput {
    Frame(Value),
    Fleet(Result<Value, IdeError>),
}

impl ControlGateway {
    pub(super) fn offline(clock: ControlClock, shutdown: CancellationToken) -> Self {
        let (sender, receiver) = mpsc::channel(MAX_QUEUED_REQUESTS);
        // Explicit standalone control also works when the caller has no LocalSet.
        let worker = std::thread::Builder::new()
            .name("kiana-daemon-control".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        stderr_line(format_args!("daemon control runtime unavailable: {error}"));
                        return;
                    }
                };
                let dispatcher = new_dispatcher(LiveAdapter::dynamic(|| None), clock, &shutdown);
                LocalSet::new().block_on(
                    &runtime,
                    dispatch_local(Dispatch::Standard(Box::new(dispatcher)), receiver, shutdown),
                );
            });
        if let Err(error) = worker {
            stderr_line(format_args!("daemon control worker unavailable: {error}"));
        }
        Self(sender)
    }

    pub(super) fn live(
        clock: ControlClock,
        adapter: LiveAdapter,
        shutdown: CancellationToken,
    ) -> Self {
        let (sender, receiver) = mpsc::channel(MAX_QUEUED_REQUESTS);
        let dispatcher = new_dispatcher(adapter, clock, &shutdown);
        tokio::task::spawn_local(dispatch_local(
            Dispatch::Standard(Box::new(dispatcher)),
            receiver,
            shutdown,
        ));
        Self(sender)
    }

    pub(super) fn local_http(
        clock: ControlClock,
        session: AgentSession,
        feed: EventFeed,
        local: Arc<LocalHttp>,
        initial_root: &Path,
        open: Option<SpaceSessionFactory>,
        shutdown: CancellationToken,
    ) -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel(MAX_QUEUED_REQUESTS);
        let initial = LocalSession::new(
            session,
            local.ide.default_space_id().to_owned(),
            Arc::clone(&clock),
            feed.clone(),
            Arc::clone(&local),
            initial_root,
            &shutdown,
        )?;
        tokio::task::spawn_local(async move {
            tokio::select! {
                biased;
                () = shutdown.cancelled() => return,
                () = initial.bind_extensions() => {}
            }
            let sessions = LocalSessions {
                initial,
                spaces: Mutex::default(),
                open,
                local,
                clock,
                feed,
                shutdown: shutdown.clone(),
            };
            dispatch_local(Dispatch::Local(Box::new(sessions)), receiver, shutdown).await;
        });
        Ok(Self(sender))
    }

    pub(super) async fn dispatch(
        &self,
        client: Arc<Connection>,
        frame: Value,
        cancel: CancellationToken,
    ) -> Option<Value> {
        match self.send(client, ControlInput::Rpc(frame), cancel).await? {
            ControlOutput::Frame(frame) => Some(frame),
            ControlOutput::Fleet(_) => None,
        }
    }

    pub(super) async fn dispatch_work(
        &self,
        client: Arc<Connection>,
        request: WorkRequest,
        cancel: CancellationToken,
    ) -> Option<Value> {
        match self
            .send(client, ControlInput::Work(request), cancel)
            .await?
        {
            ControlOutput::Frame(frame) => Some(frame),
            ControlOutput::Fleet(_) => None,
        }
    }

    pub(super) async fn dispatch_fleet(
        &self,
        client: Arc<Connection>,
        request: FleetRequest,
        cancel: CancellationToken,
    ) -> Option<Result<Value, IdeError>> {
        match self
            .send(client, ControlInput::Fleet(request), cancel)
            .await?
        {
            ControlOutput::Fleet(result) => Some(result),
            ControlOutput::Frame(_) => None,
        }
    }

    async fn send(
        &self,
        client: Arc<Connection>,
        input: ControlInput,
        cancel: CancellationToken,
    ) -> Option<ControlOutput> {
        let (response, reply) = oneshot::channel();
        self.0
            .try_send(ControlRequest {
                input,
                client,
                cancel: cancel.clone(),
                response,
            })
            .ok()?;
        tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            reply = reply => reply.ok(),
        }
    }
}

fn new_dispatcher(
    adapter: LiveAdapter,
    clock: ControlClock,
    shutdown: &CancellationToken,
) -> Dispatcher {
    Dispatcher::with_clock(
        adapter
            .with_clock(Arc::clone(&clock))
            .with_shutdown(shutdown.clone()),
        clock,
        Limits::default(),
    )
}

struct EventBinding(Option<AgentSessionUnsubscribe>);

impl Drop for EventBinding {
    fn drop(&mut self) {
        if let Some(unsubscribe) = self.0.take() {
            unsubscribe();
        }
    }
}

struct LocalSession {
    session: AgentSession,
    control: Arc<LocalControl>,
    cockpit: Cockpit,
    fleet: FleetApi,
    _events: EventBinding,
    _cockpit_events: EventBinding,
    _ui_shutdown: tokio_util::sync::DropGuard,
}

impl LocalSession {
    fn new(
        session: AgentSession,
        space_id: String,
        clock: ControlClock,
        feed: EventFeed,
        local: Arc<LocalHttp>,
        root: &Path,
        shutdown: &CancellationToken,
    ) -> io::Result<Self> {
        let fleet = FleetApi::new(
            space_id.clone(),
            root,
            session.clone(),
            feed.clone(),
            shutdown.child_token(),
        )?;
        tool_paths::confine_file_tools(&session, root);
        let ui_shutdown = shutdown.child_token();
        session.set_extension_ui(
            Arc::new(HttpExtensionUiContext::new(
                Arc::clone(&local.ui),
                feed.clone(),
                space_id.clone(),
                session.session_id(),
                ui_shutdown.clone(),
            )),
            ExtensionMode::Rpc,
        );
        let control = Arc::new(LocalControl::new(
            session.clone(),
            clock,
            shutdown,
            &space_id,
            &feed,
            Arc::clone(&local.ide),
        ));
        let cockpit = Cockpit::new(session.clone(), space_id, feed, local);
        let _events = EventBinding(Some(control.subscribe()));
        let _cockpit_events = EventBinding(Some(cockpit.subscribe()));
        Ok(Self {
            session,
            control,
            cockpit,
            fleet,
            _events,
            _cockpit_events,
            _ui_shutdown: ui_shutdown.drop_guard(),
        })
    }

    async fn bind_extensions(&self) {
        self.session
            .bind_extensions(ExtensionBindings::default())
            .await;
    }

    async fn dispatch(
        &self,
        client: &Connection,
        frame: Value,
        cancel: &CancellationToken,
    ) -> Value {
        let work_command = frame["method"] == "work.command";
        let result = self
            .cockpit
            .dispatch(&self.control, client, frame, cancel)
            .await;
        if work_command && result.get("result").is_some() {
            self.control.publish_work_updated();
        }
        result
    }
}

struct LocalSessions {
    initial: LocalSession,
    spaces: Mutex<HashMap<String, (Rc<LocalSession>, AgentSessionRuntime)>>,
    open: Option<SpaceSessionFactory>,
    local: Arc<LocalHttp>,
    clock: ControlClock,
    feed: EventFeed,
    shutdown: CancellationToken,
}

impl LocalSessions {
    async fn tick(&self, cancel: &CancellationToken) {
        let additional = self
            .spaces
            .lock()
            .await
            .values()
            .map(|(session, _)| Rc::clone(session))
            .collect::<Vec<_>>();
        let sessions = std::iter::once(&self.initial).chain(additional.iter().map(Rc::as_ref));
        futures::future::join_all(sessions.map(|session| session.control.tick(cancel))).await;
    }

    async fn dispatch_work(
        &self,
        client: &Connection,
        request: WorkRequest,
        cancel: &CancellationToken,
    ) -> Value {
        let result = if let Some(space) = request.space_id.as_deref()
            && space != self.local.ide.default_space_id()
        {
            if client.expires_at_ms().is_some() {
                return error_frame("", wire_error(ErrorCode::CapabilityDenied));
            }
            if self.open.is_none() {
                return error_frame("", space_session_unavailable());
            }
            match self.session(space, cancel).await {
                Ok(local) => local.control.work_http(request.action, cancel).await,
                Err(code) => Err(wire_error(code)),
            }
        } else {
            self.initial.control.work_http(request.action, cancel).await
        };
        match result {
            Ok(result) => json!({"result": result}),
            Err(error) => error_frame("", error),
        }
    }

    async fn dispatch_fleet(
        &self,
        client: &Connection,
        request: FleetRequest,
        cancel: &CancellationToken,
    ) -> Result<Value, IdeError> {
        if let Some(space) = request.space_id.as_deref()
            && space != self.local.ide.default_space_id()
        {
            if client.expires_at_ms().is_some() {
                return Err(fleet_api::space_error(ErrorCode::CapabilityDenied));
            }
            let session = self
                .session(space, cancel)
                .await
                .map_err(fleet_api::space_error)?;
            return session.fleet.execute(request, cancel).await;
        }
        self.initial.fleet.execute(request, cancel).await
    }

    async fn dispatch(
        &self,
        client: &Connection,
        mut frame: Value,
        cancel: &CancellationToken,
    ) -> Value {
        let selected = frame
            .get_mut("params")
            .and_then(Value::as_object_mut)
            .and_then(|params| params.remove("space_id"));
        let Some(selected) = selected else {
            return self.initial.dispatch(client, frame, cancel).await;
        };
        let id = frame["id"].as_str().unwrap_or_default();
        let Some(space_id) = selected.as_str().filter(|space| !space.is_empty()) else {
            return error_frame(id, wire_error(ErrorCode::InvalidParams));
        };
        if space_id == self.local.ide.default_space_id() {
            return self.initial.dispatch(client, frame, cancel).await;
        }
        if client.schema() == 0 {
            return error_frame(id, wire_error(ErrorCode::NotInitialized));
        }
        if client.expires_at_ms().is_some() {
            return error_frame(id, wire_error(ErrorCode::CapabilityDenied));
        }
        let session = match self.session(space_id, cancel).await {
            Ok(session) => session,
            Err(code) => return error_frame(id, wire_error(code)),
        };
        session.dispatch(client, frame, cancel).await
    }

    async fn session(
        &self,
        space_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Rc<LocalSession>, ErrorCode> {
        let open = self.open.as_ref().ok_or(ErrorCode::FeatureDeferred)?;
        let mut spaces = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(ErrorCode::Invalid),
            spaces = self.spaces.lock() => spaces,
        };
        let root = self
            .local
            .ide
            .trusted_session_root(space_id)
            .map_err(|error| match error.status() {
                hyper::StatusCode::NOT_FOUND => ErrorCode::NotFound,
                _ => ErrorCode::CapabilityDenied,
            })?;
        if let Some((session, _)) = spaces.get(space_id) {
            return Ok(Rc::clone(session));
        }
        let runtime = open(root.clone()).await?;
        let session = runtime.session();
        if std::path::Path::new(&session.session_cwd()) != root
            || !session.settings_manager().is_project_trusted()
        {
            runtime.dispose().await;
            return Err(ErrorCode::CapabilityDenied);
        }
        let session = match LocalSession::new(
            session,
            space_id.to_owned(),
            Arc::clone(&self.clock),
            self.feed.clone(),
            Arc::clone(&self.local),
            &root,
            &self.shutdown,
        ) {
            Ok(session) => Rc::new(session),
            Err(_) => {
                runtime.dispose().await;
                return Err(ErrorCode::Invalid);
            }
        };
        session.bind_extensions().await;
        spaces.insert(space_id.to_owned(), (Rc::clone(&session), runtime));
        Ok(session)
    }

    async fn dispose(&self) {
        let spaces = std::mem::take(&mut *self.spaces.lock().await);
        for (_, (_, runtime)) in spaces {
            runtime.dispose().await;
        }
    }
}

async fn dispatch_local(
    dispatcher: Dispatch,
    mut receiver: mpsc::Receiver<ControlRequest>,
    shutdown: CancellationToken,
) {
    let _cancel_turns = shutdown.clone().drop_guard();
    let dispatcher = Rc::new(dispatcher);
    let _events = match &*dispatcher {
        Dispatch::Standard(dispatcher) => EventBinding(dispatcher.bind_live_events()),
        Dispatch::Local(_) => EventBinding(None),
    };
    let capacity = Arc::new(Semaphore::new(MAX_DISPATCHES));
    let mut tasks = JoinSet::new();
    let ticking = tick_dispatchers(&dispatcher, &shutdown);
    tokio::pin!(ticking);

    loop {
        tokio::select! {
            biased;
            () = shutdown.cancelled() => break,
            () = &mut ticking => break,
            _ = tasks.join_next(), if !tasks.is_empty() => {}
            admitted = async {
                let permit = Arc::clone(&capacity).acquire_owned().await.ok()?;
                Some((permit, receiver.recv().await?))
            } => {
                let Some((permit, request)) = admitted else { break };
                let dispatcher = Rc::clone(&dispatcher);
                tasks.spawn_local(async move {
                    let _permit = permit;
                    if !request.cancel.is_cancelled() {
                        let frame = match (&*dispatcher, request.input) {
                            (Dispatch::Local(sessions), ControlInput::Rpc(frame)) => {
                                ControlOutput::Frame(sessions.dispatch(&request.client, frame, &request.cancel).await)
                            }
                            (Dispatch::Local(sessions), ControlInput::Work(work)) => {
                                ControlOutput::Frame(sessions.dispatch_work(&request.client, work, &request.cancel).await)
                            }
                            (Dispatch::Local(sessions), ControlInput::Fleet(fleet)) => {
                                ControlOutput::Fleet(sessions.dispatch_fleet(&request.client, fleet, &request.cancel).await)
                            }
                            (Dispatch::Standard(dispatcher), ControlInput::Rpc(frame)) => {
                                ControlOutput::Frame(dispatcher.dispatch(&request.client, frame, &request.cancel).await)
                            }
                            (Dispatch::Standard(_), ControlInput::Work(_)) => {
                                ControlOutput::Frame(error_frame("", space_session_unavailable()))
                            }
                            (Dispatch::Standard(_), ControlInput::Fleet(_)) => {
                                ControlOutput::Fleet(Err(fleet_api::space_error(ErrorCode::FeatureDeferred)))
                            }
                        };
                        let _ = request.response.send(frame);
                    }
                });
            }
        }
    }
    shutdown.cancel();
    tasks.shutdown().await;
    match &*dispatcher {
        Dispatch::Standard(dispatcher) => dispatcher.stop_live_turns(),
        Dispatch::Local(sessions) => sessions.dispose().await,
    }
}

async fn tick_dispatchers(dispatcher: &Dispatch, shutdown: &CancellationToken) {
    let mut interval = tokio::time::interval(CONTROL_TICK_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
    while !shutdown.is_cancelled() {
        interval.tick().await;
        match dispatcher {
            Dispatch::Standard(dispatcher) => {
                let _ = dispatcher.tick(shutdown).await;
            }
            Dispatch::Local(sessions) => sessions.tick(shutdown).await,
        }
    }
}
