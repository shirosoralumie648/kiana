//! Browser access to one explicitly opened Personal PM. This listener never
//! mounts the daemon's RPC, command, workspace, approval or terminal routes.

use std::cell::RefCell;
use std::rc::Rc;

use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use kiana_session::agent_session::AgentSession;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::*;
use control::{json_content_type, json_status};

mod approvals;
mod batches;
mod dispatch;
pub use dispatch::{DispatchChoice, DispatchModel, DispatchPolicy, DispatchReview};
mod collaboration;
mod devices;
mod local;
mod settings;
pub use batches::DeskExecutor;
pub use local::DeskClient;
mod turns;
mod work;
use turns::Conversation;

struct Desk {
    endpoint: Endpoint,
    token: String,
    admission: Admission,
    session: AgentSession,
    office: kiana_session::personal_home::team::Office,
    grants: RefCell<collaboration::Grants>,
    editor: Option<String>,
    device_handoffs: bool,
    inbox: RefCell<Option<(u64, kiana_session::agent_session::DeviceInbox)>>,
    conversation: Rc<RefCell<Conversation>>,
    image_cache: RefCell<std::collections::HashMap<String, serde_json::Value>>,
    pending: RefCell<Option<JoinHandle<()>>>,
    executor: Option<Rc<dyn DeskExecutor>>,
    batch: RefCell<batches::Batch>,
    dispatch_review: RefCell<Option<DispatchReview>>,
    review_tools: bool,
    question_read: Semaphore,
    channel_read: Semaphore,
    shutdown: CancellationToken,
}

/// Run on the session's LocalSet. Only the caller receives the launch secret.
/// The HTML, request URLs, HTTP logs and session journal do not contain it.
pub async fn serve_personal_desk(
    session: AgentSession,
    executor: Option<Rc<dyn DeskExecutor>>,
    personal_settings: bool,
    device_handoffs: bool,
    ready: impl FnOnce(String),
    shutdown: CancellationToken,
) -> io::Result<()> {
    let client = DeskClient::new(session).map_err(io::Error::other)?;
    let options = Options {
        executor,
        personal_settings,
        device_handoffs,
        start_engine: true,
    };
    listen(client, options, ready, shutdown).await
}

#[derive(Default)]
struct Options {
    executor: Option<Rc<dyn DeskExecutor>>,
    personal_settings: bool,
    device_handoffs: bool,
    start_engine: bool,
}

async fn listen(
    client: DeskClient,
    options: Options,
    ready: impl FnOnce(String),
    shutdown: CancellationToken,
) -> io::Result<()> {
    let DeskClient {
        session,
        office,
        conversation,
    } = client;
    let Options {
        executor,
        personal_settings,
        device_handoffs,
        start_engine,
    } = options;
    let editor = if personal_settings {
        Some(
            session
                .personal_pm_identity()?
                .ok_or_else(|| io::Error::other("找不到本机个人档案。"))?
                .profile_id,
        )
    } else {
        None
    };
    let listener = bind_tcp(([127, 0, 0, 1], 0).into()).await?;
    let address = listener.local_addr()?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let url = format!("http://{address}/#{token}");
    let desk = Rc::new(Desk {
        endpoint: Endpoint::Tcp(address),
        token,
        admission: Admission::default(),
        office,
        grants: RefCell::default(),
        session,
        editor,
        device_handoffs,
        inbox: RefCell::default(),
        conversation,
        image_cache: RefCell::default(),
        pending: RefCell::new(None),
        executor,
        batch: RefCell::default(),
        dispatch_review: RefCell::default(),
        review_tools: start_engine,
        question_read: Semaphore::new(1),
        channel_read: Semaphore::new(1),
        shutdown: shutdown.child_token(),
    });
    let _close = desk.shutdown.clone().drop_guard();
    let capacity = Arc::new(Semaphore::new(24));
    let engine = start_engine.then(|| {
        let office = desk.office.clone();
        let stop = desk.shutdown.clone();
        tokio::task::spawn_local(async move { office.serve(stop).await })
    });
    ready(url);
    let result = loop {
        let (stream, peer) = tokio::select! {
            biased;
            () = shutdown.cancelled() => break Ok(()),
            accepted = listener.accept() => match accepted {
                Ok(pair) => pair,
                Err(error) => break Err(error),
            }
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        let Ok(slot) = capacity.clone().try_acquire_owned() else {
            continue;
        };
        let desk = desk.clone();
        tokio::task::spawn_local(async move {
            let _slot = slot;
            let stop = desk.shutdown.clone();
            let service = service_fn(move |request| {
                let desk = desk.clone();
                async move {
                    let mut response = desk.route(request, RateSource::Tcp(peer.ip())).await;
                    restrict(&mut response);
                    Ok::<_, Infallible>(response)
                }
            });
            let http = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(5))
                .max_headers(48)
                .max_buf_size(32 * 1024)
                .serve_connection(TokioIo::new(stream), service);
            tokio::select! {
                biased;
                () = stop.cancelled() => (),
                _ = http => (),
            }
        });
    };
    desk.shutdown.cancel();
    if let Some(engine) = engine {
        let _ = engine.await;
    }
    finish_requests(&desk).await;
    result
}

async fn finish_requests(desk: &Desk) {
    let execution = desk.batch.borrow_mut().task.take();
    if let Some(task) = execution {
        let _ = task.await;
    }
    let active = desk.pending.borrow_mut().take();
    if let Some(task) = active {
        if !task.is_finished() {
            desk.session.request_abort();
        }
        let _ = task.await;
    }
}

fn restrict(response: &mut Response<ServerBody>) {
    for (name, value) in [
        ("cache-control", "no-store"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
        ),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
        ("cross-origin-opener-policy", "same-origin"),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
    ] {
        response
            .headers_mut()
            .insert(name, hyper::header::HeaderValue::from_static(value));
    }
}

fn page(content_type: &'static str, body: &'static str) -> Response<ServerBody> {
    Response::builder()
        .status(200)
        .header("content-type", content_type)
        .body(full_body(body))
        .expect("static desk page")
}

fn script(body: &'static str) -> Response<ServerBody> {
    page("text/javascript; charset=utf-8", body)
}

fn asset(route: &str) -> Option<Response<ServerBody>> {
    Some(match route {
        "/" => page("text/html; charset=utf-8", include_str!("desk/index.html")),
        "/desk.css" => page("text/css; charset=utf-8", include_str!("desk/desk.css")),
        "/work.css" => page("text/css; charset=utf-8", include_str!("desk/work.css")),
        "/join" => page("text/html; charset=utf-8", include_str!("desk/invite.html")),
        "/shared.js" => script(include_str!("desk/shared.js")),
        "/mentor.js" => script(include_str!("desk/mentor.js")),
        "/starters.js" => script(include_str!("desk/starters.js")),
        "/pmp.js" => script(include_str!("desk/pmp.js")),
        "/work.js" => script(include_str!("desk/work.js")),
        "/team.js" => script(include_str!("desk/team.js")),
        "/flow.js" => script(include_str!("desk/flow.js")),
        "/tasks.js" => script(include_str!("desk/tasks.js")),
        "/settings.js" => script(include_str!("desk/settings.js")),
        "/agenda.js" => script(include_str!("desk/agenda.js")),
        "/desk.js" => script(concat!(
            include_str!("desk/desk-kit.js"),
            "\n",
            include_str!("desk/desk.js")
        )),
        "/brief.js" => script(include_str!("desk/brief.js")),
        "/dispatch.js" => script(include_str!("desk/dispatch.js")),
        "/devices.js" => script(include_str!("desk/devices.js")),
        "/reply.js" => script(include_str!("desk/reply.js")),
        _ => return None,
    })
}

impl Desk {
    async fn owner_view(&self, route: &str, request: &Request<Incoming>) -> Response<ServerBody> {
        match route {
            "/api/work" => self.get_work(one_header(request, "x-work-version")),
            "/api/desk" => self.snapshot().await,
            "/api/settings" => self.settings(),
            "/api/agenda" => self.agenda(),
            "/api/memory" => self.memory(),
            "/api/outbox" => {
                let Ok(_slot) = self.channel_read.try_acquire() else {
                    return text_response(StatusCode::TOO_MANY_REQUESTS, "busy");
                };
                if !self.session.desk_channel_enabled() {
                    return text_response(StatusCode::NOT_FOUND, "channel disabled");
                }
                match self.session.desk_outbox().await {
                    Ok(text) => json_status(StatusCode::OK, &json!({"text":text})),
                    Err(_) => text_response(StatusCode::BAD_GATEWAY, "channel unavailable"),
                }
            }
            _ => text_response(StatusCode::NOT_FOUND, "unknown route"),
        }
    }

    async fn route(
        self: Rc<Self>,
        request: Request<Incoming>,
        source: RateSource,
    ) -> Response<ServerBody> {
        if self.shutdown.is_cancelled()
            || !self.endpoint.valid_host(&request)
            || request.uri().query().is_some()
            || security::allow_origin(&request, self.endpoint, &[]).is_err()
        {
            return text_response(StatusCode::FORBIDDEN, "forbidden");
        }
        if !self.admission.allow_source(source, 300) {
            return text_response(StatusCode::TOO_MANY_REQUESTS, "busy");
        }
        let route = request.uri().path();
        if request.method() == Method::GET
            && let Some(asset) = asset(route)
        {
            return asset;
        }
        let token = one_header(&request, "authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or_default();
        let visitor = if route == "/api/work/shared" {
            let Some(hash) = self.guest_hash(token) else {
                return text_response(StatusCode::UNAUTHORIZED, "unauthorized");
            };
            if request.method() == Method::GET {
                return self.visit(&hash, None);
            }
            Some(hash)
        } else if constant_time_eq(token, &self.token) {
            None
        } else {
            return text_response(StatusCode::UNAUTHORIZED, "unauthorized");
        };
        if request.method() == Method::GET {
            return self.owner_view(route, &request).await;
        }
        if request.method() != Method::POST
            || !matches!(
                route,
                "/api/turn"
                    | "/api/work"
                    | "/api/work/template"
                    | "/api/work/grants"
                    | "/api/work/shared"
                    | "/api/stop"
                    | "/api/settings"
                    | "/api/brief"
                    | "/api/dispatch"
                    | "/api/approvals"
                    | "/api/devices"
                    | "/api/batch/preview"
                    | "/api/batch/start"
                    | "/api/site-check"
                    | "/api/project-result"
                    | "/api/decision/preview"
                    | "/api/decision/reply"
                    | "/api/model"
            )
        {
            return text_response(StatusCode::NOT_FOUND, "unknown route");
        }
        if !json_content_type(&request) || one_header(&request, "origin").is_none() {
            return text_response(StatusCode::FORBIDDEN, "expected same-origin JSON");
        }
        let route = route.to_owned();
        let limit = if matches!(route.as_str(), "/api/work" | "/api/work/template") {
            256 * 1024
        } else {
            64 * 1024
        };
        let bytes =
            match body::read_rpc_body(request.into_body(), &self.shutdown, Duration::from_secs(5))
                .await
            {
                Ok(bytes) if bytes.len() <= limit => bytes,
                Ok(_) => return text_response(StatusCode::PAYLOAD_TOO_LARGE, "too long"),
                Err(response) => return *response,
            };
        if let Some(hash) = visitor {
            return self.visit(&hash, Some(&bytes));
        }
        match route.as_str() {
            "/api/work/grants" => self.manage_grants(&bytes),
            "/api/work/template" => self.template(&bytes),
            "/api/work" => self.change_work(&bytes),
            "/api/settings" => self.edit_settings(&bytes),
            "/api/brief" => self.brief(&bytes).await,
            "/api/dispatch" => self.dispatch(&bytes).await,
            "/api/approvals" => self.answer_tool(&bytes).await,
            "/api/devices" => self.devices(&bytes).await,
            "/api/batch/preview" => self.review_batch(&bytes),
            "/api/batch/start" => self.confirm_batch(&bytes, false),
            "/api/site-check" => self.report_site(&bytes).await,
            "/api/project-result" => self.project_result(&bytes).await,
            "/api/decision/preview" => self.review_question(&bytes).await,
            "/api/decision/reply" => self.confirm_batch(&bytes, true),
            "/api/model" => self.select_model(&bytes).await,
            _ => self.submit(route == "/api/stop", &bytes),
        }
    }
}
