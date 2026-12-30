//! Model-facing code intelligence backed by configured stdio language servers.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::types::JsonValue;
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_lsp::{LspOperation, LspResponse};
use serde::Deserialize;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::definition::wrap_tool_definition;
use crate::path_utils::resolve_to_cwd;
#[cfg(feature = "tui")]
use crate::renderers::lsp_renderers;

mod bridge;
pub(crate) mod edit_diagnostics;
mod tool_result;

use tool_result::build_result;

pub use bridge::{
    DiagnosticsRecvError, DiagnosticsSubscription, LspDocument, PublishDiagnostics, SharedLspBridge,
};
pub use kiana_lsp::normalize::{Position, Range};
pub use kiana_lsp::relations;
pub use kiana_lsp::{
    DiagnosticReport, DiscoveryPolicy, LspClient, LspConfig, LspError, LspServerConfig,
    LspServerManager,
};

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
    /// Named settings entries retain their identity for built-in discovery and overrides.
    pub named_servers: IndexMap<String, LspServerConfig>,
    /// Supply a shared manager for the server lifecycle.
    pub manager: Option<Arc<LspServerManager>>,
    /// Overrides owned-server timeouts and can shorten an injected manager's deadline.
    pub request_timeout: Option<Duration>,
    /// Controls discovery of workspace executables.
    pub discovery_policy: DiscoveryPolicy,
}

impl LspToolOptions {
    /// 从合并后的 `tools` 配置对象解析 `tools.lsp.servers`。
    pub fn from_tools_value(tools: &JsonValue) -> Option<Self> {
        let servers_value = tools.get("lsp")?.get("servers")?;
        let named_servers: IndexMap<_, _> = servers_value
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, entry)| {
                let mut server = LspServerConfig::deserialize(entry).ok()?;
                let builtin = server.inherit_file_selectors(name);
                (builtin || server.disabled || !server.command.trim().is_empty())
                    .then(|| (name.clone(), server))
            })
            .collect();
        let servers: Vec<_> = servers_value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| LspServerConfig::deserialize(entry).ok())
            .filter(|server| !server.command.trim().is_empty())
            .collect();
        (!named_servers.is_empty() || !servers.is_empty()).then_some(Self {
            servers,
            named_servers,
            ..Default::default()
        })
    }

    /// Creates the bridge and retains its pool for subsequent tool construction.
    /// Pass these same options to the tool factory after obtaining the bridge.
    pub fn shared_bridge(&mut self, cwd: &str) -> Option<SharedLspBridge> {
        if self.manager.is_none() && self.servers.is_empty() && self.named_servers.is_empty() {
            return None;
        }
        let workspace_root = resolve_to_cwd(".", cwd);
        let workspace_route = self
            .named_servers
            .values()
            .chain(&self.servers)
            .find_map(|server| {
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
        let manager = self.manager.get_or_insert_with(|| {
            let config = LspConfig {
                servers: self
                    .named_servers
                    .iter()
                    .map(|(name, server)| (name.clone(), server.clone()))
                    .chain(
                        self.servers
                            .iter()
                            .cloned()
                            .enumerate()
                            .map(|(index, server)| (index.to_string(), server)),
                    )
                    .map(|(name, mut server)| {
                        if let Some(timeout) = self.request_timeout {
                            server.request_timeout = timeout;
                        }
                        (name, server)
                    })
                    .collect(),
            };
            Arc::new(
                LspServerManager::new(config, &workspace_root)
                    .with_discovery_policy(self.discovery_policy),
            )
        });
        Some(
            SharedLspBridge::new(Arc::clone(manager), workspace_root)
                .with_tool_routing(workspace_route, self.request_timeout),
        )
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
            let encoded = kiana_json::stringify(&json!(operation));
            let operation_name = encoded.trim_matches('"');
            json!({
                "properties": {"operation": {
                    "const": operation,
                    "description": (format!("Run the {operation_name} language server operation."))
                }},
                "required": required,
            })
        })
        .collect();
    json!({
        "type": "object",
        "properties": {
            "operation": {
                "type": "string",
                "enum": OPERATIONS,
                "description": "Language server operation to run. Required fields depend on the operation: workspaceSymbol needs query; documentSymbol needs filePath; position operations need filePath, line, and character."
            },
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
    let bridge = options.unwrap_or_default().shared_bridge(&cwd);
    #[cfg(feature = "tui")]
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
        #[cfg(feature = "tui")]
        render_shell: renderers.render_shell,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: Some(false),
        prepare_loadout: None,
        execution_mode: Some(kiana_agent_core::ToolExecutionMode::Parallel),
        execute: Arc::new(LspExecute { cwd, bridge }),
        #[cfg(feature = "tui")]
        render_call: renderers.render_call,
        #[cfg(feature = "tui")]
        render_result: renderers.render_result,
    }
}

pub fn create_lsp_tool(cwd: impl Into<String>, options: Option<LspToolOptions>) -> AgentTool {
    wrap_tool_definition(create_lsp_tool_definition(cwd, options), None)
}

struct LspExecute {
    cwd: String,
    bridge: Option<SharedLspBridge>,
}

type ToolResult = Result<AgentToolResult<JsonValue>, AgentToolError>;

struct Request {
    input: Input,
    root: PathBuf,
    path: Option<PathBuf>,
    cancellation: CancellationToken,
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

            let bridge = self
                .bridge
                .as_ref()
                .ok_or_else(|| error("LspServerNotFound", CONFIGURE_SERVERS))?;
            run_request(
                bridge,
                &Request {
                    input,
                    root,
                    path,
                    cancellation,
                },
            )
            .await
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

async fn run_request(bridge: &SharedLspBridge, request: &Request) -> ToolResult {
    let input = &request.input;
    let cancellation = &request.cancellation;
    let response = async {
        if input.operation == LspOperation::WorkspaceSymbol {
            let response = bridge
                .workspace_symbols(
                    request.path.as_deref(),
                    input.query.as_deref().unwrap_or_default(),
                    cancellation,
                )
                .await?;
            return input.operation.normalize(response, "");
        }

        let path = request
            .path
            .as_deref()
            .expect("document operations require filePath");
        let document = bridge.route_file(path, cancellation).await?;
        document.did_open(cancellation).await?;
        let uri = document.uri();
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
            let prepare = LspOperation::PrepareCallHierarchy;
            let result = document
                .request(prepare.method(), params, cancellation)
                .await?;
            let prepared = prepare.normalize(result, uri)?;
            let LspResponse::CallHierarchyItems(items) = prepared else {
                unreachable!("prepareCallHierarchy produces call hierarchy items");
            };
            let Some(item) = items.into_iter().next() else {
                return input.operation.normalize(JsonValue::Null, uri);
            };
            params = json!({"item": item});
        }
        let result = document
            .request(input.operation.method(), params, cancellation)
            .await?;
        input.operation.normalize(result, uri)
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

fn error(name: &str, message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        name: Some(name.to_owned()),
        message: message.into(),
        stack: None,
    }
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
        LspError::Timeout { .. } | LspError::RequestTimedOut { .. } => {
            error("LspTimeout", cause.to_string())
        }
        _ => error("LspError", cause.to_string()),
    }
}
