//! Serves local desktop HTTP requests and their authenticated event streams.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use hyper::body::Incoming;
use hyper::header::{HeaderValue, ORIGIN};
use hyper::{Method, Request, Response, StatusCode};
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_session_core::work_protocol::{errors::ErrorCode, hello::ClientPurpose};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::daemon::control::{ControlPlane, json_status, rpc_error, token_invalid};
use crate::daemon::gateway::ControlGateway;
use crate::daemon::security::{self, one_header};
use crate::daemon::ui_bridge::{self, UiBridge};
use crate::daemon::work_http;
use crate::daemon::workspace_watch;
use crate::daemon::{
    DaemonControlOptions, DaemonServer, ServerBody, has_query_param, query_param, text_response,
};
use crate::event_feed::{EventChannel, FeedEvent};
use crate::v3_control::traits::SystemClock;

use super::{
    Transport,
    ide::{Ide, fleet_api, lsp_bridge::LspBridge, models_api, record, relations_api},
    is_websocket_upgrade,
    terminal::Terminals,
};

#[path = "cockpit.rs"]
pub(in crate::daemon) mod cockpit;

#[path = "diagnostics_http.rs"]
mod diagnostics_http;

pub(in crate::daemon) type SpaceSessionFactory = Rc<
    dyn Fn(
        PathBuf,
    ) -> kiana_ext_api::LocalBoxFuture<'static, Result<AgentSessionRuntime, ErrorCode>>,
>;

pub(in crate::daemon) struct LocalHttp {
    pub(in crate::daemon) ide: Arc<Ide>,
    pub(super) terminals: Terminals,
    lsp: Option<LspBridge>,
    models: models_api::ModelsApi,
    diagnostics: diagnostics_http::Diagnostics,
    agent_dir: PathBuf,
    pub(in crate::daemon) ui: Arc<UiBridge>,
}

impl DaemonServer {
    /// Enable the local IDE and bearer-authenticated control for a host session.
    /// Call this on a Tokio `LocalSet`, before serving the loopback listener.
    pub fn with_local_http(self, cwd: &Path, session: AgentSession) -> io::Result<Self> {
        self.configure_local_http(cwd, session, None, None)
    }

    /// Enable IDE LSP routes on the host session's shared language-server pool.
    pub fn with_local_http_and_lsp(self, cwd: &Path, session: AgentSession) -> io::Result<Self> {
        let lsp = LspBridge::new(&session);
        self.configure_local_http(cwd, session, Some(lsp), None)
    }

    /// Enable LSP and create agent sessions for newly selected trusted Spaces.
    pub fn with_local_http_lsp_and_spaces<Open, Opening>(
        self,
        cwd: &Path,
        session: AgentSession,
        open: Open,
    ) -> io::Result<Self>
    where
        Open: Fn(PathBuf) -> Opening + 'static,
        Opening: Future<Output = Result<AgentSessionRuntime, String>> + 'static,
    {
        self.with_local_http_space_factory(cwd, session, move |root| {
            let opening = open(root);
            async move { opening.await.map_err(|_| ErrorCode::Invalid) }
        })
    }

    /// Open trusted spaces with a typed failure code. Keep paths and storage details in host logs.
    pub fn with_local_http_space_factory<Open, Opening>(
        self,
        cwd: &Path,
        session: AgentSession,
        open: Open,
    ) -> io::Result<Self>
    where
        Open: Fn(PathBuf) -> Opening + 'static,
        Opening: Future<Output = Result<AgentSessionRuntime, ErrorCode>> + 'static,
    {
        let lsp = LspBridge::new(&session);
        self.configure_local_http(
            cwd,
            session,
            Some(lsp),
            Some(Rc::new(move |root| Box::pin(open(root)))),
        )
    }

    fn configure_local_http(
        mut self,
        cwd: &Path,
        session: AgentSession,
        lsp: Option<LspBridge>,
        open: Option<SpaceSessionFactory>,
    ) -> io::Result<Self> {
        let token = self
            .config
            .auth_token
            .clone()
            .filter(|token| !token.is_empty())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "local HTTP requires a bearer token",
                )
            })?;
        let agent_dir = session.settings_manager().agent_dir();
        let local = Arc::new(LocalHttp {
            ide: Arc::new(
                Ide::with_agent_dir(cwd, &agent_dir)?
                    .with_watch(self.feed.clone(), self.shutdown.child_token())?,
            ),
            terminals: Terminals::default(),
            lsp,
            models: models_api::ModelsApi::new(session.model_runtime().clone()),
            diagnostics: diagnostics_http::Diagnostics::new(
                agent_dir.clone(),
                cwd.to_owned(),
                token.clone(),
            ),
            agent_dir,
            ui: Arc::new(UiBridge::default()),
        });
        let options = DaemonControlOptions {
            serve_control: true,
            ..Default::default()
        };
        let clock: crate::daemon::control::ControlClock = Arc::new(SystemClock);
        let gateway = ControlGateway::local_http(
            Arc::clone(&clock),
            session,
            self.feed.clone(),
            Arc::clone(&local),
            cwd,
            open,
            self.shutdown.child_token(),
        )?;
        let control = ControlPlane::local_http(options, clock, gateway, local);
        control.register_bearer(ClientPurpose::DaemonRpc, token, None);
        self.control = Some(Arc::new(control));
        Ok(self)
    }

    pub(super) async fn handle_local(
        &self,
        request: Request<Incoming>,
        transport: Transport,
        cancel: CancellationToken,
        local: &LocalHttp,
        control: &ControlPlane,
    ) -> Response<ServerBody> {
        if !transport.endpoint.valid_host(&request) {
            return text_response(StatusCode::FORBIDDEN, "invalid host");
        }
        let path = request.uri().path();
        let is_control = matches!(path, "/pair" | "/rpc");
        let origin = match local_origin(&request) {
            Ok(origin) => origin,
            Err(()) if is_control => return token_invalid(),
            Err(()) => return text_response(StatusCode::FORBIDDEN, "invalid origin"),
        };
        let ide_path = path == "/api/v1/spaces" || path.starts_with("/api/v1/spaces/");
        let models_path = models_api::is_path(path);
        let fleet_path = fleet_api::is_path(path);
        let diagnostics = diagnostics_http::Endpoint::at(path);
        let work = work_http::Endpoint::at(path);
        let ui_respond = path == ui_bridge::RESPOND_PATH;
        let ui_pending = path == ui_bridge::PENDING_PATH;
        let response = if !self
            .admission
            .allow_source(transport.source, self.config.requests_per_source_per_minute)
        {
            text_response(StatusCode::TOO_MANY_REQUESTS, "too many requests")
        } else if request.method() == Method::OPTIONS {
            if let Some(methods) = local_api_methods(path) {
                security::preflight_response(&request, origin.as_ref(), methods)
            } else if ide_path {
                security::preflight_ide(&request, origin.as_ref())
            } else {
                security::preflight(&request, origin.as_ref(), is_control)
            }
        } else if let Some(endpoint) = diagnostics {
            if self.authorized_ide(&request, &transport, false) {
                local
                    .diagnostics
                    .route(endpoint, request.method(), &cancel)
                    .await
            } else {
                unauthorized_ide()
            }
        } else if let Some(work) = work {
            if !self.authorized_ide(&request, &transport, false) {
                unauthorized_ide()
            } else {
                self.route_work(work, request, transport, cancel, control)
                    .await
            }
        } else if ui_pending {
            if !self.authorized_ide(&request, &transport, false) {
                unauthorized_ide()
            } else if request.method() != Method::GET {
                text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")
            } else {
                local.ui.pending()
            }
        } else if ui_respond {
            self.route_ui_response(request, transport, &cancel, local)
                .await
        } else if models_path || fleet_path {
            if !self.authorized_ide(&request, &transport, false) {
                unauthorized_ide()
            } else if models_path {
                local
                    .models
                    .route(request, &cancel, self.config.body_timeout, &self.feed)
                    .await
            } else {
                self.route_fleet(request, transport, &cancel, control).await
            }
        } else if ide_path {
            self.route_ide(request, transport, cancel, local).await
        } else if path == "/rpc" && request.method() == Method::POST {
            if has_query_param(request.uri().query(), "token")
                || origin.is_none() && !self.authorized_bearer(&request)
            {
                token_invalid()
            } else {
                control
                    .rpc(
                        request,
                        transport.endpoint.port(),
                        cancel,
                        self.config.body_timeout,
                        self.config.requests_per_client_per_minute,
                    )
                    .await
            }
        } else if path == "/events/latest" && request.method() == Method::GET {
            if self.authorized_event_request(&request, &transport) {
                self.latest_local_page(&request)
            } else {
                text_response(StatusCode::UNAUTHORIZED, "unauthorized")
            }
        } else if path == "/events"
            && request.method() == Method::GET
            && request.headers().contains_key(hyper::header::UPGRADE)
            && !is_websocket_upgrade(&request)
        {
            text_response(StatusCode::BAD_REQUEST, "invalid WebSocket upgrade")
        } else {
            self.route(request, transport, cancel).await
        };
        security::with_cors(response, origin)
    }

    async fn route_ui_response(
        &self,
        request: Request<Incoming>,
        transport: Transport,
        cancel: &CancellationToken,
        local: &LocalHttp,
    ) -> Response<ServerBody> {
        if !self.authorized_ide(&request, &transport, false) {
            unauthorized_ide()
        } else if request.method() != Method::POST {
            text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")
        } else if !crate::daemon::control::json_content_type(&request) {
            text_response(StatusCode::UNSUPPORTED_MEDIA_TYPE, "expected JSON")
        } else {
            local
                .ui
                .respond(request, cancel, self.config.body_timeout)
                .await
        }
    }

    async fn route_fleet(
        &self,
        request: Request<Incoming>,
        transport: Transport,
        cancel: &CancellationToken,
        control: &ControlPlane,
    ) -> Response<ServerBody> {
        use kiana_session_core::work_protocol::errors::ErrorCode;
        match control.authenticate(
            &request,
            transport.endpoint.port(),
            self.config.requests_per_client_per_minute,
        ) {
            Ok(client) => {
                fleet_api::route(
                    request,
                    client,
                    &control.gateway,
                    cancel,
                    self.config.body_timeout,
                )
                .await
            }
            Err(ErrorCode::RateLimited) => {
                rpc_error(StatusCode::TOO_MANY_REQUESTS, ErrorCode::RateLimited)
            }
            Err(_) => unauthorized_ide(),
        }
    }

    async fn route_work(
        &self,
        work: work_http::Endpoint,
        request: Request<Incoming>,
        transport: Transport,
        cancel: CancellationToken,
        control: &ControlPlane,
    ) -> Response<ServerBody> {
        use kiana_session_core::work_protocol::errors::ErrorCode;
        let client = match control.authenticate(
            &request,
            transport.endpoint.port(),
            self.config.requests_per_client_per_minute,
        ) {
            Ok(client) => client,
            Err(ErrorCode::RateLimited) => {
                return rpc_error(StatusCode::TOO_MANY_REQUESTS, ErrorCode::RateLimited);
            }
            Err(_) => return unauthorized_ide(),
        };
        work.route(
            request,
            client,
            &control.gateway,
            cancel,
            self.config.body_timeout,
        )
        .await
    }

    async fn route_ide(
        &self,
        request: Request<Incoming>,
        transport: Transport,
        cancel: CancellationToken,
        local: &LocalHttp,
    ) -> Response<ServerBody> {
        let mut parts = request.uri().path().split('/').skip(4);
        let space = parts.next().unwrap_or_default();
        let collection = parts.next();
        let item = parts.next();
        let tail = parts.next();
        let terminal = match (space, collection, item, tail) {
            (space, Some("terminals"), item, None) if !space.is_empty() => Some((space, item)),
            _ => None,
        };
        let lsp_route = !space.is_empty() && collection == Some("lsp") && tail.is_none();
        let lsp_socket = lsp_route && item.is_none() && request.method() == Method::GET;
        let websocket = (lsp_socket
            || terminal.is_some_and(|(_, item)| item.is_some_and(|id| !id.is_empty())))
            && request.method() == Method::GET
            && is_websocket_upgrade(&request);
        if !self.authorized_ide(&request, &transport, websocket) {
            return unauthorized_ide();
        }
        if !space.is_empty()
            && item.is_none()
            && tail.is_none()
            && matches!(collection, Some("relations" | "provenance" | "context"))
        {
            if request.method() != Method::GET {
                return text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            }
            let space_id = space.to_owned();
            let endpoint = collection.unwrap_or_default().to_owned();
            let query = request.uri().query().map(str::to_owned);
            return relations_api::route(
                &local.ide,
                &space_id,
                &endpoint,
                query.as_deref(),
                &self.feed,
                &cancel,
            )
            .await;
        }
        if !space.is_empty() && collection == Some("record") && item.is_none() && tail.is_none() {
            if request.method() != Method::GET {
                return text_response(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            }
            let query = request.uri().query().map(str::to_owned);
            return record::route(
                &local.ide,
                space,
                &local.agent_dir,
                query.as_deref(),
                &cancel,
            )
            .await;
        }
        if lsp_route && let Some(bridge) = &local.lsp {
            let space = space.to_owned();
            if lsp_socket {
                if !websocket {
                    return text_response(StatusCode::BAD_REQUEST, "invalid WebSocket upgrade");
                }
                return bridge.upgrade(
                    &local.ide,
                    &space,
                    request,
                    transport,
                    self.shutdown.clone(),
                );
            }
            if item == Some("request") && request.method() == Method::POST {
                return bridge
                    .request(
                        &local.ide,
                        &space,
                        request,
                        &cancel,
                        self.config.body_timeout,
                    )
                    .await;
            }
        }
        if let Some((space, Some(id))) = terminal
            && !id.is_empty()
            && request.method() == Method::GET
        {
            let (space, id) = (space.to_owned(), id.to_owned());
            return local
                .terminals
                .upgrade(&space, &id, request, transport, self.shutdown.clone());
        }
        if let Some((space, None)) = terminal
            && request.method() == Method::POST
        {
            let space = space.to_owned();
            return local
                .terminals
                .create(
                    &local.ide,
                    &space,
                    request,
                    &cancel,
                    self.config.body_timeout,
                )
                .await;
        }
        local
            .ide
            .route(request, &cancel, self.config.body_timeout, &self.feed)
            .await
    }

    fn authorized_ide(
        &self,
        request: &Request<Incoming>,
        transport: &Transport,
        websocket: bool,
    ) -> bool {
        let query = request.uri().query();
        if has_query_param(query, "token") {
            return false;
        }
        if has_query_param(query, "ticket") {
            return websocket
                && query_param(query, "ticket").is_some_and(|ticket| {
                    self.admission.consume_ticket(
                        &ticket,
                        transport.source,
                        transport.endpoint.ticket_origin(request),
                    )
                });
        }
        self.authorized_bearer(request)
    }

    fn latest_local_page(&self, request: &Request<Incoming>) -> Response<ServerBody> {
        let limit = query_param(request.uri().query(), "limit")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(self.config.latest_page_limit)
            .clamp(1, 10_000);
        let page = self.feed.latest_page(limit);
        let events: Vec<Value> = page
            .events
            .iter()
            .filter_map(|event| local_event(event).or_else(|| event.payload().ok()))
            .collect();
        json_status(
            StatusCode::OK,
            &json!({"events": events, "since": page.since, "has_more": page.has_more}),
        )
    }
}

fn local_api_methods(path: &str) -> Option<&'static [&'static str]> {
    if let Some(work) = work_http::Endpoint::at(path) {
        Some(work.methods())
    } else if let Some(diagnostics) = diagnostics_http::Endpoint::at(path) {
        Some(diagnostics.methods())
    } else if path == ui_bridge::PENDING_PATH {
        Some(&["GET"])
    } else if path == ui_bridge::RESPOND_PATH {
        Some(&["POST"])
    } else if models_api::is_path(path) {
        Some(models_api::allowed_methods(path))
    } else if fleet_api::is_path(path) {
        Some(fleet_api::allowed_methods(path))
    } else {
        None
    }
}

fn unauthorized_ide() -> Response<ServerBody> {
    json_status(
        StatusCode::UNAUTHORIZED,
        &json!({"code":"E_TOKEN_INVALID","message":"unauthorized"}),
    )
}

fn local_origin(request: &Request<Incoming>) -> Result<Option<HeaderValue>, ()> {
    let Some(header) = request.headers().get(ORIGIN) else {
        return Ok(None);
    };
    one_header(request, "origin")
        .filter(|origin| security::is_loopback_origin(origin))
        .map(|_| Some(header.clone()))
        .ok_or(())
}

fn local_event(event: &FeedEvent) -> Option<Value> {
    if !matches!(
        event.event_type(),
        "cockpit.exec_cell"
            | "cockpit.decision"
            | "cockpit.file_touch"
            | "cockpit.context_xray"
            | "approval.requested"
            | "approval.decided"
            | "fleet.tree_updated"
            | "workflow.node_updated"
            | "charter.issued"
            | "model.effort_applied"
            | "workspace.fs_changed"
            | workspace_watch::FILES_CHANGED
            | ui_bridge::UI_REQUEST
            | ui_bridge::UI_CLOSED
            | work_http::WORK_UPDATED
    ) {
        return None;
    }
    let mut envelope = event.payload().ok()?;
    let mut data = envelope.get_mut("data")?.take();
    data.as_object_mut()?;
    data["seq"] = json!(event.seq());
    data["type"] = json!(event.event_type());
    data["channel"] = json!(event.channel());
    Some(data)
}

pub(super) fn ws_frame(event: &FeedEvent) -> String {
    local_event(event).map_or_else(
        || event.to_ws_frame().to_owned(),
        |event| kiana_json::js_object::stringify(&event),
    )
}

pub(super) fn sse_frame(event: &FeedEvent) -> String {
    // Connection notices arrive before replay. Volatile events, including
    // those notices, must leave EventSource's Last-Event-ID unchanged.
    let id = if event.channel() == EventChannel::Durable {
        format!("id: {}\n", event.seq())
    } else {
        String::new()
    };
    format!(
        "{id}event: {}\ndata: {}\n\n",
        event.event_type(),
        ws_frame(event)
    )
}
