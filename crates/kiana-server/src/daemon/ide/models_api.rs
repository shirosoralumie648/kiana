//! Routes IDE model catalog and configuration requests.

mod active;
mod overlay;
mod view;

use std::path::Path;
use std::time::Duration;

use hyper::{Method, Request, Response, StatusCode, body::Incoming};
use kiana_ai::models::ModelsRefreshOptions;
use kiana_ai::types::{ModelThinkingLevel, ModelType};
use kiana_config::models::remote_catalog::preflight_model;
use kiana_config::models::runtime::ModelRuntime;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::daemon::{ServerBody, body::read_rpc_body, json_response, percent_decode};
use crate::event_feed::{EventChannel, EventFeed};

use super::{IdeError, parse};

const MODELS: &str = "/api/v1/models";
const ACTIVE: &str = "/api/v1/models/active";
const DETECT_LOCAL: &str = "/api/v1/models/detect-local";
const PREFLIGHT: &str = "/api/v1/models/preflight";
const PROVIDERS: &str = "/api/v1/providers/";

pub(in crate::daemon) struct ModelsApi {
    runtime: ModelRuntime,
    changes: Mutex<()>,
    active: std::sync::Mutex<Option<active::ActiveSelection>>,
}

#[derive(Clone, Copy)]
enum Edit {
    Create,
    Update,
    Delete,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preflight {
    #[serde(alias = "provider_id")]
    provider: String,
    #[serde(alias = "model_id")]
    model: String,
    requested_thinking: ModelThinkingLevel,
    #[serde(default)]
    check_tools: bool,
}

impl ModelsApi {
    pub(in crate::daemon) fn new(runtime: ModelRuntime) -> Self {
        Self {
            runtime,
            changes: Mutex::new(()),
            active: std::sync::Mutex::new(None),
        }
    }

    pub(in crate::daemon) async fn route(
        &self,
        request: Request<Incoming>,
        cancel: &CancellationToken,
        timeout: Duration,
        feed: &EventFeed,
    ) -> Response<ServerBody> {
        let (parts, incoming) = request.into_parts();
        let body = if matches!(parts.method, Method::POST | Method::PUT) {
            match read_rpc_body(incoming, cancel, timeout).await {
                Ok(bytes) => bytes,
                Err(response) => return *response,
            }
        } else {
            Vec::new()
        };
        match self
            .dispatch(&parts.method, parts.uri.path(), &body, cancel, feed)
            .await
        {
            Ok(value) => json_response(&value),
            Err(error) => error.into_response(),
        }
    }

    async fn dispatch(
        &self,
        method: &Method,
        path: &str,
        body: &[u8],
        cancel: &CancellationToken,
        feed: &EventFeed,
    ) -> Result<Value, IdeError> {
        match (method, path) {
            (&Method::GET, MODELS) => {
                let _lock = self.changes.lock().await;
                return Ok(self.catalog().await);
            }
            (&Method::GET, ACTIVE) => {
                let _lock = self.changes.lock().await;
                let cached = crate::lock_unpoisoned(&self.active).clone();
                return active::get_active(&self.runtime, cached).await;
            }
            (&Method::PUT, ACTIVE) => {
                let _lock = self.changes.lock().await;
                let (selection, response) =
                    active::set_active(&self.runtime, parse(body)?, cancel, feed).await?;
                *crate::lock_unpoisoned(&self.active) = Some(selection);
                return Ok(response);
            }
            (&Method::POST, DETECT_LOCAL) => {
                let _lock = self.changes.lock().await;
                return active::detect_local(&self.runtime).await;
            }
            (&Method::POST, PREFLIGHT) => return self.preflight(parse(body)?, feed).await,
            _ => {}
        }
        let (id, discover) = provider_route(path).ok_or_else(unknown_endpoint)?;
        let _lock = self.changes.lock().await;
        if discover && method == Method::POST {
            return self.discover(&id).await;
        }
        let edit = match (method, discover) {
            (&Method::POST, false) => Edit::Create,
            (&Method::PUT, false) => Edit::Update,
            (&Method::DELETE, false) => Edit::Delete,
            _ => return Err(unknown_endpoint()),
        };
        let patch = match edit {
            Edit::Delete => None,
            _ => Some(parse(body)?),
        };
        self.edit(&id, edit, patch).await
    }

    async fn catalog(&self) -> Value {
        let user_config = match self.runtime.models_json_path() {
            Some(path) => overlay::read(Path::new(path)).await.ok(),
            None => None,
        };
        view::catalog(&self.runtime, user_config.as_ref())
    }

    async fn edit(&self, id: &str, edit: Edit, patch: Option<Value>) -> Result<Value, IdeError> {
        let path = self
            .runtime
            .models_json_path()
            .map(Path::new)
            .ok_or_else(|| IdeError::invalid("The model configuration is read-only"))?;
        let _file_lock = overlay::lock(path).await?;
        let configured = self.runtime.model_provider_config(id);
        let registered = self.runtime.get_provider(id).is_some();
        let document = overlay::read(path).await?;
        let current_cost = |model_id: &str| {
            self.runtime
                .get_model_of_type(ModelType::Chat, id, model_id)
                .map_or_else(Default::default, |model| model.cost)
        };
        let updated = overlay::edit(
            document,
            id,
            edit,
            patch,
            configured.as_deref(),
            registered,
            current_cost,
        )?;
        overlay::write(path.to_owned(), updated).await?;
        self.runtime
            .refresh(ModelsRefreshOptions {
                allow_network: Some(false),
                providers: Some(vec![id.to_owned()]),
                ..ModelsRefreshOptions::default()
            })
            .await
            .map_err(|_| {
                IdeError::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "E_MODEL_REFRESH",
                    "The configuration was saved, but the model catalog refresh failed",
                )
            })?;
        Ok(self.catalog().await)
    }

    async fn discover(&self, id: &str) -> Result<Value, IdeError> {
        if self.runtime.get_provider(id).is_none()
            && self.runtime.model_provider_config(id).is_none()
        {
            return Err(IdeError::not_found("Unknown provider"));
        }
        let result = self.runtime.discover_models(id).await.map_err(|_| {
            IdeError::new(
                StatusCode::BAD_GATEWAY,
                "E_MODEL_DISCOVERY",
                "The provider model list could not be refreshed. Check its endpoint and credentials.",
            )
        })?;
        let mut public = json!({
            "fetched_at": result.fetched_at,
            "etag": result.etag,
            "offline": result.offline,
            "warnings": result.warnings,
        });
        view::redact_provider(&self.runtime, id, &mut public);
        Ok(public)
    }

    async fn preflight(&self, request: Preflight, feed: &EventFeed) -> Result<Value, IdeError> {
        let model = self
            .runtime
            .get_model_of_type(ModelType::Chat, &request.provider, &request.model)
            .ok_or_else(|| IdeError::not_found("Unknown chat model"))?;
        let result = preflight_model(
            &self.runtime,
            &model,
            request.requested_thinking,
            request.check_tools,
        )
        .await;
        if result.ok {
            let mut event = json!({
                "provider": request.provider,
                "model": request.model,
                "requested": result.requested_thinking,
                "effective": result.effective_thinking,
                "clamped": result.clamped,
                "budget_tokens": result.budget_tokens,
            });
            view::redact_provider(&self.runtime, &request.provider, &mut event);
            let _ = feed.publish(EventChannel::Durable, "model.effort_applied", &event);
        }
        let mut public = serde_json::to_value(result).map_err(|_| IdeError::internal())?;
        view::redact_provider(&self.runtime, &request.provider, &mut public);
        Ok(public)
    }
}

pub(in crate::daemon) fn is_path(path: &str) -> bool {
    matches!(path, MODELS | ACTIVE | DETECT_LOCAL | PREFLIGHT) || path.starts_with(PROVIDERS)
}

pub(in crate::daemon) fn allowed_methods(path: &str) -> &'static [&'static str] {
    match path {
        MODELS => &["GET"],
        ACTIVE => &["GET", "PUT"],
        DETECT_LOCAL | PREFLIGHT => &["POST"],
        _ => match provider_route(path) {
            Some((_, true)) => &["POST"],
            Some((_, false)) => &["POST", "PUT", "DELETE"],
            None => &[],
        },
    }
}

fn provider_route(path: &str) -> Option<(String, bool)> {
    let item = path.strip_prefix(PROVIDERS)?;
    let (id, discover) = item
        .strip_suffix("/discover")
        .map_or((item, false), |id| (id, true));
    if id.is_empty() || id.contains('/') {
        return None;
    }
    // Unlike form query parameters, a literal plus is valid in a path segment.
    let id = percent_decode(&id.replace('+', "%2B"));
    (!id.trim().is_empty() && !id.chars().any(char::is_control)).then_some((id, discover))
}

fn unknown_endpoint() -> IdeError {
    IdeError::not_found("Unknown models endpoint")
}
