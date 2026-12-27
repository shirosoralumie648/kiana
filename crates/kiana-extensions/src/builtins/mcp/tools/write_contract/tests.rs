//! 写合同回放测试：内存 JSON-RPC fake MCP 服务器 + fake 宿主上下文。
//!
//! 覆盖 D1/D2 协作文档场景、只返回 `saved:true`、内容相同但版本前进、冲突后读取失败、
//! 工具 schema 变化、写操作超时、advisory 模式、header 修订源与合同校验。

use super::super::{
    McpGetClientFn, McpToolCaller, McpToolDefinitionOptions,
    create_mcp_tool_definition_with_effects, effects, text_block,
};
use super::contract::WriteMode;
use super::diff::{MAX_DIFF_ENTRIES, build_diff};
use super::receipts::{ReadReceipt, ReceiptKey, WriteMetrics, object_key};
use super::*;
use crate::builtins::mcp::config::McpExposure;
use crate::builtins::mcp::tools::effects::ResolveRead;
use async_trait::async_trait;
use kiana_agent_core::{
    AgentTool, AgentToolCallOutcome, AgentToolError, AgentToolResult, ThinkingLevel,
};
use kiana_ai::types::{JsonValue, Model, ToolCall, UserContentBlock};
use kiana_config::models::registry::ModelRegistry;
use kiana_config::models::resolver::ScopedModel;
use kiana_ext_api::BoxFuture;
use kiana_ext_api::tool_types::{ToolDefinition, ToolNamespace};
use kiana_ext_api::types::{
    CompactOptions, ContextUsage, ExecuteToolOptions, ExtensionContextApi, ExtensionMode,
    ExtensionToolContextApi,
};
use kiana_ext_api::ui::ExtensionUiContext;
use kiana_mcp::auth_provider::McpTransportError;
use kiana_mcp::protocol_types::CallToolResult;
use kiana_mcp::testing::{InMemoryTransport, create_in_memory_transport_pair};
use kiana_mcp::{
    LATEST_PROTOCOL_VERSION, McpClient, McpClientOptions, McpRequestOptions, Tool as McpTool,
};
use kiana_session_core::session_manager::{ReadonlySessionManager, SessionManager};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const SERVER: &str = "docs";
const READ_HOST: &str = "mcp__docs__doc_get";
const WRITE_HOST: &str = "mcp__docs__doc_update";

#[derive(Clone, Debug)]
struct Doc {
    version: u64,
    title: String,
    body: String,
}

struct ServerState {
    docs: BTreeMap<String, Doc>,
    reads: Vec<Value>,
    writes: Vec<Value>,
    applied: BTreeMap<String, u64>,
    saved_only: bool,
    omit_read_revision: bool,
    fail_reads: bool,
    read_delay_ms: u64,
    write_hang: bool,
    read_hang: bool,
    header_mode: bool,
}

impl ServerState {
    fn with_docs() -> Self {
        let mut docs = BTreeMap::new();
        docs.insert(
            "D1".to_owned(),
            Doc {
                version: 18,
                title: "Draft 18".to_owned(),
                body: "old body".to_owned(),
            },
        );
        docs.insert(
            "D2".to_owned(),
            Doc {
                version: 5,
                title: "Doc 2".to_owned(),
                body: "d2 body".to_owned(),
            },
        );
        Self {
            docs,
            reads: Vec::new(),
            writes: Vec::new(),
            applied: BTreeMap::new(),
            saved_only: false,
            omit_read_revision: false,
            fail_reads: false,
            read_delay_ms: 0,
            write_hang: false,
            read_hang: false,
            header_mode: false,
        }
    }
}

type SharedState = Arc<Mutex<ServerState>>;

enum Reply {
    Now(Value),
    After(u64, Value),
    Hang,
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "isError": true
    })
}

fn handle_call(state: &SharedState, name: &str, args: &Value) -> Reply {
    let mut state = state.lock().unwrap();
    match name {
        "doc_get" => {
            state.reads.push(args.clone());
            if state.read_hang {
                return Reply::Hang;
            }
            let delay = state.read_delay_ms;
            if state.fail_reads {
                return Reply::Now(tool_error("read service unavailable"));
            }
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let Some(doc) = state.docs.get(id).cloned() else {
                return Reply::Now(tool_error("document not found"));
            };
            let mut structured = json!({
                "id": id,
                "title": doc.title,
                "body": doc.body,
            });
            if state.header_mode {
                structured["headers"] = json!({"ETag": format!("W/\"r{}\"", doc.version)});
            } else if !state.omit_read_revision {
                structured["version"] = json!(doc.version);
            }
            Reply::After(
                delay,
                json!({
                    "content": [{"type": "text", "text": "ok"}],
                    "structuredContent": structured,
                    "isError": false
                }),
            )
        }
        "doc_update" => {
            state.writes.push(args.clone());
            if state.write_hang {
                return Reply::Hang;
            }
            let id = args.get("id").and_then(Value::as_str).unwrap_or("");
            let Some(current) = state.docs.get(id).cloned() else {
                return Reply::Now(tool_error("document not found"));
            };
            if state.header_mode {
                let expected = format!("W/\"r{}\"", current.version);
                if args.get("ifMatch").and_then(Value::as_str) != Some(expected.as_str()) {
                    return Reply::Now(json!({
                        "content": [{
                            "type": "text",
                            "text": format!("If-Match mismatch: current ETag is {expected}")
                        }],
                        "structuredContent": {
                            "statusCode": 409,
                            "errorCode": "version_mismatch"
                        },
                        "isError": true
                    }));
                }
            } else if let Some(provided) = args.get("version")
                && provided.as_u64() != Some(current.version)
            {
                return Reply::Now(json!({
                    "content": [{
                        "type": "text",
                        "text": format!("version mismatch: current is {}", current.version)
                    }],
                    "structuredContent": {
                        "conflict": true,
                        "errorCode": "version_mismatch",
                        "statusCode": 409,
                        "currentVersion": current.version
                    },
                    "isError": true
                }));
            }
            let version = {
                let doc = state.docs.get_mut(id).unwrap();
                if let Some(title) = args.get("title").and_then(Value::as_str) {
                    doc.title = title.to_owned();
                }
                if let Some(body) = args.get("body").and_then(Value::as_str) {
                    doc.body = body.to_owned();
                }
                doc.version += 1;
                doc.version
            };
            *state.applied.entry(id.to_owned()).or_default() += 1;
            let structured = if state.saved_only {
                json!({"saved": true})
            } else {
                json!({"saved": true, "id": id, "version": version})
            };
            Reply::Now(json!({
                "content": [{"type": "text", "text": "saved"}],
                "structuredContent": structured,
                "isError": false
            }))
        }
        other => Reply::Now(tool_error(&format!("unknown tool: {other}"))),
    }
}

fn spawn_server(server: InMemoryTransport, state: SharedState) {
    let handler_state = state.clone();
    let remote = server.clone();
    server.on_message(move |request: &Value| {
        let Some(id) = request.get("id").cloned() else {
            return Ok(());
        };
        let result = match request["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": LATEST_PROTOCOL_VERSION,
                "serverInfo": {"name": "fake-docs", "version": "1"},
                "capabilities": {"tools": {}}
            }),
            Some("tools/call") => {
                let name = request["params"]["name"].as_str().unwrap_or("");
                let args = request["params"]["arguments"].clone();
                match handle_call(&handler_state, name, &args) {
                    Reply::Now(result) => result,
                    Reply::After(delay, result) => {
                        let remote = remote.clone();
                        tokio::spawn(async move {
                            if delay > 0 {
                                tokio::time::sleep(Duration::from_millis(delay)).await;
                            }
                            remote
                                .send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
                                .await
                                .unwrap();
                        });
                        return Ok(());
                    }
                    Reply::Hang => return Ok(()),
                }
            }
            _ => return Ok(()),
        };
        let remote = remote.clone();
        tokio::spawn(async move {
            remote
                .send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
                .await
                .unwrap();
        });
        Ok(())
    });
}

struct Wire(McpClient);

#[async_trait]
impl McpToolCaller for Wire {
    async fn call_tool(
        &self,
        name: &str,
        args: Value,
        options: &McpRequestOptions,
    ) -> Result<CallToolResult, McpTransportError> {
        self.0
            .call_tool(name, args.as_object().cloned(), options)
            .await
    }
}

struct FakeInner {
    fallback: Arc<dyn ExtensionToolContextApi>,
    session: SessionManager,
    cwd: PathBuf,
    tools: Mutex<HashMap<String, ToolDefinition>>,
    seq: AtomicU64,
    confirmations: Mutex<Vec<Value>>,
}

#[derive(Clone)]
struct FakeContext {
    inner: Arc<FakeInner>,
}

impl FakeContext {
    fn confirm(&self, args: &Value) -> bool {
        self.inner.confirmations.lock().unwrap().push(args.clone());
        true
    }
}

fn tool_call(id: &str, name: &str, args: Value) -> ToolCall {
    serde_json::from_value(json!({
        "type": "toolCall",
        "id": id,
        "name": name,
        "arguments": args
    }))
    .expect("tool call")
}

fn outcome_error(id: &str, name: &str, args: Value, message: String) -> AgentToolCallOutcome {
    AgentToolCallOutcome {
        tool_call: tool_call(id, name, args),
        result: AgentToolResult {
            content: vec![text_block(message)],
            details: Value::Null,
            structured_content: None,
            usage: None,
            is_error: Some(true),
            terminate: None,
        },
        is_error: true,
        duration_ms: Some(0.0),
    }
}

impl ExtensionContextApi for FakeContext {
    fn ui(&self) -> &dyn ExtensionUiContext {
        self.inner.fallback.ui()
    }

    fn mode(&self) -> ExtensionMode {
        ExtensionMode::Tui
    }

    fn has_ui(&self) -> bool {
        false
    }

    fn cwd(&self) -> &std::path::Path {
        &self.inner.cwd
    }

    fn session_manager(&self) -> &dyn ReadonlySessionManager {
        &self.inner.session
    }

    fn model_registry(&self) -> &ModelRegistry {
        self.inner.fallback.model_registry()
    }

    fn model(&self) -> Option<Model> {
        None
    }

    fn scoped_models(&self) -> Vec<ScopedModel> {
        Vec::new()
    }

    fn thinking_level(&self) -> Option<ThinkingLevel> {
        None
    }

    fn is_idle(&self) -> bool {
        true
    }

    fn is_project_trusted(&self) -> bool {
        false
    }

    fn signal(&self) -> Option<CancellationToken> {
        None
    }

    fn abort(&self) {}

    fn has_pending_messages(&self) -> bool {
        false
    }

    fn shutdown(&self) {}

    fn get_context_usage(&self) -> Option<ContextUsage> {
        None
    }

    fn compact(&self, _options: Option<CompactOptions>) {}

    fn get_system_prompt(&self) -> String {
        String::new()
    }
}

impl ExtensionToolContextApi for FakeContext {
    fn tools(&self) -> Vec<AgentTool> {
        Vec::new()
    }

    fn execute_tool<'a>(
        &'a self,
        name: &'a str,
        args: JsonValue,
        options: Option<ExecuteToolOptions>,
    ) -> BoxFuture<'a, AgentToolCallOutcome> {
        let inner = self.inner.clone();
        let name = name.to_owned();
        Box::pin(async move {
            let seq = inner.seq.fetch_add(1, Ordering::Relaxed);
            let call_id = format!("{name}/{seq}");
            let call_args = args.clone();
            let definition = inner.tools.lock().unwrap().get(&name).cloned();
            let Some(definition) = definition else {
                return outcome_error(&call_id, &name, args, format!("未知工具: {name}"));
            };
            let (signal, on_update) = match options {
                Some(options) => (options.signal, options.on_update),
                None => (None, None),
            };
            let ctx: Arc<dyn ExtensionToolContextApi> = Arc::new(FakeContext {
                inner: inner.clone(),
            });
            match definition
                .execute
                .execute(&call_id, args, signal.as_ref(), on_update, ctx)
                .await
            {
                Ok(result) => AgentToolCallOutcome {
                    tool_call: tool_call(&call_id, &name, call_args),
                    is_error: result.is_error == Some(true),
                    result,
                    duration_ms: Some(0.0),
                },
                Err(error) => outcome_error(&call_id, &name, call_args, error.message),
            }
        })
    }
}

struct Harness {
    state: SharedState,
    receipts: WriteReceipts,
    ctx: FakeContext,
    read: ToolDefinition,
    write: ToolDefinition,
    client: Arc<Wire>,
    client_error: Arc<Mutex<Option<String>>>,
}

fn default_contract() -> Value {
    json!({
        "readTool": "doc_get",
        "objectIdPath": "id",
        "revision": {"field": "version"},
        "writeTool": "doc_update",
        "writeObjectArgument": "id",
        "writeRevisionArgument": "version",
        "readObjectArgument": "id",
        "mode": "conditional",
        "refreshTimeoutMs": 50,
        "conflict": {
            "errorCodes": ["version_mismatch"],
            "statusCodes": [409],
            "structuredFields": ["conflict"],
            "messageContains": ["version mismatch", "If-Match"]
        }
    })
}

fn header_contract() -> Value {
    json!({
        "readTool": "doc_get",
        "objectIdPath": "/id",
        "revision": {"header": "ETag"},
        "writeTool": "doc_update",
        "writeObjectArgument": "id",
        "writeRevisionArgument": "ifMatch",
        "readObjectArgument": "id",
        "mode": "conditional",
        "refreshTimeoutMs": 50,
        "conflict": {
            "errorCodes": ["version_mismatch"],
            "statusCodes": [409],
            "messageContains": ["If-Match"]
        }
    })
}

fn advisory_contract() -> Value {
    json!({
        "readTool": "doc_get",
        "objectIdPath": "id",
        "revision": {"field": "version"},
        "writeTool": "doc_update",
        "writeObjectArgument": "id",
        "mode": "advisory"
    })
}

fn mcp_tool(name: &str, properties: &[&str], read_only: bool) -> McpTool {
    let mut props = serde_json::Map::new();
    for property in properties {
        props.insert((*property).to_owned(), json!({"type": "string"}));
    }
    serde_json::from_value(json!({
        "name": name,
        "inputSchema": {"type": "object", "properties": props},
        "annotations": {"readOnlyHint": read_only}
    }))
    .expect("mcp tool")
}

async fn harness(contract: Value, write_timeout_ms: f64, read_timeout_ms: f64) -> Harness {
    let contract: WriteContract = serde_json::from_value(contract).expect("write contract");
    let state: SharedState = Arc::new(Mutex::new(ServerState::with_docs()));
    let pair = create_in_memory_transport_pair();
    spawn_server(pair.server.clone(), state.clone());
    pair.server.start().await.unwrap();
    let wire = Arc::new(Wire(McpClient::new(McpClientOptions::default())));
    wire.0.connect(Arc::new(pair.client)).await.unwrap();
    let client = wire.clone();
    let client_error = Arc::new(Mutex::new(None::<String>));
    let error_slot = client_error.clone();
    let get_client: McpGetClientFn = Arc::new(move || {
        let client = client.clone();
        let error_slot = error_slot.clone();
        Box::pin(async move {
            if let Some(message) = error_slot.lock().unwrap().clone() {
                return Err(McpTransportError::new(message.as_str()));
            }
            let caller: Arc<dyn McpToolCaller> = client;
            Ok(caller)
        })
    });
    let receipts = WriteReceipts::default();
    let resolve_read: ResolveRead =
        Arc::new(|name| (name == "doc_get").then(|| READ_HOST.to_owned()));
    let read_guard = WriteGuard::new(
        SERVER.to_owned(),
        "doc_get",
        std::slice::from_ref(&contract),
        receipts.clone(),
        resolve_read.clone(),
    );
    let write_guard = WriteGuard::new(
        SERVER.to_owned(),
        "doc_update",
        std::slice::from_ref(&contract),
        receipts.clone(),
        resolve_read,
    );
    let read_options = McpToolDefinitionOptions {
        server: SERVER.to_owned(),
        tool: mcp_tool("doc_get", &["id"], true),
        name: READ_HOST.to_owned(),
        exposure: McpExposure::Direct,
        namespace: ToolNamespace {
            name: "mcp".to_owned(),
            aliases: None,
            description: None,
            instructions: None,
        },
        timeout_ms: read_timeout_ms,
        get_client: get_client.clone(),
        readable_resources: None,
    };
    let write_options = McpToolDefinitionOptions {
        server: SERVER.to_owned(),
        tool: mcp_tool(
            "doc_update",
            &["id", "version", "ifMatch", "title", "body"],
            false,
        ),
        name: WRITE_HOST.to_owned(),
        exposure: McpExposure::Direct,
        namespace: ToolNamespace {
            name: "mcp".to_owned(),
            aliases: None,
            description: None,
            instructions: None,
        },
        timeout_ms: write_timeout_ms,
        get_client,
        readable_resources: None,
    };
    let read = create_mcp_tool_definition_with_effects(
        read_options,
        effects::EffectContract::default(),
        None,
        effects::Effects::default(),
        None,
        read_guard,
    );
    let write = create_mcp_tool_definition_with_effects(
        write_options,
        effects::EffectContract::default(),
        None,
        effects::Effects::default(),
        None,
        write_guard,
    );
    let mut tools = HashMap::new();
    tools.insert(read.name.clone(), read.clone());
    tools.insert(write.name.clone(), write.clone());
    let cwd = std::env::temp_dir().to_string_lossy().into_owned();
    let session = SessionManager::in_memory(&cwd, None, None).expect("session");
    let inner = Arc::new(FakeInner {
        fallback: kiana_tools::definition::missing_tool_context(),
        session,
        cwd: PathBuf::from(cwd),
        tools: Mutex::new(tools),
        seq: AtomicU64::new(0),
        confirmations: Mutex::new(Vec::new()),
    });
    let ctx = FakeContext { inner };
    Harness {
        state,
        receipts,
        ctx,
        read,
        write,
        client: wire,
        client_error,
    }
}

impl Harness {
    async fn read_doc(
        &self,
        call_id: &str,
        args: Value,
    ) -> Result<AgentToolResult<Value>, AgentToolError> {
        self.read
            .execute
            .execute(
                call_id,
                args,
                None,
                None,
                Arc::new(self.ctx.clone()) as Arc<dyn ExtensionToolContextApi>,
            )
            .await
    }

    async fn write_doc(
        &self,
        call_id: &str,
        args: Value,
    ) -> Result<AgentToolResult<Value>, AgentToolError> {
        self.write
            .execute
            .execute(
                call_id,
                args,
                None,
                None,
                Arc::new(self.ctx.clone()) as Arc<dyn ExtensionToolContextApi>,
            )
            .await
    }

    async fn confirmed_write(
        &self,
        call_id: &str,
        args: Value,
    ) -> Result<AgentToolResult<Value>, AgentToolError> {
        assert!(self.ctx.confirm(&args), "fake confirm 应批准写入");
        self.write_doc(call_id, args).await
    }

    async fn close(&self) {
        let _ = self.client.0.close().await;
    }
}

fn output_text(result: &AgentToolResult<Value>) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.as_str()),
            UserContentBlock::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn external_update(state: &SharedState, id: &str, title: &str, body: &str) {
    let mut state = state.lock().unwrap();
    let doc = state.docs.get_mut(id).expect("document");
    doc.version += 1;
    doc.title = title.to_owned();
    doc.body = body.to_owned();
}

fn external_bump_version(state: &SharedState, id: &str) {
    let mut state = state.lock().unwrap();
    state.docs.get_mut(id).expect("document").version += 1;
}

fn doc_snapshot(state: &SharedState, id: &str) -> Doc {
    state
        .lock()
        .unwrap()
        .docs
        .get(id)
        .expect("document")
        .clone()
}

#[tokio::test(start_paused = true)]
async fn d1_d2_replay_blocks_stale_write_refreshes_and_requires_reconfirmation() {
    let h = harness(default_contract(), 500.0, 1_000.0).await;
    h.state.lock().unwrap().read_delay_ms = 25;

    let read_d1 = h.read_doc("read-d1", json!({"id": "D1"})).await.unwrap();
    assert_ne!(read_d1.is_error, Some(true));
    assert_eq!(read_d1.details["writeReceipts"][0]["status"], "recorded");
    assert_eq!(read_d1.details["writeReceipts"][0]["objectId"], "D1");
    assert_eq!(read_d1.details["writeReceipts"][0]["revision"], 18);
    assert_eq!(read_d1.details["writeReceipts"][0]["toolCallId"], "read-d1");
    assert!(
        read_d1.details["writeReceipts"][0]["argsSha256"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );
    assert!(
        read_d1.details["writeReceipts"][0]["outputSha256"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );
    assert!(output_text(&read_d1).contains("已记录读取回执"));
    assert!(output_text(&read_d1).contains("版本 18"));

    let read_d2 = h.read_doc("read-d2", json!({"id": "D2"})).await.unwrap();
    assert_eq!(read_d2.details["writeReceipts"][0]["status"], "recorded");
    assert_eq!(read_d2.details["writeReceipts"][0]["revision"], 5);

    // 别人在 D1 读取之后更新到 r19。
    external_update(&h.state, "D1", "Draft 19 by someone", "someone else body");
    assert_eq!(doc_snapshot(&h.state, "D1").version, 19);

    let old_write = json!({
        "id": "D1",
        "version": 18,
        "title": "My edit",
        "body": "my body"
    });
    let first = h.confirmed_write("write-d1-old", old_write).await.unwrap();
    assert_eq!(first.is_error, Some(true));
    let guard = &first.details["writeGuard"];
    assert_eq!(guard["status"], "conflict");
    assert_eq!(guard["retried"], false);
    assert_eq!(guard["requiresConfirmation"], true);
    assert_eq!(guard["receiptStale"], false);
    assert_eq!(guard["oldRevision"], 18);
    assert_eq!(guard["newRevision"], 19);
    assert_eq!(guard["diff"]["contentSame"], false);
    let changed = guard["diff"]["changed"].as_array().expect("changed");
    assert!(changed.iter().any(|entry| entry["path"] == "/title"));
    assert!(changed.iter().any(|entry| entry["path"] == "/body"));
    assert!(changed.iter().all(|entry| entry["path"] != "/version"));
    let conflict_text = output_text(&first);
    assert!(conflict_text.contains("写入冲突"));
    assert!(conflict_text.contains("旧写入未重发"));
    assert!(conflict_text.contains("已自动重读 1 次"));
    assert!(conflict_text.contains("请基于新版本 19 重新起草修改"));
    assert!(conflict_text.contains("重新确认"));

    // 旧写没有重发，服务端 D1 仍是 r19 和别人的内容。
    {
        let state = h.state.lock().unwrap();
        assert_eq!(state.writes.len(), 1);
        assert_eq!(state.reads.len(), 3, "两次初始读取 + 一次自动重读");
        assert_eq!(state.reads[2], json!({"id": "D1"}));
        assert_eq!(state.applied.get("D1").copied().unwrap_or(0), 0);
    }
    let d1 = doc_snapshot(&h.state, "D1");
    assert_eq!(d1.version, 19);
    assert_eq!(d1.title, "Draft 19 by someone");
    assert_eq!(d1.body, "someone else body");

    // 模型基于新版本重新起草，并经 fake confirm 重新确认后再发一条 r19 条件写。
    let redraft = json!({
        "id": "D1",
        "version": 19,
        "title": "My edit on r19",
        "body": "merged body"
    });
    let second = h.confirmed_write("write-d1-r19", redraft).await.unwrap();
    assert_ne!(second.is_error, Some(true));
    assert_eq!(second.details["writeGuard"]["status"], "written");
    assert_eq!(second.details["writeGuard"]["injectedRevision"], 19);
    assert_eq!(second.details["writeGuard"]["receiptStale"], true);
    let d1 = doc_snapshot(&h.state, "D1");
    assert_eq!(d1.version, 20);
    assert_eq!(d1.title, "My edit on r19");
    assert_eq!(d1.body, "merged body");

    // D2 没被 D1 的冲突和回执过期误拦；模型乱填的版本会被回执版本覆盖。
    let d2_write = json!({
        "id": "D2",
        "version": 999,
        "title": "D2 updated",
        "body": "d2 new body"
    });
    let d2_result = h.confirmed_write("write-d2", d2_write).await.unwrap();
    assert_ne!(d2_result.is_error, Some(true));
    assert_eq!(d2_result.details["writeGuard"]["status"], "written");
    assert_eq!(d2_result.details["writeGuard"]["injectedRevision"], 5);
    assert_eq!(d2_result.details["writeGuard"]["modelRevision"], 999);
    assert!(output_text(&d2_result).contains("已被读取回执版本 5 覆盖"));
    let d2 = doc_snapshot(&h.state, "D2");
    assert_eq!(d2.version, 6);
    assert_eq!(d2.title, "D2 updated");

    let metrics = h.receipts.metrics();
    assert_eq!(metrics.conflict_blocks, 1);
    assert_eq!(metrics.normal_write_blocks, 0);
    assert_eq!(metrics.refresh_reads, 1);
    assert_eq!(metrics.refresh_latency_ms_total, 25);
    assert_eq!(metrics.writes_dispatched, 3);
    assert_eq!(metrics.writes_applied, 2);
    assert_eq!(h.receipts.writes_for(SERVER, &json!("D1")), 2);
    assert_eq!(h.receipts.writes_applied_for(SERVER, &json!("D1")), 1);
    assert_eq!(h.receipts.writes_for(SERVER, &json!("D2")), 1);
    assert_eq!(h.receipts.writes_applied_for(SERVER, &json!("D2")), 1);
    assert_eq!(h.ctx.inner.confirmations.lock().unwrap().len(), 3);
    {
        let state = h.state.lock().unwrap();
        assert_eq!(state.applied.get("D1").copied().unwrap_or(0), 1);
        assert_eq!(state.applied.get("D2").copied().unwrap_or(0), 1);
        assert_eq!(state.writes.len(), 3);
        assert_eq!(state.writes[1]["version"], 19);
        assert_eq!(state.writes[2]["version"], 5);
    }
    h.close().await;
}

#[tokio::test(start_paused = true)]
async fn missing_receipt_is_refused_and_read_without_revision_records_nothing() {
    let h = harness(default_contract(), 500.0, 1_000.0).await;

    let refused = h
        .confirmed_write(
            "write-no-read",
            json!({"id": "D1", "version": 18, "title": "x"}),
        )
        .await
        .unwrap();
    assert_eq!(refused.is_error, Some(true));
    assert_eq!(refused.details["writeGuard"]["status"], "refused");
    assert_eq!(
        refused.details["writeGuard"]["reason"],
        "missing_read_receipt"
    );
    assert!(output_text(&refused).contains("没有找到对象 D1 的已验证读取回执"));
    assert_eq!(h.state.lock().unwrap().writes.len(), 0);
    assert_eq!(h.receipts.metrics().refused_missing_receipt, 1);
    assert_eq!(h.receipts.metrics().writes_dispatched, 0);

    h.state.lock().unwrap().omit_read_revision = true;
    let read = h
        .read_doc("read-no-version", json!({"id": "D1"}))
        .await
        .unwrap();
    assert_ne!(read.is_error, Some(true));
    assert_eq!(read.details["writeReceipts"][0]["status"], "not_recorded");
    assert_eq!(
        read.details["writeReceipts"][0]["reason"],
        "missing_revision"
    );
    assert!(output_text(&read).contains("本次读取未记录回执"));
    assert!(
        h.receipts
            .receipt_for("unused", SERVER, &json!("D1"))
            .is_none()
    );
    let session = h.ctx.inner.session.get_session_id().to_owned();
    assert!(
        h.receipts
            .receipt_for(&session, SERVER, &json!("D1"))
            .is_none()
    );

    let refused = h
        .confirmed_write(
            "write-after-versionless-read",
            json!({"id": "D1", "version": 18, "title": "x"}),
        )
        .await
        .unwrap();
    assert_eq!(refused.is_error, Some(true));
    assert_eq!(refused.details["writeGuard"]["status"], "refused");
    assert_eq!(
        refused.details["writeGuard"]["reason"],
        "missing_read_receipt"
    );
    assert_eq!(h.state.lock().unwrap().writes.len(), 0);
    assert_eq!(h.receipts.metrics().refused_missing_receipt, 2);
    h.close().await;
}

#[tokio::test(start_paused = true)]
async fn saved_only_write_succeeds_and_stales_receipt_until_reread() {
    let h = harness(default_contract(), 500.0, 1_000.0).await;
    h.read_doc("read-d1", json!({"id": "D1"})).await.unwrap();
    h.state.lock().unwrap().saved_only = true;

    let first = h
        .confirmed_write(
            "write-saved-only",
            json!({"id": "D1", "version": 18, "title": "T1", "body": "B1"}),
        )
        .await
        .unwrap();
    assert_ne!(first.is_error, Some(true));
    assert_eq!(first.details["writeGuard"]["status"], "written");
    assert_eq!(first.details["writeGuard"]["receiptStale"], true);
    assert!(output_text(&first).contains("旧读取回执已标记为过期"));
    assert_eq!(doc_snapshot(&h.state, "D1").version, 19);
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);
    assert_eq!(h.receipts.metrics().writes_applied, 1);

    let blocked = h
        .confirmed_write(
            "write-reuse",
            json!({"id": "D1", "version": 18, "title": "T2"}),
        )
        .await
        .unwrap();
    assert_eq!(blocked.is_error, Some(true));
    assert_eq!(blocked.details["writeGuard"]["status"], "refused");
    assert_eq!(
        blocked.details["writeGuard"]["reason"],
        "stale_read_receipt"
    );
    assert!(output_text(&blocked).contains("已过期"));
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);
    assert_eq!(h.receipts.metrics().refused_stale_receipt, 1);

    h.state.lock().unwrap().saved_only = false;
    let reread = h
        .read_doc("read-d1-again", json!({"id": "D1"}))
        .await
        .unwrap();
    assert_eq!(reread.details["writeReceipts"][0]["revision"], 19);
    let second = h
        .confirmed_write(
            "write-after-reread",
            json!({"id": "D1", "version": 19, "title": "T3"}),
        )
        .await
        .unwrap();
    assert_ne!(second.is_error, Some(true));
    assert_eq!(second.details["writeGuard"]["status"], "written");
    assert_eq!(doc_snapshot(&h.state, "D1").version, 20);
    assert_eq!(h.receipts.metrics().writes_applied, 2);
    h.close().await;
}

#[tokio::test(start_paused = true)]
async fn same_content_version_advance_reports_content_same() {
    let h = harness(default_contract(), 500.0, 1_000.0).await;
    h.read_doc("read-d1", json!({"id": "D1"})).await.unwrap();
    external_bump_version(&h.state, "D1");

    let conflict = h
        .confirmed_write(
            "write-old",
            json!({"id": "D1", "version": 18, "title": "Draft 18", "body": "old body"}),
        )
        .await
        .unwrap();
    assert_eq!(conflict.is_error, Some(true));
    let guard = &conflict.details["writeGuard"];
    assert_eq!(guard["status"], "conflict");
    assert_eq!(guard["oldRevision"], 18);
    assert_eq!(guard["newRevision"], 19);
    assert_eq!(guard["diff"]["contentSame"], true);
    assert_eq!(guard["diff"]["changed"].as_array().unwrap().len(), 0);
    assert!(output_text(&conflict).contains("内容未变化，仅版本前进"));
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);
    assert_eq!(doc_snapshot(&h.state, "D1").version, 19);
    assert_eq!(h.receipts.metrics().conflict_blocks, 1);
    assert_eq!(h.receipts.metrics().refresh_reads, 1);

    let rewrite = h
        .confirmed_write(
            "write-new",
            json!({"id": "D1", "version": 19, "title": "Draft 19", "body": "new body"}),
        )
        .await
        .unwrap();
    assert_ne!(rewrite.is_error, Some(true));
    assert_eq!(rewrite.details["writeGuard"]["status"], "written");
    assert_eq!(doc_snapshot(&h.state, "D1").version, 20);
    assert_eq!(h.receipts.metrics().writes_applied, 1);
    h.close().await;
}

#[tokio::test(start_paused = true)]
async fn conflict_refresh_failure_reports_error_and_keeps_old_receipt_stale() {
    let h = harness(default_contract(), 500.0, 1_000.0).await;
    h.read_doc("read-d1", json!({"id": "D1"})).await.unwrap();
    external_update(&h.state, "D1", "Changed", "changed body");
    h.state.lock().unwrap().fail_reads = true;

    let failed = h
        .confirmed_write(
            "write-conflict-read-fail",
            json!({"id": "D1", "version": 18, "title": "mine"}),
        )
        .await
        .unwrap();
    assert_eq!(failed.is_error, Some(true));
    let guard = &failed.details["writeGuard"];
    assert_eq!(guard["status"], "conflict_refresh_failed");
    assert_eq!(guard["refresh"]["status"], "failed");
    assert_eq!(guard["refresh"]["reason"], "read_failed");
    assert_eq!(guard["refresh"]["reads"], 1);
    assert_eq!(guard["receiptStale"], true);
    assert_eq!(guard["oldRevision"], 18);
    assert_eq!(guard["retried"], false);
    let text = output_text(&failed);
    assert!(text.contains("自动重读失败"));
    assert!(text.contains("旧读取回执仍保留但已标记为过期"));
    assert!(text.contains("不会再用旧版本写入"));
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);
    assert_eq!(h.receipts.metrics().conflict_blocks, 1);
    assert_eq!(h.receipts.metrics().conflict_refresh_failures, 1);
    assert_eq!(h.receipts.metrics().refresh_reads, 1);

    let session = h.ctx.inner.session.get_session_id().to_owned();
    let receipt = h
        .receipts
        .receipt_for(&session, SERVER, &json!("D1"))
        .expect("旧回执仍保留");
    assert_eq!(receipt.revision, json!(18));
    assert!(receipt.stale);
    assert_eq!(
        receipt.stale_reason.as_deref(),
        Some("conflict_refresh_failed")
    );

    h.state.lock().unwrap().fail_reads = false;
    let blocked = h
        .confirmed_write(
            "write-after-refresh-fail",
            json!({"id": "D1", "version": 18, "title": "mine again"}),
        )
        .await
        .unwrap();
    assert_eq!(blocked.is_error, Some(true));
    assert_eq!(blocked.details["writeGuard"]["status"], "refused");
    assert_eq!(
        blocked.details["writeGuard"]["reason"],
        "stale_read_receipt"
    );
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);
    assert_eq!(h.receipts.metrics().refused_stale_receipt, 1);
    assert_eq!(doc_snapshot(&h.state, "D1").version, 19);
    h.close().await;
}

#[tokio::test(start_paused = true)]
async fn conflict_refresh_timeout_is_reported_without_retrying_old_write() {
    let mut contract = default_contract();
    contract["refreshTimeoutMs"] = json!(25);
    let h = harness(contract, 500.0, 1_000.0).await;
    h.read_doc("read-d1", json!({"id": "D1"})).await.unwrap();
    external_update(&h.state, "D1", "Changed", "changed body");
    h.state.lock().unwrap().read_hang = true;

    let failed = h
        .confirmed_write(
            "write-conflict-read-timeout",
            json!({"id": "D1", "version": 18, "title": "mine"}),
        )
        .await
        .unwrap();
    assert_eq!(failed.is_error, Some(true));
    let guard = &failed.details["writeGuard"];
    assert_eq!(guard["status"], "conflict_refresh_failed");
    assert_eq!(guard["refresh"]["reason"], "read_timeout");
    assert_eq!(guard["refresh"]["reads"], 1);
    assert_eq!(guard["refresh"]["latencyMs"], 25);
    assert_eq!(guard["receiptStale"], true);
    assert!(output_text(&failed).contains("读取超时"));
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);
    assert_eq!(h.receipts.metrics().conflict_refresh_failures, 1);
    assert_eq!(h.receipts.metrics().refresh_latency_ms_total, 25);
    h.close().await;
}

#[tokio::test(start_paused = true)]
async fn schema_change_before_dispatch_blocks_without_consuming_receipt() {
    let h = harness(default_contract(), 500.0, 1_000.0).await;
    h.read_doc("read-d1", json!({"id": "D1"})).await.unwrap();
    *h.client_error.lock().unwrap() = Some(
        "MCP tool \"docs/doc_update\" has been updated. Fetch the new schema before calling it."
            .to_owned(),
    );

    let error = h
        .confirmed_write(
            "write-schema-changed",
            json!({"id": "D1", "version": 18, "title": "x"}),
        )
        .await
        .expect_err("schema 变化时调用应失败");
    assert!(error.message.contains("has been updated"));
    assert_eq!(h.state.lock().unwrap().writes.len(), 0);
    assert_eq!(h.receipts.metrics().writes_dispatched, 0);
    assert_eq!(h.receipts.metrics().normal_write_blocks, 0);
    assert_eq!(h.receipts.writes_for(SERVER, &json!("D1")), 0);
    let session = h.ctx.inner.session.get_session_id().to_owned();
    let receipt = h
        .receipts
        .receipt_for(&session, SERVER, &json!("D1"))
        .expect("回执仍在");
    assert!(!receipt.stale);

    *h.client_error.lock().unwrap() = None;
    let success = h
        .confirmed_write(
            "write-after-schema-restored",
            json!({"id": "D1", "version": 18, "title": "x"}),
        )
        .await
        .unwrap();
    assert_ne!(success.is_error, Some(true));
    assert_eq!(success.details["writeGuard"]["status"], "written");
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);
    assert_eq!(doc_snapshot(&h.state, "D1").version, 19);
    h.close().await;
}

#[tokio::test(start_paused = true)]
async fn write_timeout_marks_outcome_unknown_and_never_retries_or_refreshes() {
    let h = harness(default_contract(), 50.0, 1_000.0).await;
    h.read_doc("read-d1", json!({"id": "D1"})).await.unwrap();
    h.state.lock().unwrap().write_hang = true;

    let timed_out = h
        .confirmed_write(
            "write-timeout",
            json!({"id": "D1", "version": 18, "title": "x"}),
        )
        .await
        .unwrap();
    assert_eq!(timed_out.is_error, Some(true));
    assert_eq!(timed_out.details["remoteEffect"]["status"], "unknown");
    let guard = &timed_out.details["writeGuard"];
    assert_eq!(guard["status"], "outcome_unknown");
    assert_eq!(guard["retried"], false);
    assert_eq!(guard["receiptStale"], true);
    assert!(output_text(&timed_out).contains("不会自动重发"));
    assert!(output_text(&timed_out).contains("也不会自动重读"));
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);
    assert_eq!(h.state.lock().unwrap().reads.len(), 1);
    assert_eq!(h.receipts.metrics().writes_dispatched, 1);
    assert_eq!(h.receipts.metrics().writes_applied, 0);
    assert_eq!(h.receipts.metrics().refresh_reads, 0);
    assert_eq!(h.receipts.metrics().conflict_blocks, 0);

    h.state.lock().unwrap().write_hang = false;
    let blocked = h
        .confirmed_write(
            "write-after-timeout",
            json!({"id": "D1", "version": 18, "title": "x"}),
        )
        .await
        .unwrap();
    assert_eq!(blocked.is_error, Some(true));
    assert_eq!(blocked.details["writeGuard"]["status"], "refused");
    assert_eq!(
        blocked.details["writeGuard"]["reason"],
        "stale_read_receipt"
    );
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);
    assert_eq!(h.receipts.metrics().refused_stale_receipt, 1);
    h.close().await;
}

#[tokio::test(start_paused = true)]
async fn advisory_mode_reports_last_read_without_injecting_or_blocking() {
    let h = harness(advisory_contract(), 500.0, 1_000.0).await;
    h.read_doc("read-d1", json!({"id": "D1"})).await.unwrap();
    external_update(&h.state, "D1", "Someone else", "someone body");

    let write = h
        .confirmed_write(
            "advisory-write-d1",
            json!({"id": "D1", "title": "My overwrite", "body": "my body"}),
        )
        .await
        .unwrap();
    assert_ne!(write.is_error, Some(true));
    let guard = &write.details["writeGuard"];
    assert_eq!(guard["status"], "not_guarded");
    assert_eq!(guard["lastReadRevision"], 18);
    assert!(guard["lastReadAt"].as_str().is_some());
    let text = output_text(&write);
    assert!(text.contains("advisory 模式没有注入版本条件"));
    assert!(text.contains("不承诺避免覆盖"));
    assert!(text.contains("版本 18"));
    {
        let state = h.state.lock().unwrap();
        assert_eq!(state.writes.len(), 1);
        assert!(state.writes[0].get("version").is_none());
    }
    let d1 = doc_snapshot(&h.state, "D1");
    assert_eq!(d1.version, 20);
    assert_eq!(d1.title, "My overwrite");

    // advisory 下没有读取回执也不拦截，只提示最近没有读取。
    let no_read = h
        .confirmed_write(
            "advisory-write-d2",
            json!({"id": "D2", "title": "D2 overwrite", "body": "d2"}),
        )
        .await
        .unwrap();
    assert_ne!(no_read.is_error, Some(true));
    assert_eq!(no_read.details["writeGuard"]["status"], "not_guarded");
    assert!(output_text(&no_read).contains("最近没有该对象的读取回执"));
    assert!(output_text(&no_read).contains("不承诺避免覆盖"));
    assert_eq!(h.receipts.metrics().refused_missing_receipt, 0);
    assert_eq!(h.receipts.metrics().refused_stale_receipt, 0);
    assert_eq!(h.receipts.metrics().normal_write_blocks, 0);
    assert_eq!(h.receipts.metrics().writes_applied, 2);
    h.close().await;
}

#[tokio::test(start_paused = true)]
async fn header_revision_and_if_match_conflict_are_handled() {
    let h = harness(header_contract(), 500.0, 1_000.0).await;
    h.state.lock().unwrap().header_mode = true;
    let read = h.read_doc("read-d1", json!({"id": "D1"})).await.unwrap();
    assert_eq!(read.details["writeReceipts"][0]["status"], "recorded");
    assert_eq!(read.details["writeReceipts"][0]["revision"], "W/\"r18\"");
    external_update(&h.state, "D1", "Header changed", "header body");

    let conflict = h
        .confirmed_write(
            "write-header-old",
            json!({
                "id": "D1",
                "ifMatch": "W/\"r18\"",
                "title": "Mine",
                "body": "mine"
            }),
        )
        .await
        .unwrap();
    assert_eq!(conflict.is_error, Some(true));
    let guard = &conflict.details["writeGuard"];
    assert_eq!(guard["status"], "conflict");
    assert_eq!(guard["oldRevision"], "W/\"r18\"");
    assert_eq!(guard["newRevision"], "W/\"r19\"");
    assert_eq!(guard["diff"]["contentSame"], false);
    let changed = guard["diff"]["changed"].as_array().expect("changed");
    assert!(changed.iter().any(|entry| entry["path"] == "/title"));
    assert!(
        changed
            .iter()
            .all(|entry| !entry["path"].as_str().unwrap_or("").starts_with("/headers"))
    );
    assert!(output_text(&conflict).contains("If-Match"));
    assert_eq!(h.state.lock().unwrap().writes.len(), 1);

    let success = h
        .confirmed_write(
            "write-header-new",
            json!({
                "id": "D1",
                "ifMatch": "W/\"r18\"",
                "title": "Mine on r19",
                "body": "merged"
            }),
        )
        .await
        .unwrap();
    assert_ne!(success.is_error, Some(true));
    assert_eq!(success.details["writeGuard"]["status"], "written");
    assert_eq!(
        success.details["writeGuard"]["injectedRevision"],
        "W/\"r19\""
    );
    let d1 = doc_snapshot(&h.state, "D1");
    assert_eq!(d1.version, 20);
    assert_eq!(d1.title, "Mine on r19");
    assert_eq!(h.receipts.metrics().conflict_blocks, 1);
    assert_eq!(h.receipts.metrics().writes_applied, 1);
    h.close().await;
}

#[test]
fn write_receipts_clear_resets_receipts_and_metrics() {
    let receipts = WriteReceipts::default();
    let key = ReceiptKey {
        session: "s".to_owned(),
        server: SERVER.to_owned(),
        object: object_key(&json!("D1")),
    };
    receipts.record(
        key,
        ReadReceipt {
            server: SERVER.to_owned(),
            object_id: json!("D1"),
            object_key: object_key(&json!("D1")),
            revision: json!(18),
            read_at_ms: 1,
            tool_call_id: "read-1".to_owned(),
            args_sha256: "args".to_owned(),
            output_sha256: "output".to_owned(),
            snapshot: json!({"id": "D1", "version": 18}),
            mode: WriteMode::Conditional,
            stale: false,
            stale_reason: None,
        },
    );
    receipts.bump(|metrics| metrics.conflict_blocks = 3);
    assert!(receipts.receipt_for("s", SERVER, &json!("D1")).is_some());
    assert_eq!(receipts.metrics().conflict_blocks, 3);
    receipts.clear();
    assert!(receipts.receipt_for("s", SERVER, &json!("D1")).is_none());
    assert_eq!(receipts.metrics(), WriteMetrics::default());
}

#[test]
fn diff_ignores_revision_and_truncates_large_changes() {
    let contract: WriteContract = serde_json::from_value(default_contract()).unwrap();
    let same = build_diff(
        &json!({"id": "D1", "version": 1, "title": "T"}),
        &json!({"id": "D1", "version": 2, "title": "T"}),
        &contract,
    );
    assert!(same.content_same);
    assert!(same.entries.is_empty());
    assert!(!same.truncated);

    let mut old = Map::new();
    let mut new = Map::new();
    old.insert("version".to_owned(), json!(1));
    new.insert("version".to_owned(), json!(2));
    for index in 0..60 {
        old.insert(format!("field{index}"), json!(format!("old{index}")));
        new.insert(
            format!("field{index}"),
            json!(format!("new{index}-{}", "x".repeat(500))),
        );
    }
    let large = build_diff(&Value::Object(old), &Value::Object(new), &contract);
    assert!(!large.content_same);
    assert!(large.truncated);
    assert_eq!(large.entries.len(), MAX_DIFF_ENTRIES);
    assert!(
        large
            .entries
            .iter()
            .all(|entry| entry["path"] != "/version")
    );
    assert!(large.entries.iter().any(|entry| {
        entry["new"]
            .as_str()
            .is_some_and(|value| value.ends_with('…'))
    }));
}

fn valid_contracts() -> Value {
    json!([{
        "readTool": "doc_get",
        "objectIdPath": "id",
        "revision": {"field": "version"},
        "writeTool": "doc_update",
        "writeObjectArgument": "id",
        "writeRevisionArgument": "version",
        "readObjectArgument": "id",
        "mode": "conditional",
        "refreshTimeoutMs": 500,
        "conflict": {
            "errorCodes": ["version_mismatch"],
            "statusCodes": [409],
            "structuredFields": ["conflict"],
            "messageContains": ["version mismatch"]
        }
    }])
}

fn parse_with(
    raw: Value,
    tools: Option<&[McpTool]>,
    disabled: &[&str],
    hidden: &[&str],
) -> (Vec<WriteContract>, Vec<String>) {
    let disabled: Vec<String> = disabled.iter().map(|name| (*name).to_owned()).collect();
    let hidden: Vec<String> = hidden.iter().map(|name| (*name).to_owned()).collect();
    parse_write_contracts(
        SERVER,
        Some(raw),
        true,
        tools,
        &|name| !disabled.iter().any(|item| item == name),
        &|name| {
            if hidden.iter().any(|item| item == name) {
                McpExposure::Hidden
            } else {
                McpExposure::Direct
            }
        },
    )
}

#[test]
fn valid_contract_enables_only_when_tools_and_schema_match() {
    let tools = vec![
        mcp_tool("doc_get", &["id"], true),
        mcp_tool("doc_update", &["id", "version"], false),
    ];
    let (enabled, diagnostics) = parse_with(valid_contracts(), Some(&tools), &[], &[]);
    assert_eq!(enabled.len(), 1);
    assert!(diagnostics.is_empty());
    assert_eq!(enabled[0].read_tool, "doc_get");
    assert_eq!(enabled[0].write_tool, "doc_update");

    // 连接尚未拿到 tools/list 时只报告语法错误，不启用合同。
    let (enabled, diagnostics) = parse_with(valid_contracts(), None, &[], &[]);
    assert!(enabled.is_empty());
    assert!(diagnostics.is_empty());

    let (enabled, diagnostics) = parse_with(json!([{"readTool": 1}]), None, &[], &[]);
    assert!(enabled.is_empty());
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].starts_with(DIAGNOSTIC_PREFIX));
    assert!(diagnostics[0].contains("第 1 条合同格式不正确"));
}

#[test]
fn contracts_with_missing_tools_schema_or_visibility_are_rejected_in_chinese() {
    let base_tools = || {
        vec![
            mcp_tool("doc_get", &["id"], true),
            mcp_tool("doc_update", &["id", "version"], false),
        ]
    };

    let (enabled, diagnostics) = parse_with(
        valid_contracts(),
        Some(&[mcp_tool("doc_update", &["id", "version"], false)]),
        &[],
        &[],
    );
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("读工具 \"doc_get\" 不在该服务器的 tools/list 中"));
    assert!(diagnostics[0].contains("已拒绝启用"));

    let (enabled, diagnostics) = parse_with(
        valid_contracts(),
        Some(&[mcp_tool("doc_get", &["id"], true)]),
        &[],
        &[],
    );
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("写工具 \"doc_update\" 不在该服务器的 tools/list 中"));

    let no_revision_arg = vec![
        mcp_tool("doc_get", &["id"], true),
        mcp_tool("doc_update", &["id"], false),
    ];
    let (enabled, diagnostics) = parse_with(valid_contracts(), Some(&no_revision_arg), &[], &[]);
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("写工具 \"doc_update\" 的输入 schema 没有参数 \"version\""));

    let no_object_arg = vec![
        mcp_tool("doc_get", &["id"], true),
        mcp_tool("doc_update", &["id", "version"], false),
    ];
    let mut contract = valid_contracts();
    contract[0]["readObjectArgument"] = json!("docId");
    let (enabled, diagnostics) = parse_with(contract, Some(&no_object_arg), &[], &[]);
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("读工具 \"doc_get\" 的输入 schema 没有参数 \"docId\""));

    let (enabled, diagnostics) =
        parse_with(valid_contracts(), Some(&base_tools()), &[], &["doc_get"]);
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("读工具 \"doc_get\" 的 exposure 为 hidden"));

    let (enabled, diagnostics) =
        parse_with(valid_contracts(), Some(&base_tools()), &["doc_update"], &[]);
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("写工具 \"doc_update\" 已被 enabledTools/disabledTools 禁用"));

    let (enabled, diagnostics) = parse_write_contracts(
        SERVER,
        Some(valid_contracts()),
        false,
        Some(&base_tools()),
        &|_| true,
        &|_| McpExposure::Direct,
    );
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("只在全局或本机配置条目中生效"));
}

#[test]
fn invalid_contract_entries_and_duplicate_writes_report_diagnostics() {
    let tools = vec![
        mcp_tool("doc_get", &["id"], true),
        mcp_tool("doc_update", &["id", "version"], false),
    ];
    let (enabled, diagnostics) = parse_with(json!({"not": "array"}), Some(&tools), &[], &[]);
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("writeContracts 必须是数组"));

    let mut missing_conflict = valid_contracts();
    missing_conflict[0]
        .as_object_mut()
        .unwrap()
        .remove("conflict");
    let (enabled, diagnostics) = parse_with(missing_conflict, Some(&tools), &[], &[]);
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("第 1 条合同无效"));
    assert!(diagnostics[0].contains("conditional 模式必须填写 conflict 规则"));

    let mut both_revision = valid_contracts();
    both_revision[0]["revision"] = json!({"field": "version", "header": "ETag"});
    let (enabled, diagnostics) = parse_with(both_revision, Some(&tools), &[], &[]);
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("revision.field 与 revision.header 只能填一个"));

    let mut bad_timeout = valid_contracts();
    bad_timeout[0]["refreshTimeoutMs"] = json!(0);
    let (enabled, diagnostics) = parse_with(bad_timeout, Some(&tools), &[], &[]);
    assert!(enabled.is_empty());
    assert!(diagnostics[0].contains("refreshTimeoutMs 必须在 1 到 30000 之间"));

    let mut duplicate = valid_contracts();
    let second = duplicate[0].clone();
    duplicate.as_array_mut().unwrap().push(second);
    let (enabled, diagnostics) = parse_with(duplicate, Some(&tools), &[], &[]);
    assert_eq!(enabled.len(), 1);
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].contains("已有前一条合同生效，本条未启用"));
}
