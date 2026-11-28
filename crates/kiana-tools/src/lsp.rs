//! Model-facing code intelligence backed by configured stdio language servers.

use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures::stream::{FuturesUnordered, StreamExt};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};
use kiana_core::paths::{PathInputOptions, normalize_path};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_lsp::normalize::{DocumentSymbol, HoverContent, Position, Range};
use kiana_lsp::{
    LspClient, LspConfig, LspError, LspOperation, LspResponse, LspServerConfig, LspServerManager,
};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::definition::wrap_tool_definition;
use crate::path_utils::resolve_to_cwd;
use crate::renderers::lsp_renderers;

pub const MAX_LSP_FILE_SIZE_BYTES: u64 = 10_000_000;

const CONFIGURE_SERVERS: &str = "LSP server not found: configure tools.lsp.servers";

const OPERATIONS: [LspOperation; 9] = [
    LspOperation::GoToDefinition,
    LspOperation::FindReferences,
    LspOperation::Hover,
    LspOperation::DocumentSymbol,
    LspOperation::WorkspaceSymbol,
    LspOperation::GoToImplementation,
    LspOperation::PrepareCallHierarchy,
    LspOperation::IncomingCalls,
    LspOperation::OutgoingCalls,
];

#[derive(Clone, Default)]
pub struct LspToolOptions {
    /// The first compatible server is used for a workspace search without a file hint.
    pub servers: Vec<LspServerConfig>,
    /// Supply a manager from the currently running LocalSet when constructing the tool.
    pub manager: Option<Arc<LspServerManager>>,
    /// Overrides owned-server timeouts and can shorten an injected manager's deadline.
    pub request_timeout: Option<Duration>,
}

impl LspToolOptions {
    /// 从合并后的 `tools` 配置对象解析 `tools.lsp.servers`。
    pub fn from_tools_value(tools: &JsonValue) -> Option<Self> {
        let servers_value = tools.get("lsp")?.get("servers")?;
        let servers: Vec<LspServerConfig> = match servers_value {
            JsonValue::Object(map) => map
                .values()
                .filter_map(|entry| serde_json::from_value::<LspServerConfig>(entry.clone()).ok())
                .filter(|server| !server.command.trim().is_empty())
                .collect(),
            JsonValue::Array(items) => items
                .iter()
                .filter_map(|entry| serde_json::from_value::<LspServerConfig>(entry.clone()).ok())
                .filter(|server| !server.command.trim().is_empty())
                .collect(),
            _ => Vec::new(),
        };
        (!servers.is_empty()).then_some(Self {
            servers,
            ..Default::default()
        })
    }
}

fn required_fields(operation: LspOperation) -> &'static [&'static str] {
    match operation {
        LspOperation::WorkspaceSymbol => &["query"],
        LspOperation::DocumentSymbol => &["filePath"],
        _ => &["filePath", "line", "character"],
    }
}

fn parameters_schema() -> JsonValue {
    let variants: Vec<_> = OPERATIONS
        .iter()
        .map(|&operation| {
            let mut required = vec!["operation"];
            required.extend(required_fields(operation));
            json!({
                "properties": {"operation": {"const": operation}},
                "required": required,
            })
        })
        .collect();
    json!({
        "type": "object",
        "properties": {
            "operation": {"type": "string", "enum": OPERATIONS},
            "filePath": {"type": "string", "minLength": 1, "description": "Absolute or workspace-relative file path. For workspaceSymbol, optionally selects the language server."},
            "line": {"type": "integer", "minimum": 1, "maximum": u32::MAX, "description": "One-based line number."},
            "character": {"type": "integer", "minimum": 1, "maximum": u32::MAX, "description": "One-based character offset in the server's position encoding."},
            "query": {"type": "string", "description": "Symbol search text for workspaceSymbol."},
            "includeDeclaration": {"type": "boolean", "default": true, "description": "Include the declaration in findReferences results."},
        },
        "required": ["operation"],
        "additionalProperties": false,
        "oneOf": variants,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    operation: LspOperation,
    file_path: Option<String>,
    #[serde(default, deserialize_with = "coordinate")]
    line: Option<NonZeroU32>,
    #[serde(default, deserialize_with = "coordinate")]
    character: Option<NonZeroU32>,
    query: Option<String>,
    include_declaration: Option<bool>,
}

fn coordinate<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<NonZeroU32>, D::Error> {
    let number = f64::deserialize(deserializer)?;
    if !(1.0..=f64::from(u32::MAX)).contains(&number) || number.fract() != 0.0 {
        return Err(serde::de::Error::custom(
            "line and character must be one-based integers",
        ));
    }
    Ok(NonZeroU32::new(number as u32))
}

impl Input {
    fn parse(params: JsonValue) -> Result<Self, AgentToolError> {
        if let Some(fields) = params.as_object()
            && let Some((field, _)) = fields.iter().find(|(_, value)| value.is_null())
        {
            return Err(error("InvalidLspInput", format!("{field} cannot be null")));
        }
        let input: Self = serde_json::from_value(params)
            .map_err(|cause| error("InvalidLspInput", cause.to_string()))?;
        for &field in required_fields(input.operation) {
            let present = match field {
                "filePath" => input.file_path.is_some(),
                "line" => input.line.is_some(),
                "character" => input.character.is_some(),
                "query" => input.query.is_some(),
                _ => unreachable!("unknown LSP argument"),
            };
            if !present {
                return Err(error(
                    "InvalidLspInput",
                    format!("Missing required parameter {field}"),
                ));
            }
        }
        if input.file_path.as_deref() == Some("") {
            return Err(error("InvalidLspInput", "filePath cannot be empty"));
        }
        Ok(input)
    }

    fn position(&self) -> Option<Position> {
        Some(Position {
            line: self.line?.get() - 1,
            character: self.character?.get() - 1,
        })
    }
}

pub fn create_lsp_tool_definition(
    cwd: impl Into<String>,
    options: Option<LspToolOptions>,
) -> ToolDefinition {
    let cwd = cwd.into();
    let LspToolOptions {
        servers,
        manager,
        request_timeout,
    } = options.unwrap_or_default();
    let workspace_route = servers.iter().find_map(|server| {
        server
            .file_extensions
            .iter()
            .chain(server.extension_to_language.keys())
            .find_map(|extension| {
                let extension = extension.strip_prefix('.').unwrap_or(extension);
                let path = PathBuf::from(format!("workspace.{extension}"));
                server.supports_path(&path).then_some(path)
            })
    });
    let backend = match manager {
        Some(manager) => Backend::Local(connect_local(
            manager,
            workspace_route.clone(),
            request_timeout,
        )),
        None if servers.is_empty() => Backend::Unconfigured,
        None => Backend::Configured {
            servers,
            request_timeout,
            connection: OnceLock::new(),
        },
    };
    let renderers = lsp_renderers();
    ToolDefinition {
        name: "lsp".to_owned(),
        label: "lsp".to_owned(),
        description:
            "Query language servers for code intelligence. Requires a configured language server."
                .to_owned(),
        prompt_snippet: Some("Query configured language servers".to_owned()),
        prompt_guidelines: None,
        parameters: parameters_schema(),
        constrained_sampling: None,
        render_shell: renderers.render_shell,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: Some(false),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(LspExecute {
            cwd,
            backend,
            workspace_route,
        }),
        render_call: renderers.render_call,
        render_result: renderers.render_result,
    }
}

pub fn create_lsp_tool(cwd: impl Into<String>, options: Option<LspToolOptions>) -> AgentTool {
    wrap_tool_definition(create_lsp_tool_definition(cwd, options), None)
}

struct LspExecute {
    cwd: String,
    backend: Backend,
    workspace_route: Option<PathBuf>,
}

type ToolResult = Result<AgentToolResult<JsonValue>, AgentToolError>;

struct Request {
    input: Input,
    root: PathBuf,
    path: Option<PathBuf>,
    cancellation: CancellationToken,
    reply: oneshot::Sender<ToolResult>,
}

type Connection = mpsc::Sender<Request>;

enum Backend {
    Unconfigured,
    Local(Result<Connection, AgentToolError>),
    Configured {
        servers: Vec<LspServerConfig>,
        request_timeout: Option<Duration>,
        connection: OnceLock<Result<Connection, AgentToolError>>,
    },
}

impl ToolDefinitionExecute for LspExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        _ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, ToolResult> {
        Box::pin(async move {
            let input = Input::parse(params)?;
            let cancellation =
                signal.map_or_else(CancellationToken::new, CancellationToken::child_token);
            let _cancel_on_drop = cancellation.clone().drop_guard();
            if cancellation.is_cancelled() {
                return Err(lsp_error(LspError::Cancelled));
            }
            let root = resolve_to_cwd(".", &self.cwd);
            let path = input
                .file_path
                .as_ref()
                .map(|path| resolve_to_cwd(path, &self.cwd));
            if let Some(path) = &path {
                validate_file(path, &cancellation).await?;
            }

            let connection = match &self.backend {
                Backend::Unconfigured => return Err(error("LspServerNotFound", CONFIGURE_SERVERS)),
                Backend::Local(connection) => connection,
                Backend::Configured {
                    servers,
                    request_timeout,
                    connection,
                } => connection.get_or_init(|| {
                    connect_worker(
                        root.clone(),
                        servers,
                        self.workspace_route.clone(),
                        *request_timeout,
                    )
                }),
            }
            .as_ref()
            .map_err(Clone::clone)?;

            let (reply, result) = oneshot::channel();
            tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err(lsp_error(LspError::Cancelled)),
                sent = connection.send(Request { input, root, path, cancellation: cancellation.clone(), reply }) => {
                    sent.map_err(|_| worker_closed())?;
                }
            }
            tokio::select! {
                biased;
                () = cancellation.cancelled() => Err(lsp_error(LspError::Cancelled)),
                reply = result => reply.map_err(|_| worker_closed())?,
            }
        })
    }
}

async fn validate_file(
    path: &Path,
    cancellation: &CancellationToken,
) -> Result<(), AgentToolError> {
    let metadata = tokio::select! {
        biased;
        () = cancellation.cancelled() => return Err(lsp_error(LspError::Cancelled)),
        result = tokio::fs::metadata(path) => result,
    }
    .map_err(|cause| {
        error(
            "LspFileError",
            format!("Cannot stat {}: {cause}", path.display()),
        )
    })?;
    if !metadata.is_file() {
        return Err(error(
            "LspFileError",
            format!("Path is not a file: {}", path.display()),
        ));
    }
    if metadata.len() > MAX_LSP_FILE_SIZE_BYTES {
        return Err(error(
            "LspFileTooLarge",
            format!(
                "File too large for LSP analysis: {} is {} bytes (limit {MAX_LSP_FILE_SIZE_BYTES} bytes)",
                path.display(),
                metadata.len()
            ),
        ));
    }
    Ok(())
}

fn connect_local(
    manager: Arc<LspServerManager>,
    workspace_route: Option<PathBuf>,
    timeout: Option<Duration>,
) -> Result<Connection, AgentToolError> {
    let (tx, rx) = mpsc::channel(32);
    // Tokio exposes no fallible spawn_local. Keep the injected manager on its owning LocalSet.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tokio::task::spawn_local(async move {
            serve(&manager, workspace_route.as_deref(), timeout, rx).await;
        });
    }))
    .map_err(|_| {
        error(
            "LspRuntimeError",
            "Construct the LSP tool with an injected manager inside its LocalSet",
        )
    })?;
    Ok(tx)
}

fn connect_worker(
    root: PathBuf,
    servers: &[LspServerConfig],
    workspace_route: Option<PathBuf>,
    timeout: Option<Duration>,
) -> Result<Connection, AgentToolError> {
    // AgentTool futures are Send. Own the default manager on a single-threaded runtime.
    let config = LspConfig {
        servers: servers
            .iter()
            .cloned()
            .enumerate()
            .map(|(index, mut server)| {
                if let Some(timeout) = timeout {
                    server.request_timeout = timeout;
                }
                (index.to_string(), server)
            })
            .collect(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|cause| error("LspRuntimeError", cause.to_string()))?;
    let (tx, rx) = mpsc::channel(32);
    std::thread::Builder::new()
        .name("kiana-lsp".to_owned())
        .spawn(move || {
            tokio::task::LocalSet::new().block_on(&runtime, async move {
                let manager = LspServerManager::new(config, root);
                serve(&manager, workspace_route.as_deref(), None, rx).await;
                let _ = manager.shutdown_all().await;
            });
        })
        .map_err(|cause| error("LspRuntimeError", cause.to_string()))?;
    Ok(tx)
}

async fn serve(
    manager: &LspServerManager,
    workspace_route: Option<&Path>,
    timeout: Option<Duration>,
    mut requests: mpsc::Receiver<Request>,
) {
    let mut pending = FuturesUnordered::new();
    loop {
        tokio::select! {
            request = requests.recv() => {
                let Some(request) = request else { break };
                pending.push(async move {
                    let result = run_request(manager, workspace_route, timeout, &request).await;
                    let _ = request.reply.send(result);
                });
            }
            Some(()) = pending.next() => {}
        }
    }
    while pending.next().await.is_some() {}
}

async fn run_request(
    manager: &LspServerManager,
    workspace_route: Option<&Path>,
    timeout: Option<Duration>,
    request: &Request,
) -> ToolResult {
    let input = &request.input;
    let cancellation = &request.cancellation;
    let response = async {
        if input.operation == LspOperation::WorkspaceSymbol {
            let client = match request.path.as_deref().or(workspace_route) {
                Some(path) => manager.client_for_file(path, cancellation).await?,
                None => workspace_client(manager, &request.root, cancellation).await?,
            };
            let params = json!({"query": input.query.as_deref().unwrap_or_default()});
            return rpc(&client, input.operation, params, "", cancellation, timeout).await;
        }

        let path = request
            .path
            .as_deref()
            .expect("document operations require filePath");
        let client = manager.client_for_file(path, cancellation).await?;
        let uri = client.open_document(path, cancellation).await?;
        let uri = uri.as_str();
        let mut params = json!({"textDocument": {"uri": uri}});
        if input.operation != LspOperation::DocumentSymbol
            && let Some(position) = input.position()
        {
            params["position"] = json!(position);
        }
        if input.operation == LspOperation::FindReferences {
            params["context"] =
                json!({"includeDeclaration": input.include_declaration.unwrap_or(true)});
        }
        if matches!(
            input.operation,
            LspOperation::IncomingCalls | LspOperation::OutgoingCalls
        ) {
            let prepared = rpc(
                &client,
                LspOperation::PrepareCallHierarchy,
                params,
                uri,
                cancellation,
                timeout,
            )
            .await?;
            let LspResponse::CallHierarchyItems(items) = prepared else {
                unreachable!("prepareCallHierarchy produces call hierarchy items");
            };
            let Some(item) = items.into_iter().next() else {
                return input.operation.normalize(JsonValue::Null, uri);
            };
            params = json!({"item": item});
        }
        rpc(&client, input.operation, params, uri, cancellation, timeout).await
    }
    .await
    .map_err(lsp_error)?;

    // Reading project ignore files and formatting results can do blocking filesystem work.
    let root = request.root.clone();
    let operation = input.operation;
    let file_path = input.file_path.clone();
    tokio::select! {
        biased;
        () = cancellation.cancelled() => Err(lsp_error(LspError::Cancelled)),
        result = tokio::task::spawn_blocking(move || build_result(operation, file_path, &root, response)) => {
            result.map_err(|cause| error("LspRuntimeError", cause.to_string()))
        }
    }
}

async fn workspace_client(
    manager: &LspServerManager,
    root: &Path,
    cancellation: &CancellationToken,
) -> Result<std::rc::Rc<LspClient>, LspError> {
    // An injected manager does not expose its configuration. Probe extensions represented in the workspace.
    let mut tried = HashSet::new();
    for entry in ignore::WalkBuilder::new(root).build().flatten() {
        if cancellation.is_cancelled() {
            return Err(LspError::Cancelled);
        }
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Some(extension) = entry.path().extension().and_then(|value| value.to_str()) else {
            continue;
        };
        if tried.insert(extension.to_ascii_lowercase()) {
            match manager.client_for_file(entry.path(), cancellation).await {
                Err(LspError::NoServerForFile { .. }) => {}
                result => return result,
            }
        }
        tokio::task::yield_now().await;
    }
    Err(LspError::NoServerForFile {
        path: root.to_owned(),
    })
}

async fn rpc(
    client: &LspClient,
    operation: LspOperation,
    params: JsonValue,
    uri: &str,
    cancellation: &CancellationToken,
    timeout: Option<Duration>,
) -> Result<LspResponse, LspError> {
    let method = operation.method();
    let request = client.request(method, params, cancellation);
    let response = match timeout {
        Some(timeout) => {
            tokio::time::timeout(timeout, request)
                .await
                .map_err(|_| LspError::Timeout {
                    method: method.to_owned(),
                    timeout,
                })?
        }
        None => request.await,
    }?;
    operation.normalize(response, uri)
}

fn error(name: &str, message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        name: Some(name.to_owned()),
        message: message.into(),
        stack: None,
    }
}

fn worker_closed() -> AgentToolError {
    error("LspRuntimeError", "LSP worker is no longer running")
}

fn lsp_error(cause: LspError) -> AgentToolError {
    match cause {
        LspError::Cancelled => error("AbortError", cause.to_string()),
        LspError::ServerNotFound { command } => error(
            "LspServerNotFound",
            format!("LSP server not found: executable {command:?}"),
        ),
        LspError::NoServerForFile { path } => error(
            "LspServerNotFound",
            format!("{CONFIGURE_SERVERS} for {}", path.display()),
        ),
        LspError::Timeout { .. } => error("LspTimeout", cause.to_string()),
        _ => error("LspError", cause.to_string()),
    }
}

fn uri_path(uri: &str) -> Option<PathBuf> {
    uri.strip_prefix("file://")?;
    let path = PathBuf::from(normalize_path(
        uri,
        &PathInputOptions {
            expand_tilde: false,
            ..Default::default()
        },
    ));
    path.is_absolute().then_some(path)
}

struct GitignoreFilter<'a> {
    root: &'a Path,
    rules: HashMap<PathBuf, Option<Gitignore>>,
}

impl GitignoreFilter<'_> {
    fn visible(&mut self, uri: &str) -> bool {
        let Some(path) = uri_path(uri).filter(|path| path.starts_with(self.root)) else {
            return true;
        };
        let mut children: Vec<_> = path
            .ancestors()
            .take_while(|path| *path != self.root)
            .collect();
        let mut matchers = Vec::new();
        while let Some(child) = children.pop() {
            let Some(parent) = child.parent() else { break };
            matchers.push(parent);
            let is_dir = child != path;
            let ignored = matchers.iter().rev().find_map(|dir| {
                let rules = self.rules.entry(dir.to_path_buf()).or_insert_with(|| {
                    let mut builder = GitignoreBuilder::new(dir);
                    let _ = builder.add(dir.join(".gitignore"));
                    builder.build().ok().filter(|rules| !rules.is_empty())
                });
                let matched = rules.as_ref()?.matched(child, is_dir);
                (!matched.is_none()).then(|| matched.is_ignore())
            });
            if ignored == Some(true) {
                return false;
            }
        }
        true
    }
}

fn filter_document_symbols(symbols: &mut Vec<DocumentSymbol>, filter: &mut GitignoreFilter<'_>) {
    symbols.retain_mut(|symbol| {
        if !filter.visible(&symbol.location.uri) {
            return false;
        }
        filter_document_symbols(&mut symbol.children, filter);
        true
    });
}

fn build_result(
    operation: LspOperation,
    file_path: Option<String>,
    root: &Path,
    mut response: LspResponse,
) -> AgentToolResult<JsonValue> {
    let repo_root = root
        .ancestors()
        .find(|path| path.join(".git").exists())
        .unwrap_or(root);
    let mut filter = GitignoreFilter {
        root: repo_root,
        rules: HashMap::new(),
    };
    let lines: Vec<String> = match &mut response {
        LspResponse::Locations(locations) => {
            locations.retain(|item| filter.visible(&item.uri));
            locations
                .iter()
                .map(|item| display_location(root, &item.uri, Some(item.range)))
                .collect()
        }
        LspResponse::Hover(hover) => hover
            .iter()
            .map(|hover| {
                hover
                    .contents
                    .iter()
                    .map(|part| match part {
                        HoverContent::PlainText { value } | HoverContent::Markdown { value } => {
                            value.clone()
                        }
                        HoverContent::Code { language, value } => {
                            format!("```{language}\n{value}\n```")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
            .collect(),
        LspResponse::DocumentSymbols(symbols) => {
            filter_document_symbols(symbols, &mut filter);
            symbols
                .iter()
                .map(|item| display_document_symbol(root, item, 0))
                .collect()
        }
        LspResponse::WorkspaceSymbols(symbols) => {
            symbols.retain(|item| filter.visible(&item.location.uri));
            symbols
                .iter()
                .map(|item| {
                    let location = display_location(root, &item.location.uri, item.location.range);
                    format!("{} — {location}", item.name)
                })
                .collect()
        }
        LspResponse::CallHierarchyItems(items) => {
            items.retain(|item| filter.visible(&item.uri));
            items
                .iter()
                .map(|item| display_symbol(root, &item.name, &item.uri, item.selection_range))
                .collect()
        }
        LspResponse::IncomingCalls(calls) => {
            calls.retain(|call| filter.visible(&call.from.uri));
            calls
                .iter()
                .map(|call| {
                    display_symbol(
                        root,
                        &call.from.name,
                        &call.from.uri,
                        call.from.selection_range,
                    )
                })
                .collect()
        }
        LspResponse::OutgoingCalls(calls) => {
            calls.retain(|call| filter.visible(&call.to.uri));
            calls
                .iter()
                .map(|call| {
                    display_symbol(root, &call.to.name, &call.to.uri, call.to.selection_range)
                })
                .collect()
        }
    };
    let result_count = lines.len();
    let mut text = format!(
        "{}: {result_count} result{}",
        operation.method(),
        if result_count == 1 { "" } else { "s" }
    );
    for line in lines {
        text.push('\n');
        text.push_str(&line);
    }
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text,
            text_signature: None,
        })],
        details: kiana_json::normalize_numbers(json!({
            "operation": operation,
            "filePath": file_path,
            "resultCount": result_count,
            "result": response,
        })),
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn display_document_symbol(root: &Path, item: &DocumentSymbol, depth: usize) -> String {
    let name = display_symbol(root, &item.name, &item.location.uri, item.selection_range);
    let mut text = format!("{}{name}", "  ".repeat(depth));
    for child in &item.children {
        text.push('\n');
        text.push_str(&display_document_symbol(root, child, depth + 1));
    }
    text
}

fn display_symbol(root: &Path, name: &str, uri: &str, range: Range) -> String {
    format!("{name} — {}", display_location(root, uri, Some(range)))
}

fn display_location(root: &Path, uri: &str, range: Option<Range>) -> String {
    let path = uri_path(uri);
    let name = path
        .as_deref()
        .map(|path| path.strip_prefix(root).unwrap_or(path).to_string_lossy());
    let name = name.as_deref().unwrap_or(uri);
    match range {
        Some(range) => format!(
            "{name}:{}:{}",
            u64::from(range.start.line) + 1,
            u64::from(range.start.character) + 1
        ),
        None => name.to_owned(),
    }
}
