//! Decodes and routes Work commands from the local HTTP API.

use std::sync::Arc;
use std::time::Duration;

use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use kiana_session::subagent::WorkId;
use kiana_session::work_engine::{WorkEngine, WorkEngineError};
use kiana_session_core::work_protocol::{
    TRANSPORT_VERSION,
    errors::{ErrorCode, ProtocolError},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::v3_control::{Connection, traits::wire_error};

use super::body::read_rpc_body;
use super::control::{json_content_type, json_status, rpc_error};
use super::gateway::ControlGateway;
use super::{ServerBody, query_param};

pub(super) const WORK_UPDATED: &str = "work.updated";

pub(super) struct WorkRequest {
    pub(super) space_id: Option<String>,
    pub(super) action: Action,
}

pub(super) enum Action {
    List,
    Timeline,
    Workbench,
    Create {
        objective: String,
        acceptance_criteria: Vec<String>,
        constraints: Vec<String>,
        must_not: Vec<String>,
    },
    Focus(WorkId),
    Home,
    Unfocus,
    FocusStatus,
}

impl Action {
    pub(super) fn mutation(&self) -> bool {
        matches!(
            self,
            Self::Create { .. } | Self::Focus(_) | Self::Home | Self::Unfocus
        )
    }

    pub(super) async fn execute(self, engine: &WorkEngine) -> Result<Value, ProtocolError> {
        let mut result = match self {
            Self::List => {
                let works = engine.list().await.map_err(engine_error)?;
                let mut response = json!({"works": works});
                if let Some(id) = engine.active_work()
                    && let Some((index, work)) =
                        works.iter().enumerate().find(|(_, w)| w.work_id == id)
                    && !work.runs.is_empty()
                    && engine
                        .active_work_uid()
                        .await
                        .map_err(engine_error)?
                        .is_some_and(|uid| uid.as_str() == work.work_uid)
                {
                    // Derived from this branch, never written into a Work header.
                    response["works"][index]["runApprovals"] =
                        json!(engine.run_approvals(work).await);
                }
                response
            }
            Self::Timeline => return Ok(json!(engine.pm_timeline().await)),
            Self::Workbench => {
                let (uid, markdown) = engine
                    .pm_workbench()
                    .await
                    .map_err(|_| wire_error(ErrorCode::Conflict))?;
                return Ok(json!({"work_uid": uid, "markdown": markdown}));
            }
            Self::Create {
                objective,
                acceptance_criteria,
                constraints,
                must_not,
            } => {
                if objective.trim().is_empty() {
                    return Err(wire_error(ErrorCode::InvalidParams));
                }
                let work = engine
                    .create_with_contract(objective, acceptance_criteria, constraints, must_not)
                    .await
                    .map_err(engine_error)?;
                json!({"work": work})
            }
            Self::Focus(id) => {
                engine.focus(id).await.map_err(engine_error)?;
                json!({})
            }
            Self::Home => {
                engine.open_pm_home().map_err(engine_error)?;
                json!({})
            }
            Self::Unfocus => {
                engine.switch_to_agents().map_err(engine_error)?;
                json!({})
            }
            Self::FocusStatus => json!({}),
        };
        result["active_work_id"] = json!(engine.active_work().map(|id| id.0));
        result["pm_home"] = json!(engine.on_pm_home());
        result["prompt_mode"] = json!(format!("{:?}", engine.prompt_mode()));
        Ok(result)
    }
}

fn engine_error(error: WorkEngineError) -> ProtocolError {
    let code = match error {
        WorkEngineError::WorkNotFound(_) | WorkEngineError::NotFound(_) => ErrorCode::NotFound,
        WorkEngineError::LedgerDisabled => {
            return ProtocolError::with_data(
                ErrorCode::Conflict,
                json!({"reason": "work_ledger_disabled"}),
            );
        }
        WorkEngineError::Refused(_) => ErrorCode::CapabilityDenied,
        WorkEngineError::Invalid(_) => ErrorCode::InvalidParams,
        WorkEngineError::State(_) => ErrorCode::Conflict,
        _ => ErrorCode::Invalid,
    };
    // Match existing protocol errors and keep internal storage paths off the wire.
    wire_error(code)
}

#[derive(Clone, Copy)]
pub(super) enum Endpoint {
    Work,
    Timeline,
    Workbench,
    Focus,
    Home,
    Unfocus,
    Command,
    LegacyFocus,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    objective: String,
    #[serde(default)]
    acceptance_criteria: Vec<String>,
    #[serde(default)]
    constraints: Vec<String>,
    #[serde(default)]
    must_not: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Focus {
    work_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

impl Endpoint {
    pub(super) fn at(path: &str) -> Option<Self> {
        match path {
            "/work" => Some(Self::Work),
            "/work/timeline" => Some(Self::Timeline),
            "/work/workbench" => Some(Self::Workbench),
            "/work/focus" => Some(Self::Focus),
            "/work/home" => Some(Self::Home),
            "/work/unfocus" => Some(Self::Unfocus),
            "/work/command" => Some(Self::Command),
            "/api/v1/work-focus" => Some(Self::LegacyFocus),
            _ => None,
        }
    }

    pub(super) fn methods(self) -> &'static [&'static str] {
        match self {
            Self::Work => &["GET", "POST"],
            Self::Timeline | Self::Workbench => &["GET"],
            Self::LegacyFocus => &["GET", "PUT", "DELETE"],
            _ => &["POST"],
        }
    }

    pub(super) async fn route(
        self,
        request: Request<Incoming>,
        client: Arc<Connection>,
        gateway: &ControlGateway,
        cancel: CancellationToken,
        timeout: Duration,
    ) -> Response<ServerBody> {
        let _cancel = cancel.clone().drop_guard();
        match self.call(request, client, gateway, &cancel, timeout).await {
            Ok(result) => json_status(StatusCode::OK, &result),
            Err(response) => *response,
        }
    }

    async fn call(
        self,
        request: Request<Incoming>,
        client: Arc<Connection>,
        gateway: &ControlGateway,
        cancel: &CancellationToken,
        timeout: Duration,
    ) -> Result<Value, Box<Response<ServerBody>>> {
        let method = request.method().clone();
        if !self.methods().contains(&method.as_str()) {
            return Err(Box::new(rpc_error(
                StatusCode::METHOD_NOT_ALLOWED,
                ErrorCode::InvalidParams,
            )));
        }
        let mut space_id = query_param(request.uri().query(), "space_id");
        let mut params = json!({});
        if matches!(method, Method::POST | Method::PUT) {
            if !json_content_type(&request) {
                return Err(Box::new(rpc_error(
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    ErrorCode::InvalidParams,
                )));
            }
            let body = read_rpc_body(request.into_body(), cancel, timeout).await?;
            params = std::str::from_utf8(&body)
                .ok()
                .and_then(|text| kiana_json::parse_native(text).ok())
                .filter(Value::is_object)
                .ok_or_else(invalid)?;
            if let Some(value) = params
                .as_object_mut()
                .expect("checked object")
                .remove("space_id")
            {
                let value = value.as_str().ok_or_else(invalid)?;
                if space_id.as_deref().is_some_and(|query| query != value) {
                    return Err(invalid());
                }
                space_id = Some(value.to_owned());
            }
        }
        if space_id.as_ref().is_some_and(String::is_empty) {
            return Err(invalid());
        }
        if matches!(self, Self::Command) {
            return command(client, gateway, params, space_id, cancel).await;
        }
        if matches!(self, Self::Timeline | Self::Workbench) && client.expires_at_ms().is_some() {
            return Err(Box::new(rpc_error(
                StatusCode::FORBIDDEN,
                ErrorCode::CapabilityDenied,
            )));
        }
        let action = self.action(method, params).ok_or_else(invalid)?;
        let reply = gateway
            .dispatch_work(client, WorkRequest { space_id, action }, cancel.clone())
            .await
            .ok_or_else(busy)?;
        let mut result = result_from_frame(reply)?;
        if matches!(self, Self::LegacyFocus) {
            result["work_id"] = result["active_work_id"].take();
            result
                .as_object_mut()
                .expect("work result is an object")
                .remove("active_work_id");
        }
        Ok(result)
    }

    fn action(self, method: Method, params: Value) -> Option<Action> {
        match (self, method) {
            (Self::Work, Method::GET) => Some(Action::List),
            (Self::Timeline, Method::GET) => Some(Action::Timeline),
            (Self::Workbench, Method::GET) => Some(Action::Workbench),
            (Self::Work, Method::POST) => {
                let Create {
                    objective,
                    acceptance_criteria,
                    constraints,
                    must_not,
                } = serde_json::from_value(params).ok()?;
                Some(Action::Create {
                    objective,
                    acceptance_criteria,
                    constraints,
                    must_not,
                })
            }
            (Self::Focus, Method::POST) | (Self::LegacyFocus, Method::PUT) => {
                let Focus { work_id } = serde_json::from_value(params).ok()?;
                Some(Action::Focus(WorkId(work_id)))
            }
            (Self::Home, Method::POST) => {
                let Empty {} = serde_json::from_value(params).ok()?;
                Some(Action::Home)
            }
            (Self::Unfocus, Method::POST) => {
                let Empty {} = serde_json::from_value(params).ok()?;
                Some(Action::Unfocus)
            }
            (Self::LegacyFocus, Method::GET) => Some(Action::FocusStatus),
            (Self::LegacyFocus, Method::DELETE) => Some(Action::Unfocus),
            _ => None,
        }
    }
}

async fn command(
    client: Arc<Connection>,
    gateway: &ControlGateway,
    mut params: Value,
    space_id: Option<String>,
    cancel: &CancellationToken,
) -> Result<Value, Box<Response<ServerBody>>> {
    let schema_version = client.schema();
    if schema_version == 0 {
        return Err(Box::new(rpc_error(
            StatusCode::CONFLICT,
            ErrorCode::NotInitialized,
        )));
    }
    if let Some(space_id) = space_id {
        params["space_id"] = json!(space_id);
    }
    let frame = json!({
        "v": TRANSPORT_VERSION,
        "schema_version": schema_version,
        "id": Uuid::new_v4().to_string(),
        "method": "work.command",
        "params": params,
    });
    let reply = gateway
        .dispatch(client, frame, cancel.clone())
        .await
        .ok_or_else(busy)?;
    result_from_frame(reply)
}

fn result_from_frame(mut frame: Value) -> Result<Value, Box<Response<ServerBody>>> {
    let frame = frame
        .as_object_mut()
        .expect("dispatcher frames are objects");
    if let Some(result) = frame.remove("result") {
        return Ok(result);
    }
    let mut error = frame
        .remove("error")
        .expect("dispatcher frames carry a result or error");
    let status = match error["code"].as_str() {
        Some("E_INVALID_PARAMS" | "E_PROTOCOL_VERSION") => StatusCode::BAD_REQUEST,
        Some("E_TOKEN_INVALID" | "E_CAPABILITY_DENIED" | "E_NO_PERMISSION") => {
            StatusCode::FORBIDDEN
        }
        Some("E_NOT_FOUND") => StatusCode::NOT_FOUND,
        Some("E_BUSY" | "E_SESSION_BUSY") => StatusCode::SERVICE_UNAVAILABLE,
        Some("E_FEATURE_DEFERRED") => {
            error = json!(space_session_unavailable());
            StatusCode::PRECONDITION_FAILED
        }
        Some("E_CONFLICT")
            if matches!(
                error["data"]["reason"].as_str(),
                Some("work_ledger_disabled" | "space_session_unavailable")
            ) =>
        {
            StatusCode::PRECONDITION_FAILED
        }
        Some("E_RATE_LIMITED") => StatusCode::TOO_MANY_REQUESTS,
        Some("E_INVALID") => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::CONFLICT,
    };
    Err(Box::new(json_status(status, &error)))
}

pub(super) fn space_session_unavailable() -> ProtocolError {
    ProtocolError::with_data(
        ErrorCode::Conflict,
        json!({"reason": "space_session_unavailable"}),
    )
}

fn invalid() -> Box<Response<ServerBody>> {
    Box::new(rpc_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidParams))
}

fn busy() -> Box<Response<ServerBody>> {
    Box::new(rpc_error(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::SessionBusy,
    ))
}
