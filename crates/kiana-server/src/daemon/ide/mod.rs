//! Routes local IDE operations and enforces workspace space and trust boundaries.

mod context;
mod environment;
mod files;
pub(in crate::daemon) mod fleet_api;
mod git;
pub(super) mod lsp_bridge;
pub(super) mod models_api;
mod paths;
pub(super) mod record;
pub(super) mod relations_api;
mod replace;
mod review;
pub(super) mod rules_api;
mod search;
mod space;
pub(in crate::daemon) mod tool_paths;
mod tree;

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use hyper::body::Incoming;
use hyper::header::{ETAG, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_session::cockpit_projection::{ContextControls, FileTouch, TouchScope};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::daemon::{ServerBody, body::read_rpc_body, json_response, query_param};
use crate::event_feed::EventFeed;

use space::Space;

const SPACES: &str = "/api/v1/spaces";

pub(crate) struct Ide {
    default: Arc<Space>,
    spaces: RwLock<BTreeMap<String, Arc<Space>>>,
    mutation: RwLock<()>,
    watch: Option<(EventFeed, CancellationToken)>,
    agent_dir: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenSpace {
    path: String,
    create_worktree: Option<WorktreeOptions>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorktreeOptions {
    base_ref: String,
    branch: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustSpace {
    #[serde(default = "default_true")]
    trusted: bool,
}

fn default_true() -> bool {
    true
}

impl Ide {
    #[cfg(test)]
    pub(crate) fn new(cwd: &Path) -> io::Result<Self> {
        Self::with_agent_dir(cwd, &kiana_core::config::get_agent_dir())
    }

    pub(in crate::daemon) fn with_agent_dir(cwd: &Path, agent_dir: &Path) -> io::Result<Self> {
        let trust = ProjectTrustStore::new(&agent_dir.to_string_lossy());
        let default = Arc::new(Space::open_with_trust(cwd, trust)?);
        let spaces = RwLock::new(BTreeMap::from([(default.id.clone(), Arc::clone(&default))]));
        Ok(Self {
            default,
            spaces,
            mutation: RwLock::new(()),
            watch: None,
            agent_dir: agent_dir.to_path_buf(),
        })
    }

    pub(crate) fn default_space_id(&self) -> &str {
        &self.default.id
    }

    pub(super) fn context_controls(&self, space_id: &str) -> Result<ContextControls, IdeError> {
        Ok(self.space(space_id)?.context.clone())
    }

    pub(super) fn read_pinned(&self, space_id: &str, path: &str) -> Option<String> {
        let space = self.space(space_id).ok()?;
        files::preview_text(
            &space.root,
            path,
            kiana_session::cockpit_projection::MAX_PIN_BYTES,
        )
    }

    pub(super) fn agent_path(&self, space_id: &str, raw: &str, cwd: &str) -> Option<String> {
        let absolute = Path::new(cwd).join(raw);
        let space = self.space(space_id).ok()?;
        let relative = kiana_core::workspace_path::strip_root(&absolute, &space.root)?;
        relative.to_str()?;
        let relative = paths::relative_path(&paths::wire_path(relative)).ok()?;
        if relative.as_os_str().is_empty() {
            return None;
        }
        paths::validate_planned_path(&space.root, &relative).ok()?;
        Some(paths::wire_path(&relative))
    }

    pub(super) fn record_touch(
        &self,
        scope: TouchScope,
        path: String,
        touch: kiana_session::cockpit_projection::Touch,
        hunks: Vec<kiana_session::cockpit_projection::FileHunk>,
        range: Option<(u64, u64)>,
    ) -> Option<FileTouch> {
        let space = self.space(&scope.space_id).ok()?;
        let event = crate::lock_unpoisoned(&space.touches).record(scope, path, touch, hunks, range);
        Some(event)
    }

    pub(super) fn publish_agent_change(
        &self,
        space_id: &str,
        path: &str,
        deleted: bool,
        feed: &EventFeed,
    ) {
        let Ok(space) = self.space(space_id) else {
            return;
        };
        let value = (!deleted)
            .then(|| files::read(&space.root, path).ok())
            .flatten();
        let etag = value.as_ref().and_then(|value| value["etag"].as_str());
        let operation = if deleted { "delete" } else { "write" };
        files::publish_agent(feed, &space, path, operation, etag);
    }

    pub(super) fn validate_anchor_path(&self, space_id: &str, path: &str) -> Result<(), IdeError> {
        let path = paths::relative_path(path)?;
        if path.as_os_str().is_empty() {
            return Err(IdeError::invalid(
                "An anchor requires a workspace-relative file path",
            ));
        }
        paths::resolve(&self.space(space_id)?.root, &path, true).map(drop)
    }

    pub(in crate::daemon) fn trusted_session_root(
        &self,
        space_id: &str,
    ) -> Result<PathBuf, IdeError> {
        let space = self.space(space_id)?;
        if !space.trusted() {
            return Err(IdeError::new(
                StatusCode::FORBIDDEN,
                "E_WORKSPACE_UNTRUSTED",
                "Agent Mode requires a trusted Space",
            ));
        }
        paths::resolve(&space.root, Path::new(""), false)
    }

    pub(crate) fn resolve_terminal_cwd(
        &self,
        space_id: &str,
        cwd: Option<&str>,
    ) -> Result<(PathBuf, PathBuf), IdeError> {
        let space = self.space(space_id)?;
        let path = paths::relative_path(cwd.unwrap_or_default())?;
        let resolved = paths::resolve(&space.root, &path, false)?;
        if !resolved.metadata()?.is_dir() {
            return Err(IdeError::invalid("Terminal cwd must be a directory"));
        }
        if !space.trusted() {
            return Err(IdeError::new(
                StatusCode::FORBIDDEN,
                "E_WORKSPACE_UNTRUSTED",
                "Terminal creation requires a trusted workspace",
            ));
        }
        Ok((space.root.clone(), resolved))
    }

    fn space(&self, id: &str) -> Result<Arc<Space>, IdeError> {
        self.spaces
            .read()
            .expect("registered spaces")
            .get(id)
            .cloned()
            .ok_or_else(|| IdeError::not_found("Unknown Space"))
    }

    pub(crate) async fn route(
        self: &Arc<Self>,
        request: Request<Incoming>,
        cancel: &CancellationToken,
        timeout: Duration,
        feed: &EventFeed,
    ) -> Response<ServerBody> {
        let (parts, body) = request.into_parts();
        let Some(route) = Route::from_request(&parts.method, parts.uri.path()) else {
            return IdeError::not_found("Unknown IDE endpoint").into_response();
        };
        let body = if matches!(parts.method, Method::PUT | Method::POST) {
            match read_rpc_body(body, cancel, timeout).await {
                Ok(bytes) => bytes,
                Err(response) => return *response,
            }
        } else {
            Vec::new()
        };
        let ide = Arc::clone(self);
        let feed = feed.clone();
        let cancel = cancel.clone();
        let result = tokio::task::spawn_blocking(move || {
            if cancel.is_cancelled() {
                return Err(IdeError::invalid("Request cancelled"));
            }
            ide.dispatch(route, parts.uri.query(), &body, &feed)
        })
        .await;
        match result {
            Ok(Ok(value)) => {
                let mut response = json_response(&value);
                if let Some(etag) = value.get("etag").and_then(Value::as_str) {
                    let etag = HeaderValue::from_str(&format!("\"{etag}\""))
                        .expect("a digest is valid in an ETag");
                    response.headers_mut().insert(ETAG, etag);
                }
                response
            }
            Ok(Err(error)) => error.into_response(),
            Err(_) => IdeError::internal().into_response(),
        }
    }

    fn dispatch(
        &self,
        route: Route,
        query: Option<&str>,
        body: &[u8],
        feed: &EventFeed,
    ) -> Result<Value, IdeError> {
        match route {
            Route::List => Ok(self.list()),
            Route::Open => self.open(parse(body)?),
            Route::InSpace { id, endpoint } => {
                let space = self.space(&id)?;
                if matches!(
                    endpoint,
                    SpaceEndpoint::ReviewStart
                        | SpaceEndpoint::ReviewFinish
                        | SpaceEndpoint::ReviewFile
                        | SpaceEndpoint::ReviewRestore
                ) && space.id != self.default.id
                    && !space.trusted()
                {
                    return Err(IdeError::new(
                        StatusCode::FORBIDDEN,
                        "E_REVIEW_UNTRUSTED",
                        "Trust this Space before reviewing an Agent turn",
                    ));
                }
                let (_writer, _reader) = match endpoint {
                    SpaceEndpoint::Write
                    | SpaceEndpoint::FileOp
                    | SpaceEndpoint::GitHunk
                    | SpaceEndpoint::GitUndo
                    | SpaceEndpoint::GitCommit
                    | SpaceEndpoint::Replace
                    | SpaceEndpoint::ReplaceUndo
                    | SpaceEndpoint::ReviewRestore
                    | SpaceEndpoint::EnvironmentSelect
                    | SpaceEndpoint::RulesSave => (
                        Some(self.mutation.write().expect("workspace mutations")),
                        None,
                    ),
                    _ => (None, Some(self.mutation.read().expect("workspace reads"))),
                };
                match endpoint {
                    SpaceEndpoint::Tree => tree::read(&space, query),
                    SpaceEndpoint::Read => {
                        let mut value = files::read(&space.root, &required_query(query, "path")?)?;
                        let touches =
                            crate::lock_unpoisoned(&space.touches).latest_in_space(&space.id);
                        if let Some(touch) =
                            value["path"].as_str().and_then(|path| touches.get(path))
                        {
                            value["agent_hunks"] = serde_json::to_value(&touch.hunks)
                                .map_err(|_| IdeError::internal())?;
                        }
                        Ok(value)
                    }
                    SpaceEndpoint::Write => files::write(&space, parse(body)?, feed),
                    SpaceEndpoint::FileOp => files::operate(&space, parse(body)?, feed),
                    SpaceEndpoint::GitStatus => git::status(
                        &space.root,
                        query_param(query, "submodules").as_deref() == Some("1"),
                    ),
                    SpaceEndpoint::GitDiff => git::diff(&space.root, query),
                    SpaceEndpoint::GitBlame => {
                        git::blame(&space.root, &required_query(query, "path")?)
                    }
                    SpaceEndpoint::Search => search::search(&space.root, query),
                    SpaceEndpoint::Pin | SpaceEndpoint::ExcludeMemory => {
                        if space.id != self.default.id && !space.trusted() {
                            return Err(IdeError::new(
                                StatusCode::CONFLICT,
                                "E_SPACE_SESSION_UNAVAILABLE",
                                "This Space has no active agent session",
                            ));
                        }
                        match endpoint {
                            SpaceEndpoint::Pin => context::pin(&space, parse(body)?),
                            _ => context::exclude_memory(&space, parse(body)?),
                        }
                    }
                    SpaceEndpoint::Trust => {
                        let trusted = if body.is_empty() {
                            true
                        } else {
                            parse::<TrustSpace>(body)?.trusted
                        };
                        space.set_trusted(trusted)?;
                        Ok(space.info())
                    }
                    SpaceEndpoint::GitHunk => git::hunk(&space, parse(body)?, feed),
                    SpaceEndpoint::GitUndo => git::undo(&space, parse(body)?, feed),
                    SpaceEndpoint::GitCommit => git::commit(&space.root, parse(body)?),
                    SpaceEndpoint::Replace => replace::replace(&space, parse(body)?, feed),
                    SpaceEndpoint::ReplaceUndo => replace::undo(&space, parse(body)?, feed),
                    SpaceEndpoint::ReviewStart => review::start(&space),
                    SpaceEndpoint::ReviewFinish => review::finish(&space, parse(body)?),
                    SpaceEndpoint::ReviewFile => review::file(&space, parse(body)?),
                    SpaceEndpoint::ReviewRestore => review::restore(&space, parse(body)?, feed),
                    SpaceEndpoint::Environment => environment::read(&space, query),
                    SpaceEndpoint::EnvironmentSelect => environment::select(&space, parse(body)?),
                    SpaceEndpoint::Rules => rules_api::list(self, &space),
                    SpaceEndpoint::RulesSave => rules_api::save(self, &space, body, feed),
                }
            }
        }
    }

    fn list(&self) -> Value {
        let spaces: Vec<_> = self
            .spaces
            .read()
            .expect("registered spaces")
            .values()
            .cloned()
            .collect();
        Value::Array(spaces.iter().map(|space| space.info()).collect())
    }

    fn open(&self, request: OpenSpace) -> Result<Value, IdeError> {
        if request.path.is_empty() {
            return Err(IdeError::invalid("A workspace directory is required"));
        }
        if let Some(options) = request.create_worktree {
            if options.branch.is_empty() || options.base_ref.is_empty() {
                return Err(IdeError::invalid(
                    "A worktree branch and base ref are required",
                ));
            }
            return Err(IdeError::new(
                StatusCode::NOT_IMPLEMENTED,
                "E_NOT_SUPPORTED",
                "Open an existing worktree directory",
            ));
        }
        let candidate = Arc::new(Space::open_with_trust(
            &self.default.root.join(&request.path),
            self.default.trust.clone(),
        )?);
        let mut spaces = self.spaces.write().expect("registered spaces");
        let space = spaces.get(&candidate.id).unwrap_or(&candidate);
        self.watch_space(space)?;
        let space = Arc::clone(spaces.entry(candidate.id.clone()).or_insert(candidate));
        drop(spaces);
        Ok(space.info())
    }
}

#[derive(Debug)]
pub(crate) struct IdeError {
    status: StatusCode,
    body: Value,
}

impl IdeError {
    pub(in crate::daemon) fn status(&self) -> StatusCode {
        self.status
    }

    fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            body: json!({ "code": code, "message": message }),
        }
    }

    pub(super) fn with_message(
        status: StatusCode,
        code: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            status,
            body: json!({ "code": code, "message": message.into() }),
        }
    }

    fn not_found(message: &'static str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "E_NOT_FOUND", message)
    }

    fn invalid(message: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "E_INVALID_PARAMS", message)
    }

    fn outside() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "E_PATH_OUTSIDE_WORKSPACE",
            "Path leaves the authorized Space",
        )
    }

    fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "E_IO",
            "Workspace operation failed",
        )
    }

    pub(crate) fn into_response(self) -> Response<ServerBody> {
        let mut response = json_response(&self.body);
        *response.status_mut() = self.status;
        response
    }
}

impl From<io::Error> for IdeError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
                Self::not_found("Path does not exist")
            }
            io::ErrorKind::AlreadyExists => Self::new(
                StatusCode::CONFLICT,
                "E_PATH_EXISTS",
                "Destination already exists",
            ),
            io::ErrorKind::DirectoryNotEmpty => Self::new(
                StatusCode::CONFLICT,
                "E_DIRECTORY_NOT_EMPTY",
                "Directory must be empty",
            ),
            io::ErrorKind::PermissionDenied => Self::new(
                StatusCode::FORBIDDEN,
                "E_PERMISSION_DENIED",
                "Access to the workspace path was denied",
            ),
            _ => Self::internal(),
        }
    }
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, IdeError> {
    serde_json::from_slice(body).map_err(|_| IdeError::invalid("Invalid JSON request body"))
}

fn required_query(query: Option<&str>, name: &str) -> Result<String, IdeError> {
    query_param(query, name)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| IdeError::invalid("A required query parameter is missing"))
}

enum Route {
    List,
    Open,
    InSpace { id: String, endpoint: SpaceEndpoint },
}

enum SpaceEndpoint {
    Tree,
    Read,
    Write,
    FileOp,
    GitStatus,
    GitDiff,
    GitBlame,
    GitHunk,
    GitUndo,
    GitCommit,
    Search,
    Replace,
    ReplaceUndo,
    ReviewStart,
    ReviewFinish,
    ReviewFile,
    ReviewRestore,
    Pin,
    ExcludeMemory,
    Trust,
    Environment,
    EnvironmentSelect,
    Rules,
    RulesSave,
}

impl Route {
    fn from_request(method: &Method, path: &str) -> Option<Self> {
        match (method, path) {
            (&Method::GET, SPACES) => return Some(Self::List),
            (&Method::POST, "/api/v1/spaces/open") => return Some(Self::Open),
            _ => {}
        }
        let (id, path) = path
            .strip_prefix(SPACES)?
            .strip_prefix('/')?
            .split_once('/')?;
        let endpoint = match (method, path) {
            (&Method::GET, "tree") => SpaceEndpoint::Tree,
            (&Method::GET, "file") => SpaceEndpoint::Read,
            (&Method::PUT, "file") => SpaceEndpoint::Write,
            (&Method::POST, "file-ops") => SpaceEndpoint::FileOp,
            (&Method::GET, "git/status") => SpaceEndpoint::GitStatus,
            (&Method::GET, "git/diff") => SpaceEndpoint::GitDiff,
            (&Method::GET, "git/blame") => SpaceEndpoint::GitBlame,
            (&Method::POST, "git/hunk") => SpaceEndpoint::GitHunk,
            (&Method::POST, "git/undo") => SpaceEndpoint::GitUndo,
            (&Method::POST, "git/commit") => SpaceEndpoint::GitCommit,
            (&Method::GET, "search") => SpaceEndpoint::Search,
            (&Method::POST, "replace") => SpaceEndpoint::Replace,
            (&Method::POST, "replace/undo") => SpaceEndpoint::ReplaceUndo,
            (&Method::POST, "review/start") => SpaceEndpoint::ReviewStart,
            (&Method::POST, "review/finish") => SpaceEndpoint::ReviewFinish,
            (&Method::POST, "review/file") => SpaceEndpoint::ReviewFile,
            (&Method::POST, "review/restore") => SpaceEndpoint::ReviewRestore,
            (&Method::POST, "context/pin") => SpaceEndpoint::Pin,
            (&Method::POST, "context/exclude-memory") => SpaceEndpoint::ExcludeMemory,
            (&Method::POST, "trust") => SpaceEndpoint::Trust,
            (&Method::GET, "environment") => SpaceEndpoint::Environment,
            (&Method::POST, "environment/select") => SpaceEndpoint::EnvironmentSelect,
            (&Method::GET, "rules") => SpaceEndpoint::Rules,
            (&Method::POST, "rules") => SpaceEndpoint::RulesSave,
            _ => return None,
        };
        Some(Self::InSpace {
            id: id.to_owned(),
            endpoint,
        })
    }
}

#[cfg(test)]
mod tests;
