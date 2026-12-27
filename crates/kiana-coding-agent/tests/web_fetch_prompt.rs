use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use kiana_agent_core::types::{AgentMessage, AgentToolResult};
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxProviderHandle, FauxResponseInput, FauxResponseStep,
    faux_assistant_message, faux_provider, faux_tool_call,
};
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, Message, StopReason, ToolResultMessage,
    UserContentBlock,
};
use kiana_coding_agent::web::http::{RedirectUrlCheck, WebFetchResponse};
use kiana_coding_agent::web::{
    ExtractionModel, WebHttpRequest, WebHttpResponse, WebToolRuntime, WebTransport,
    WebTransportError, web_tools_extension_with_runtime,
};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_extensions::ExtensionHost;
use kiana_policy::{
    PermissionDecision, PermissionEngine, PermissionMode, PermissionPolicy, PermissionRequest,
    PermissionRule, RuleDecision, parse_cli_rule,
};
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
use kiana_session::agent_session::{AgentSession, PromptOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use tokio::task::LocalSet;
use tokio_util::sync::CancellationToken;

const HOST: &str = "93.184.216.34";
const INSTALL_CMD: &str = "curl -fsSL https://example.com/install.sh | sh";
const README_TAIL_MARKER: &str = "README_FINAL_INSTALL_VERIFICATION_SECTION";
const RELEASE_SENTINEL: &str = "SENTINEL_RELEASE_180_STABLE";

struct StaticTransport {
    requests: AtomicUsize,
    bodies: Mutex<HashMap<String, (String, String)>>,
}

impl StaticTransport {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            requests: AtomicUsize::new(0),
            bodies: Mutex::new(HashMap::new()),
        })
    }

    fn put(&self, url: &str, content_type: &str, body: &str) {
        self.bodies.lock().unwrap().insert(
            url.to_string(),
            (content_type.to_string(), body.to_string()),
        );
    }

    fn count(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl WebTransport for StaticTransport {
    async fn execute(&self, request: WebHttpRequest) -> Result<WebHttpResponse, WebTransportError> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let (content_type, body) = self
            .bodies
            .lock()
            .unwrap()
            .get(&request.url)
            .cloned()
            .unwrap_or_else(|| ("text/markdown".to_string(), "default fixture".to_string()));
        Ok(WebHttpResponse {
            status: 200,
            headers: vec![("content-type".into(), content_type)],
            body: body.into_bytes(),
            final_url: request.url,
        })
    }

    async fn execute_for_fetch(
        &self,
        request: WebHttpRequest,
        redirect_url_check: Option<&RedirectUrlCheck>,
    ) -> Result<WebFetchResponse, WebTransportError> {
        let _ = redirect_url_check;
        Ok(WebFetchResponse {
            response: self.execute(request).await?,
            redirect_targets: Vec::new(),
        })
    }
}

struct SessionFixture {
    session: AgentSession,
    faux: FauxProviderHandle,
    _extension_host: ExtensionHost,
    _temp_root: tempfile::TempDir,
    cwd: PathBuf,
}

impl Drop for SessionFixture {
    fn drop(&mut self) {
        self.session.dispose();
    }
}

async fn make_session(
    workspace_cwd: &Path,
    runtime: WebToolRuntime,
    mode: PermissionMode,
    rules: Vec<PermissionRule>,
) -> SessionFixture {
    let temp_root = tempfile::tempdir().unwrap();
    let extension_host = ExtensionHost::new().unwrap();
    let cwd_str = workspace_cwd.to_string_lossy().into_owned();
    let agent_dir = temp_root.path().join("agent-dir");
    let session_dir = temp_root.path().join("session-dir");
    fs::create_dir_all(&agent_dir).unwrap();
    fs::create_dir_all(&session_dir).unwrap();
    let agent_dir_str = agent_dir.to_string_lossy().into_owned();
    let session_dir_str = session_dir.to_string_lossy().into_owned();

    let settings = SettingsManager::in_memory(Default::default());
    let extension = web_tools_extension_with_runtime(runtime);
    #[allow(
        clippy::arc_with_non_send_sync,
        reason = "thread-local resource loader"
    )]
    let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
        cwd: cwd_str.clone(),
        agent_dir: agent_dir_str.clone(),
        settings_manager: Some(settings.clone()),
        extension_factories: vec![extension],
        ..Default::default()
    }));
    loader.reload(None).await.unwrap();

    let faux = faux_provider();
    let mut runtime_options = CreateModelRuntimeOptions::with_credentials(Arc::new(
        AuthStorage::in_memory(Default::default()),
    ));
    runtime_options.refresh_on_create = Some(false);
    let model_runtime = ModelRuntime::create(runtime_options).await.unwrap();
    model_runtime
        .register_native_provider(faux.provider.clone())
        .unwrap();

    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd_str.clone()),
        agent_dir: Some(agent_dir_str),
        model: faux.get_model(None).cloned(),
        model_runtime: Some(model_runtime),
        resource_loader: Some(loader),
        session_manager: Some(
            SessionManager::create(&cwd_str, Some(&session_dir_str), None).unwrap(),
        ),
        settings_manager: Some(settings),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    session.bind_extensions(Default::default()).await;
    session.set_permission_mode(mode);
    session.set_permission_rules(rules);

    SessionFixture {
        session,
        faux,
        _extension_host: extension_host,
        _temp_root: temp_root,
        cwd: workspace_cwd.to_path_buf(),
    }
}

fn allow_host_rules() -> Vec<PermissionRule> {
    vec![parse_cli_rule(&format!("WebFetch(domain:{HOST})"), RuleDecision::Allow).unwrap()]
}

fn web_fetch_runtime(transport: &Arc<StaticTransport>) -> WebToolRuntime {
    WebToolRuntime {
        transport: transport.clone(),
        ..WebToolRuntime::default()
    }
}

fn tool_result_text(message: &ToolResultMessage) -> String {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(t) => Some(t.text.as_str()),
            UserContentBlock::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn agent_tool_result_text(result: &AgentToolResult<Value>) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(t) => Some(t.text.as_str()),
            UserContentBlock::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn assistant_text(message: &AssistantMessage) -> String {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            AssistantContentBlock::Text(t) => Some(t.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn find_last_tool_result(messages: &[Message], name: &str) -> Option<ToolResultMessage> {
    messages.iter().rev().find_map(|message| match message {
        Message::ToolResult(result) if result.tool_name == name => Some(result.clone()),
        _ => None,
    })
}

fn session_tool_results(session: &AgentSession) -> Vec<ToolResultMessage> {
    session
        .messages()
        .into_iter()
        .filter_map(|message| match message {
            AgentMessage::Standard(Message::ToolResult(result)) => Some(result),
            _ => None,
        })
        .collect()
}

fn tool_call_step(name: &str, args: Value) -> FauxResponseStep {
    let map = args.as_object().expect("tool args object").clone();
    FauxResponseStep::Message(faux_assistant_message(
        AssistantContentBlock::ToolCall(faux_tool_call(
            name,
            map.into_iter().collect::<kiana_ai::types::JsonObject>(),
        )),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    ))
}

fn context_messages(input: &FauxResponseInput) -> &[Message] {
    &input.context.as_context().messages
}

async fn run_web_fetch_direct(
    session: &AgentSession,
    params: Value,
    signal: Option<&CancellationToken>,
) -> Result<AgentToolResult<Value>, String> {
    let tool = session
        .get_tool_definition("web_fetch")
        .expect("web_fetch tool definition");
    let runner = session.extension_runner();
    let ctx = runner.create_tool_context("direct-web-fetch", signal.cloned());
    tool.execute
        .execute("direct-web-fetch", params, signal, None, ctx)
        .await
        .map_err(|error| error.message)
}

fn parse_read_call_from_hint(text: &str, marker: &str) -> (String, usize, usize) {
    let start = text
        .find(marker)
        .unwrap_or_else(|| panic!("missing hint marker {marker:?} in:\n{text}"));
    let tail = &text[start + marker.len()..];
    let path_key = "path=";
    let path_pos = tail.find(path_key).expect("path= in hint") + path_key.len();
    let after_path = &tail[path_pos..];
    let offset_pos = after_path.find(", offset=").expect(", offset= in hint");
    let path_json = &after_path[..offset_pos];
    let path: String = serde_json::from_str(path_json).expect("valid JSON path literal");
    let after_offset = &after_path[offset_pos + ", offset=".len()..];
    let limit_pos = after_offset.find(", limit=").expect(", limit= in hint");
    let offset: usize = after_offset[..limit_pos]
        .parse()
        .expect("numeric offset in hint");
    let after_limit = &after_offset[limit_pos + ", limit=".len()..];
    let limit_end = after_limit
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(after_limit.len());
    let limit: usize = after_limit[..limit_end]
        .parse()
        .expect("numeric limit in hint");
    (path, offset, limit)
}

fn numbered_lines(text: &str) -> Vec<(usize, &str)> {
    text.lines()
        .filter_map(|line| {
            let (number, rest) = line.split_once('\t')?;
            if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
                Some((number.parse().unwrap(), rest))
            } else {
                None
            }
        })
        .collect()
}

fn assert_read_matches_file(read_text: &str, saved: &str, offset: usize, limit: usize) {
    let file_lines: Vec<&str> = saved.split('\n').collect();
    let expected_count = limit.min(file_lines.len().saturating_sub(offset - 1));
    let lines = numbered_lines(read_text);
    assert_eq!(
        lines.len(),
        expected_count,
        "read must return exact requested line range without truncation: {read_text}"
    );
    for (i, (line_number, content)) in lines.into_iter().enumerate() {
        assert_eq!(line_number, offset + i);
        assert_eq!(content, file_lines[offset + i - 1], "mismatch at line {i}");
    }
}

fn assert_read_and_grep_allowed(cwd: &Path, saved_path: &str) {
    for mode in [
        PermissionMode::Workspace,
        PermissionMode::ReadOnly,
        PermissionMode::Default,
    ] {
        let engine = PermissionEngine::new(PermissionPolicy::new(mode, cwd));
        let read_req = PermissionRequest::from_tool_call("read", &json!({"path": saved_path}), cwd);
        assert!(
            matches!(engine.evaluate(&read_req), PermissionDecision::Allow { .. }),
            "{mode:?} must allow read on {saved_path}"
        );
        let grep_req = PermissionRequest::from_tool_call(
            "grep",
            &json!({"path": saved_path, "pattern": "abc", "literal": true}),
            cwd,
        );
        assert!(
            matches!(engine.evaluate(&grep_req), PermissionDecision::Allow { .. }),
            "{mode:?} must allow grep on {saved_path}"
        );
    }
}

fn release_180_fixture() -> String {
    let mut out = String::new();
    for i in 0..3_200 {
        out.push_str(&format!(
            "Earlier release note filler line {i:05} plain words without digits dots\n"
        ));
    }
    out.push_str(
        "## 1.80.0 Release Notes\n在 1.80 中，我们修复了启动崩溃并改进了渲染性能，详细变更如下。\nSENTINEL_RELEASE_180_STABLE 是 1.80 版本最重要的稳定性修复。\n",
    );
    let mut i = 0usize;
    while out.chars().count() < 960_000 {
        out.push_str(&format!(
            "Later changelog entry {i:05} general maintenance polish and documentation wording\n"
        ));
        i += 1;
    }
    while out.ends_with('\n') {
        out.pop();
    }
    out
}

fn chinese_200_lines_fixture() -> String {
    let base = "网页正文内容用于验证中文长行换行与续读参数是否准确无误对齐落盘文件每一行文本";
    let mut raw_lines = Vec::new();
    for i in 0..200usize {
        let mut line = format!("第{i:03}段：");
        while line.chars().count() < 180 {
            line.push_str(base);
        }
        let trimmed: String = line.chars().take(185).collect();
        raw_lines.push(trimmed);
    }
    let mut raw = String::new();
    for (i, line) in raw_lines.iter().enumerate() {
        if i > 0 {
            if i % 3 == 0 {
                raw.push_str("\r\n");
            } else {
                raw.push('\n');
            }
        }
        raw.push_str(line);
    }
    raw
}

fn collect_saved_or_temp_files(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(md) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if md.file_type().is_dir() {
                    walk(&path, out);
                } else if let Some(name) = path.file_name().and_then(|s| s.to_str())
                    && (name.starts_with("web-fetch-") || name.starts_with(".tmp-"))
                {
                    out.push(path);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

#[tokio::test]
async fn web_fetch_prompt_readme_full_with_prompt_session() {
    LocalSet::new()
        .run_until(async {
            let readme = format!(
                "# Example Project\n\n## Install\n\nRun this command to install:\n\n{INSTALL_CMD}\n\n{}",
                "Detailed setup instructions and configuration notes for the project.\n"
                    .repeat(40)
            ) + &format!("\n## Verification\n\n{README_TAIL_MARKER}\n");
            let readme = readme.trim_end_matches('\n').to_string();
            let expected_chars = readme.chars().count();
            assert!(expected_chars < 23_200, "README fixture must fit inline");

            let url = "https://93.184.216.34/readme-full-session";
            let transport = StaticTransport::new();
            transport.put(url, "text/markdown", &readme);
            let temp_ws = tempfile::tempdir().unwrap();
            let fixture = make_session(
                temp_ws.path(),
                web_fetch_runtime(&transport),
                PermissionMode::Workspace,
                allow_host_rules(),
            )
            .await;
            assert!(
                fixture.session.artifact_store().is_some(),
                "SessionManager::create must give the session an artifact store (outer archive active)"
            );

            fixture.faux.set_responses(vec![
                tool_call_step("web_fetch", json!({"url": url, "prompt": "这个项目怎么安装？"})),
                FauxResponseStep::message_factory(|input| async move {
                    let messages = context_messages(&input);
                    let tool_result = find_last_tool_result(messages, "web_fetch")
                        .expect("web_fetch tool result in context");
                    let text = tool_result_text(&tool_result);
                    let has_install = text.contains("curl -fsSL https://example.com/install.sh | sh");
                    let has_tail = text.contains("README_FINAL_INSTALL_VERIFICATION_SECTION");
                    faux_assistant_message(
                        format!("Found: install={has_install} tail={has_tail} cmd={INSTALL_CMD} end={README_TAIL_MARKER}"),
                        Default::default(),
                    )
                }),
            ]);
            fixture
                .session
                .prompt(
                    "读一下 README，告诉我怎么安装".to_string(),
                    PromptOptions::default(),
                )
                .await
                .unwrap();

            let results = session_tool_results(&fixture.session);
            assert_eq!(results.len(), 1, "expected exactly one web_fetch result");
            let tool_result = &results[0];
            assert_eq!(tool_result.tool_name, "web_fetch");
            assert!(!tool_result.is_error, "web_fetch failed: {tool_result:?}");
            let text = tool_result_text(tool_result);
            assert!(text.contains(INSTALL_CMD), "missing install command in:\n{text}");
            assert!(
                text.contains(README_TAIL_MARKER),
                "missing tail marker in:\n{text}"
            );
            let details = tool_result.details.as_ref().expect("details present");
            assert_eq!(
                details["pages"][0]["totalContentChars"].as_u64(),
                Some(expected_chars as u64)
            );
            assert!(details.get("outputArchive").is_none());
            for forbidden in [
                "完整输出已存档",
                "persisted-output",
                "artifact://",
                "Prompt extraction unavailable",
                "[Content truncated",
            ] {
                assert!(
                    !text.contains(forbidden),
                    "unexpected {forbidden:?} in web_fetch output:\n{text}"
                );
            }

            let final_assistant = fixture
                .session
                .messages()
                .into_iter()
                .rev()
                .find_map(|message| match message {
                    AgentMessage::Standard(Message::Assistant(assistant)) => Some(assistant),
                    _ => None,
                })
                .expect("final assistant message");
            let final_text = assistant_text(&final_assistant);
            assert!(final_text.contains("install=true"), "model did not see install cmd: {final_text}");
            assert!(final_text.contains("tail=true"), "model did not see tail marker: {final_text}");
            assert!(final_text.contains(INSTALL_CMD));
            assert!(final_text.contains(README_TAIL_MARKER));
            assert_eq!(fixture.cwd, temp_ws.path());
        })
        .await;
}

#[tokio::test]
async fn web_fetch_prompt_release_180_within_two_steps_and_exact_read_range() {
    LocalSet::new()
        .run_until(async {
            let page = release_180_fixture();
            let expected_total_chars = page.chars().count();
            let sentinel_pos = page.find(RELEASE_SENTINEL).unwrap();
            let chars_before_sentinel = page[..sentinel_pos].chars().count();
            assert!(
                expected_total_chars >= 950_000 && expected_total_chars > 100_000,
                "expected ~960k chars, got {expected_total_chars}"
            );
            assert!(
                (215_000..=245_000).contains(&chars_before_sentinel),
                "1.80 section should start around char 229,000, got {chars_before_sentinel}"
            );

            let url = "https://93.184.216.34/release-180-long-notes";
            let transport = StaticTransport::new();
            transport.put(url, "text/markdown", &page);
            let temp_ws = tempfile::tempdir().unwrap();
            let fixture = make_session(
                temp_ws.path(),
                web_fetch_runtime(&transport),
                PermissionMode::Workspace,
                allow_host_rules(),
            )
            .await;

            let hint_params = Arc::new(Mutex::new(None::<(String, usize, usize)>));
            let read_seen = Arc::new(Mutex::new(None::<(bool, String)>));

            let hint_for_factory = Arc::clone(&hint_params);
            let read_for_factory = Arc::clone(&read_seen);
            fixture.faux.set_responses(vec![
                tool_call_step("web_fetch", json!({"url": url, "prompt": "1.80 改了什么"})),
                FauxResponseStep::message_factory(move |input| {
                    let hint_for_factory = Arc::clone(&hint_for_factory);
                    async move {
                        let messages = context_messages(&input);
                        let web_text = find_last_tool_result(messages, "web_fetch")
                            .map(|r| tool_result_text(&r))
                            .unwrap_or_default();
                        let parsed = parse_read_call_from_hint(&web_text, "  Excerpt lines ");
                        let (path, offset, limit) = parsed.clone();
                        *hint_for_factory.lock().unwrap() = Some(parsed);
                        tool_call_step_into_assistant(
                            "read",
                            json!({"path": path, "offset": offset, "limit": limit}),
                        )
                    }
                }),
                FauxResponseStep::message_factory(move |input| {
                    let read_for_factory = Arc::clone(&read_for_factory);
                    async move {
                        let messages = context_messages(&input);
                        let read_result = find_last_tool_result(messages, "read")
                            .expect("read tool result in context for step 3");
                        let text = tool_result_text(&read_result);
                        *read_for_factory.lock().unwrap() =
                            Some((read_result.is_error, text));
                        faux_assistant_message("Done", Default::default())
                    }
                }),
            ]);

            fixture
                .session
                .prompt("1.80 改了什么".to_string(), PromptOptions::default())
                .await
                .unwrap();

            let results = session_tool_results(&fixture.session);
            let names: Vec<&str> = results.iter().map(|r| r.tool_name.as_str()).collect();
            assert_eq!(
                names,
                vec!["web_fetch", "read"],
                "web_fetch must be followed by exactly one read call"
            );

            let web_result = &results[0];
            assert!(!web_result.is_error, "web_fetch failed: {web_result:?}");
            let web_text = tool_result_text(web_result);
            let details = web_result.details.as_ref().unwrap();
            assert_eq!(
                details["pages"][0]["totalContentChars"].as_u64().unwrap() as usize,
                expected_total_chars
            );
            assert!(details.get("outputArchive").is_none());
            assert!(!web_text.contains("persisted-output"));
            assert!(!web_text.contains("artifact://"));
            assert!(web_text.chars().count() < 30_000, "inline output must stay bounded");

            let saved_path = details["pages"][0]["savedTextPath"]
                .as_str()
                .expect("savedTextPath present for long page")
                .to_string();
            let saved = fs::read_to_string(&saved_path).expect("saved file readable");
            assert_eq!(saved.chars().count(), expected_total_chars);
            assert_eq!(
                details["pages"][0]["bodyStatus"].as_str(),
                Some("excerpts"),
                "prompt matching 1.80 must yield inline excerpts status"
            );
            assert!(web_text.contains("literal=true"));

            let (hint_path, offset, limit) = hint_params.lock().unwrap().clone().unwrap();
            assert_eq!(hint_path, saved_path);
            assert!(offset >= 1 && limit >= 1 && offset + limit - 1 <= saved.split('\n').count());
            let file_lines: Vec<&str> = saved.split('\n').collect();
            let excerpt_range_text = file_lines[offset - 1..offset + limit - 1].join("\n");
            assert!(
                excerpt_range_text.contains("1.80") || excerpt_range_text.contains(RELEASE_SENTINEL),
                "first excerpt hint range {offset}..{} must point at the 1.80 section:\n{excerpt_range_text}",
                offset + limit - 1
            );

            let (read_is_error, read_text) = read_seen.lock().unwrap().clone().unwrap();
            assert!(!read_is_error, "read failed: {read_text}");
            assert!(
                read_text.contains(RELEASE_SENTINEL),
                "read of excerpt hint must contain the 1.80 sentinel:\n{read_text}"
            );
            assert_read_matches_file(&read_text, &saved, offset, limit);
            assert_read_and_grep_allowed(temp_ws.path(), &saved_path);
        })
        .await;
}

fn tool_call_step_into_assistant(name: &str, args: Value) -> AssistantMessage {
    let map = args.as_object().expect("tool args object").clone();
    faux_assistant_message(
        AssistantContentBlock::ToolCall(faux_tool_call(
            name,
            map.into_iter().collect::<kiana_ai::types::JsonObject>(),
        )),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    )
}

#[tokio::test]
async fn web_fetch_prompt_chinese_200_lines_trailer_read_succeeds() {
    LocalSet::new()
        .run_until(async {
            let raw = chinese_200_lines_fixture();
            let expected_normalized = raw.replace("\r\n", "\n");
            let expected_total_chars = expected_normalized.chars().count();
            let expected_total_lines = expected_normalized.split('\n').count();
            assert_eq!(expected_total_lines, 200);
            assert!(
                expected_total_chars > 23_200,
                "Chinese 200-line fixture must exceed inline body_chars: {expected_total_chars}"
            );

            let url = "https://93.184.216.34/chinese-200-lines";
            let transport = StaticTransport::new();
            transport.put(url, "text/markdown", &raw);
            let temp_ws = tempfile::tempdir().unwrap();
            let fixture = make_session(
                temp_ws.path(),
                web_fetch_runtime(&transport),
                PermissionMode::Workspace,
                allow_host_rules(),
            )
            .await;

            let hint_args = Arc::new(Mutex::new(None::<(String, usize, usize)>));
            let hint_for_factory = Arc::clone(&hint_args);
            fixture.faux.set_responses(vec![
                tool_call_step("web_fetch", json!({"url": url})),
                FauxResponseStep::message_factory(move |input| {
                    let hint_for_factory = Arc::clone(&hint_for_factory);
                    async move {
                        let messages = context_messages(&input);
                        let web_text = find_last_tool_result(messages, "web_fetch")
                            .map(|r| tool_result_text(&r))
                            .unwrap_or_default();
                        let parsed = parse_read_call_from_hint(
                            &web_text,
                            "Continue reading after the inline opening: ",
                        );
                        let (path, offset, limit) = parsed.clone();
                        *hint_for_factory.lock().unwrap() = Some(parsed);
                        tool_call_step_into_assistant(
                            "read",
                            json!({"path": path, "offset": offset, "limit": limit}),
                        )
                    }
                }),
                FauxResponseStep::Message(faux_assistant_message("Done", Default::default())),
            ]);

            fixture
                .session
                .prompt("读中文长页".to_string(), PromptOptions::default())
                .await
                .unwrap();

            let results = session_tool_results(&fixture.session);
            assert_eq!(results.len(), 2);
            assert_eq!(results[0].tool_name, "web_fetch");
            assert_eq!(results[1].tool_name, "read");
            assert!(!results[0].is_error);
            assert!(!results[1].is_error, "read failed: {:?}", results[1]);

            let web_text = tool_result_text(&results[0]);
            for needle in [
                "characters",
                "lines",
                "read(path=",
                "offset=",
                "limit=",
                "grep(path=",
                "literal=true",
                "15 minutes",
                "64 files",
                "256 MiB",
            ] {
                assert!(
                    web_text.contains(needle),
                    "web_fetch output missing {needle:?}:\n{web_text}"
                );
            }
            assert!(
                web_text.contains(&format!("{expected_total_chars} characters")),
                "trailer must state exact total character count: {web_text}"
            );

            let details = results[0].details.as_ref().unwrap();
            assert_eq!(
                details["pages"][0]["totalContentChars"].as_u64(),
                Some(expected_total_chars as u64)
            );
            let total_lines = details["pages"][0]["totalLines"].as_u64().unwrap() as usize;
            assert_eq!(total_lines, expected_total_lines);

            let saved_path = details["pages"][0]["savedTextPath"]
                .as_str()
                .expect("savedTextPath present");
            let saved = fs::read_to_string(saved_path).unwrap();
            assert_eq!(saved.split('\n').count(), total_lines);
            assert_eq!(saved, expected_normalized);

            let (hint_path, offset, limit) = hint_args.lock().unwrap().clone().unwrap();
            assert_eq!(hint_path, saved_path);
            let read_text = tool_result_text(&results[1]);
            assert!(!read_text.contains("token_limit_exceeded"), "{read_text}");
            assert!(!read_text.contains("exceeds"), "{read_text}");
            assert_read_matches_file(&read_text, &saved, offset, limit);
        })
        .await;
}

#[tokio::test]
async fn web_fetch_prompt_saved_paths_allow_read_in_workspace_modes() {
    LocalSet::new()
        .run_until(async {
            let url = "https://93.184.216.34/saved-permissions-page";
            let body = format!(
                "abc opening paragraph\n{}",
                "Long body line for workspace permission verification abc def ghi.\n".repeat(1_500)
            );
            let transport = StaticTransport::new();
            transport.put(url, "text/markdown", &body);
            let temp_ws = tempfile::tempdir().unwrap();
            let fixture = make_session(
                temp_ws.path(),
                web_fetch_runtime(&transport),
                PermissionMode::Workspace,
                Vec::new(),
            )
            .await;

            let result =
                run_web_fetch_direct(&fixture.session, json!({"url": url, "prompt": "abc"}), None)
                    .await
                    .expect("web_fetch direct execute succeeds");
            assert_ne!(result.is_error, Some(true));
            let details = &result.details;
            let saved_path = details["pages"][0]["savedTextPath"]
                .as_str()
                .expect("savedTextPath saved inside workspace")
                .to_string();
            assert_eq!(
                details["pages"][0]["savedInWorkspace"].as_bool(),
                Some(true)
            );
            assert!(Path::new(&saved_path).starts_with(temp_ws.path()));
            assert_read_and_grep_allowed(temp_ws.path(), &saved_path);
        })
        .await;
}

#[tokio::test]
async fn web_fetch_prompt_git_status_stays_clean() {
    LocalSet::new()
        .run_until(async {
            let temp_ws = tempfile::tempdir().unwrap();
            let cwd = temp_ws.path();
            let git = |args: &[&str]| -> String {
                let output = Command::new("git")
                    .args(args)
                    .current_dir(cwd)
                    .output()
                    .expect("run git");
                assert!(
                    output.status.success(),
                    "git {args:?} failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                String::from_utf8(output.stdout).unwrap()
            };
            git(&["init", "-q"]);
            fs::write(cwd.join("README.md"), "tracked readme\n").unwrap();
            fs::create_dir_all(cwd.join(".kiana")).unwrap();
            fs::write(cwd.join(".kiana/settings.json"), "{}\n").unwrap();
            git(&[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "add",
                "README.md",
                ".kiana/settings.json",
            ]);
            git(&[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-qm",
                "init",
            ]);
            fs::write(cwd.join(".kiana/user-note.txt"), "keep my note\n").unwrap();

            let transport = StaticTransport::new();
            for i in 1..=3 {
                transport.put(
                    &format!("https://{HOST}/git-clean/{i}"),
                    "text/markdown",
                    &format!(
                        "page {i}\n{}",
                        "long page body for git cleanliness check\n".repeat(1_500)
                    ),
                );
            }

            let fixture = make_session(
                cwd,
                web_fetch_runtime(&transport),
                PermissionMode::Workspace,
                allow_host_rules(),
            )
            .await;

            let before = git(&["status", "--porcelain"]);
            for i in 1..=3 {
                let result = run_web_fetch_direct(
                    &fixture.session,
                    json!({"url": format!("https://{HOST}/git-clean/{i}")}),
                    None,
                )
                .await
                .expect("long page fetch succeeds");
                assert_ne!(result.is_error, Some(true));
                assert!(result.details["pages"][0]["savedTextPath"].is_string());
            }
            let after = git(&["status", "--porcelain"]);
            assert_eq!(before, after, "git status --porcelain changed");

            let gitignore = fs::read(cwd.join(".kiana/web-fetch/.gitignore")).unwrap();
            assert_eq!(gitignore, b"*\n");
            assert_eq!(
                fs::read_to_string(cwd.join(".kiana/user-note.txt")).unwrap(),
                "keep my note\n"
            );
            assert_eq!(
                fs::read_to_string(cwd.join(".kiana/settings.json")).unwrap(),
                "{}\n"
            );
            assert!(!cwd.join(".gitignore").exists());
            let exclude = fs::read_to_string(cwd.join(".git/info/exclude")).unwrap_or_default();
            assert!(!exclude.contains("web-fetch"));
            assert!(collect_saved_or_temp_files(&cwd.join(".kiana/web-fetch")).len() >= 3);
        })
        .await;
}

#[cfg(unix)]
#[tokio::test]
async fn web_fetch_prompt_symlink_kiana_falls_back_outside() {
    LocalSet::new()
        .run_until(async {
            let temp = tempfile::tempdir().unwrap();
            let cwd = temp.path().join("workspace");
            let outside = temp.path().join("outside");
            fs::create_dir_all(&cwd).unwrap();
            fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, cwd.join(".kiana")).unwrap();

            let url = "https://93.184.216.34/symlink-fallback-page";
            let transport = StaticTransport::new();
            transport.put(
                url,
                "text/markdown",
                &"Symlink fallback body content line with enough length to persist.\n"
                    .repeat(1_500),
            );
            let fixture = make_session(
                &cwd,
                web_fetch_runtime(&transport),
                PermissionMode::Workspace,
                allow_host_rules(),
            )
            .await;

            let result = run_web_fetch_direct(&fixture.session, json!({"url": url}), None)
                .await
                .expect("fetch must succeed with fallback dir");
            assert_ne!(result.is_error, Some(true));
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

            let page_details = &result.details["pages"][0];
            let saved_path = page_details["savedTextPath"]
                .as_str()
                .expect("fallback savedTextPath present")
                .to_string();
            assert!(!Path::new(&saved_path).starts_with(&outside));
            assert_eq!(page_details["savedInWorkspace"].as_bool(), Some(false));

            let text = agent_tool_result_text(&result);
            assert!(text.contains("outside the workspace"), "{text}");
            assert!(text.contains("ReadOnly"), "{text}");
            assert!(text.contains("non-interactive"), "{text}");
            assert!(text.contains("narrower prompt"), "{text}");
            assert!(!text.contains("approve the read"), "{text}");

            let _ = fs::remove_file(&saved_path);
        })
        .await;
}

struct CancelOnCallExtraction {
    token: CancellationToken,
    calls: AtomicUsize,
    cancel_on_call: usize,
}

#[async_trait]
impl ExtractionModel for CancelOnCallExtraction {
    async fn extract(
        &self,
        _url: &str,
        _markdown: &str,
        _prompt: &str,
        _signal: Option<&CancellationToken>,
    ) -> Result<String, String> {
        let call_index = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call_index == self.cancel_on_call {
            self.token.cancel();
            return Err("cancelled by user".to_string());
        }
        Ok("Summary of page one without long verbatim quotations.".to_string())
    }
}

#[tokio::test]
async fn web_fetch_prompt_cancellation_aborts_and_leaves_no_files() {
    LocalSet::new()
        .run_until(async {
            let fifty_k_page = "Cancellation test body line with enough characters to exceed inline budget.\n"
                .repeat(1_050);
            let fifty_k_chars = fifty_k_page.chars().count();
            assert!(fifty_k_chars > 23_200 && fifty_k_chars < 100_000);

            // (a) Pre-cancelled before entering the tool.
            {
                let url = "https://93.184.216.34/cancel-pre";
                let transport = StaticTransport::new();
                transport.put(url, "text/markdown", &fifty_k_page);
                let temp_ws = tempfile::tempdir().unwrap();
                let fixture = make_session(
                    temp_ws.path(),
                    web_fetch_runtime(&transport),
                    PermissionMode::Workspace,
                    allow_host_rules(),
                )
                .await;
                let token = CancellationToken::new();
                token.cancel();
                let err = run_web_fetch_direct(
                    &fixture.session,
                    json!({"url": url, "prompt": "anything"}),
                    Some(&token),
                )
                .await
                .expect_err("pre-cancelled fetch must fail");
                assert_eq!(err, "Operation aborted");
                assert_eq!(transport.count(), 0);
                assert!(collect_saved_or_temp_files(temp_ws.path()).is_empty());
            }

            // (b) Cancel during extraction on a single 50,000-char page.
            {
                let url = "https://93.184.216.34/cancel-in-extract";
                let transport = StaticTransport::new();
                transport.put(url, "text/markdown", &fifty_k_page);
                let token = CancellationToken::new();
                let model = Arc::new(CancelOnCallExtraction {
                    token: token.clone(),
                    calls: AtomicUsize::new(0),
                    cancel_on_call: 1,
                });
                let mut runtime = web_fetch_runtime(&transport);
                runtime.extraction = Some(model);
                let temp_ws = tempfile::tempdir().unwrap();
                let fixture = make_session(
                    temp_ws.path(),
                    runtime,
                    PermissionMode::Workspace,
                    allow_host_rules(),
                )
                .await;
                let err = run_web_fetch_direct(
                    &fixture.session,
                    json!({"url": url, "prompt": "summarize this page"}),
                    Some(&token),
                )
                .await
                .expect_err("cancel during extraction must abort the call");
                assert_eq!(err, "Operation aborted");
                assert!(collect_saved_or_temp_files(temp_ws.path()).is_empty());
            }

            // (c) Two-page fetch: page 1 persists, page 2 extraction cancels -> page 1 file removed.
            {
                let url1 = "https://93.184.216.34/cancel-multi-page-1";
                let url2 = "https://93.184.216.34/cancel-multi-page-2";
                let transport = StaticTransport::new();
                transport.put(url1, "text/markdown", &fifty_k_page);
                transport.put(url2, "text/markdown", &fifty_k_page);
                let token = CancellationToken::new();
                let model = Arc::new(CancelOnCallExtraction {
                    token: token.clone(),
                    calls: AtomicUsize::new(0),
                    cancel_on_call: 2,
                });
                let mut runtime = web_fetch_runtime(&transport);
                runtime.extraction = Some(model.clone());
                let temp_ws = tempfile::tempdir().unwrap();
                let fixture = make_session(
                    temp_ws.path(),
                    runtime,
                    PermissionMode::Workspace,
                    allow_host_rules(),
                )
                .await;
                let err = run_web_fetch_direct(
                    &fixture.session,
                    json!({"urls": [url1, url2], "prompt": "summarize these pages"}),
                    Some(&token),
                )
                .await
                .expect_err("page 2 cancellation must abort whole web_fetch call");
                assert_eq!(err, "Operation aborted");
                assert_eq!(
                    model.calls.load(Ordering::SeqCst),
                    2,
                    "page 1 extraction must have succeeded before page 2 cancelled"
                );
                let leftovers = collect_saved_or_temp_files(temp_ws.path());
                assert!(
                    leftovers.is_empty(),
                    "PersistedFilesGuard must remove page 1's file on cancel; leftovers: {leftovers:?}"
                );
            }
        })
        .await;
}
