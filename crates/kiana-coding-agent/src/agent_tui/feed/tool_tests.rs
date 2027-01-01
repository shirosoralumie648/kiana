use super::*;
use kiana_agent_core::AgentMessage;
use kiana_ai::providers::faux::faux_provider;
use kiana_ai::types::{
    AssistantContentBlock, AssistantMessage, AssistantRole, JsonObject, Message, NestedToolCalls,
    StopReason, TextContent, TextKind, ToolCall, ToolCallKind, ToolResultMessage, ToolResultRole,
    UserContentBlock,
};
use kiana_config::auth::storage::AuthStorage;
use kiana_config::models::runtime::{CreateModelRuntimeOptions, ModelRuntime};
use kiana_config::settings::SettingsManager;
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, NoTools, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use std::sync::Arc;
use tokio::task::LocalSet;

fn view(feed: &mut Feed) -> String {
    let lines = feed.viewport(Theme::Plain, 80, 50, &mut 0).lines;
    assert!(lines.iter().all(|l| visible_width(l) <= 80));
    lines.join("\n")
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for ch in chars.by_ref() {
                if ch.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn read(id: usize, status: &str) -> Value {
    json!({"id":id,"type":"dynamicToolCall","tool":"read","status":status,
           "arguments":{"path":format!("{id}.txt")},"contentItems":[{"text": format!("value{id}\nline2")}]})
}

#[test]
fn failed_and_pending_calls_split_out_of_order_successes() {
    let mut feed = Feed::default();
    for id in 0..5 {
        feed.start_tool(&read(id, "inProgress"));
    }
    for id in [4, 0, 1, 3] {
        feed.end_tool(&read(id, "completed"));
    }
    let s = view(&mut feed);
    assert_eq!(s.matches("等 2 个文件").count(), 2, "{s}");
    assert!(s.contains("进行中"));
    feed.end_tool(&read(2, "failed"));
    let s = view(&mut feed);
    assert_eq!(s.matches("等 2 个文件").count(), 2);
    assert!(
        s.contains("value2")
            && s.find("value2") > s.find("读取")
            && s.rfind("读取") > s.find("value2")
    );
    feed.set_tools(ToolDisplay::Grouped);
    assert!(view(&mut feed).contains("等 4 个文件"));
    feed.set_tools(ToolDisplay::Detailed);
    let s = view(&mut feed);
    assert!(s.contains("value0") && s.contains("value4"));
}

#[test]
fn compact_mode_keeps_the_first_patch_lines_and_the_shell_tail() {
    let mut feed = Feed::default();
    for id in 0..5 {
        feed.start_tool(&read(id, "inProgress"));
        feed.end_tool(&read(id, "completed"));
    }
    let change = json!({"id":5,"type":"fileChange","status":"completed",
        "changes":[{"path":"main.py","kind":{"type":"update"},"diff":"-old\n+new\n+2\n+3\n+4\n+5\n+6\n+7\n+8\n+9\n"}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    feed.start_tool(&read(6, "inProgress"));
    feed.end_tool(&read(6, "completed"));
    let shell = json!({"id":7,"type":"commandExecution","status":"inProgress","command":"run","aggregatedOutput":null});
    feed.start_tool(&shell);
    for i in 1..=6 {
        feed.update(
            "item/commandExecution/outputDelta",
            &json!({"itemId":7,"delta":format!("row{i}\n")}),
        );
        assert!(view(&mut feed).contains(&format!("row{i}")));
    }
    feed.end_tool(
        &json!({"id":7,"type":"commandExecution","status":"completed","command":"run",
        "aggregatedOutput":"row1\nrow2\nrow3\nrow4\nrow5\nrow6\n\n\nCommand took 6.0 seconds","exitCode":0,"durationMs":10.25}),
    );
    let s = strip_ansi(&view(&mut feed));
    for part in [
        "等 5 个文件",
        "main.py",
        "+9 −1",
        "- old",
        "+ new",
        "还有 8 行",
        "2 行",
        "退出码 0",
        "不到 1 秒",
        "row4",
        "row6",
    ] {
        assert!(s.contains(part), "{part} missing in {s}");
    }
    assert!(!s.contains("+ 8") && !s.contains("row3"), "{s}");
    assert!(!s.contains("Command took"), "{s}");
    feed.toggle_tool(0, 0);
    let s = view(&mut feed);
    assert_eq!(s.matches(".txt").count(), 9);
    feed.toggle_all();
    let s = strip_ansi(&view(&mut feed));
    assert!(s.contains("row1") && s.contains("+ 8"), "{s}");
}

#[test]
fn thoughts_and_answers_end_a_lookup_run() {
    let mut feed = Feed::default();
    for id in 0..2 {
        feed.start_tool(&read(id, "inProgress"));
        feed.end_tool(&read(id, "completed"));
        feed.rows.push(Entry::Message(String::new(), "结论".into()));
    }
    let s = view(&mut feed);
    assert!(s.find("0.txt") < s.find("结论") && s.find("结论") < s.find("1.txt"));
    assert!(!s.contains("个文件"));
}

#[test]
fn compact_diff_skips_newline_metadata_before_counting_and_keeps_source_lines() {
    let mut feed = Feed::default();
    let patch = "-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n+\\ No newline at end of file\n-\\ No newline at end of file\n+5\n+6\n+7\n+8\n+9\n";
    let change = json!({"id":99,"type":"fileChange","status":"completed",
        "changes":[{"path":"main.py","kind":{"type":"update"},"diff":patch}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    assert!(collapsed.contains("+7 −2"), "{collapsed}");
    assert!(
        collapsed.contains("- old")
            && collapsed.contains("+ new")
            && collapsed.contains("还有 7 行"),
        "{collapsed}"
    );
    assert!(
        !collapsed.contains("+ 8") && !collapsed.contains("\\ No newline at end of file"),
        "{collapsed}"
    );
    feed.toggle_all();
    let expanded = strip_ansi(&view(&mut feed));
    assert_eq!(
        expanded.matches("\\ No newline at end of file").count(),
        2,
        "{expanded}"
    );
    assert!(
        expanded.contains("+ \\ No newline at end of file")
            && expanded.contains("- \\ No newline at end of file")
            && expanded.contains("+ 9"),
        "{expanded}"
    );
}

#[test]
fn added_file_may_contain_the_literal_metadata_text() {
    let mut feed = Feed::default();
    let change = json!({"id":100,"type":"fileChange","status":"completed",
        "changes":[{"path":"new.txt","kind":{"type":"add"},"diff":"\\ No newline at end of file\nnext"}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    assert!(
        collapsed.contains("+ \\ No newline at end of file"),
        "{collapsed}"
    );
    assert!(collapsed.contains("+ next"), "{collapsed}");
    assert!(collapsed.contains("+2 −0"), "{collapsed}");
}

#[test]
fn unified_diff_shows_real_line_numbers_context_and_hides_headers() {
    let mut feed = Feed::default();
    let patch =
        "--- notes.md\n+++ notes.md\n@@ -1,5 +1,5 @@\n one\n two\n-three\n+THREE\n four\n five\n";
    let change = json!({"id":101,"type":"fileChange","status":"completed",
        "changes":[{"path":"notes.md","kind":{"type":"update"},"diff":patch}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    for part in [
        "+1 −1",
        "1 1   one",
        "2 2   two",
        "3   - three",
        " 3 + THREE",
        "4 4   four",
        "5 5   five",
    ] {
        assert!(collapsed.contains(part), "{part} missing in {collapsed}");
    }
    assert!(
        !collapsed.contains("@@")
            && !collapsed.contains("--- notes.md")
            && !collapsed.contains("+++ notes.md"),
        "{collapsed}"
    );
}

#[test]
fn newline_change_at_end_of_file_is_explained_in_chinese() {
    let mut feed = Feed::default();
    let patch =
        "--- notes.md\n+++ notes.md\n@@ -1,1 +1,1 @@\n-last\n+last\n\\ No newline at end of file\n";
    let change = json!({"id":102,"type":"fileChange","status":"completed",
        "changes":[{"path":"notes.md","kind":{"type":"update"},"diff":patch}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    assert!(collapsed.contains("文件末尾换行有变化"), "{collapsed}");
    assert!(
        !collapsed.contains("\\ No newline at end of file"),
        "{collapsed}"
    );
}

#[test]
fn compact_multiblock_diff_keeps_one_removed_and_added_line_per_block() {
    let mut feed = Feed::default();
    let patch = "--- big.txt\n+++ big.txt\n@@ -1,8 +1,8 @@\n a\n b\n-c\n-d\n-e\n+C\n+D\n+E\n f\n g\n@@ -20,8 +20,8 @@\n t\n u\n-v\n-w\n-x\n+V\n+W\n+X\n y\n z\n";
    let change = json!({"id":103,"type":"fileChange","status":"completed",
        "changes":[{"path":"big.txt","kind":{"type":"update"},"diff":patch}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    for part in ["- c", "+ C", "- v", "+ V"] {
        assert!(collapsed.contains(part), "{part} missing in {collapsed}");
    }
    assert_eq!(collapsed.matches("还有 4 行").count(), 2, "{collapsed}");
}

#[test]
fn preview_failure_is_explained_instead_of_showing_a_fragment() {
    let mut feed = Feed::default();
    let change = json!({"id":104,"type":"fileChange","status":"completed",
        "changes":[{"path":"notes.md","kind":{"type":"update"},"diff":null,
            "previewError":"匹配失败：找不到要替换的文字"}]});
    feed.start_tool(&change);
    feed.end_tool(&change);
    let collapsed = strip_ansi(&view(&mut feed));
    assert!(
        collapsed.contains("无法预览 notes.md：匹配失败：找不到要替换的文字"),
        "{collapsed}"
    );
    assert!(!collapsed.contains("- "), "{collapsed}");
    feed.toggle_all();
    let expanded = strip_ansi(&view(&mut feed));
    assert!(
        expanded.contains("无法预览：匹配失败：找不到要替换的文字"),
        "{expanded}"
    );
}

#[test]
fn tool_title_prefixes_nested_script_steps() {
    let step = json!({"type":"dynamicToolCall","tool":"read",
        "arguments":{"path":"a.txt"},"scriptStep":3});
    assert_eq!(
        tool_title(&step, Locale::Chinese),
        "脚本第 3 步 · 读取 a.txt"
    );
    let plain = json!({"type":"dynamicToolCall","tool":"read",
        "arguments":{"path":"a.txt"}});
    assert_eq!(tool_title(&plain, Locale::Chinese), "读取 a.txt");
    assert_eq!(
        tool_title(&step, Locale::English),
        "Script step 3 · Read a.txt"
    );
    assert_eq!(tool_title(&plain, Locale::English), "Read a.txt");
}

async fn history_session(root: &std::path::Path) -> AgentSession {
    let cwd = root.join("ws");
    let agent_dir = root.join("agent");
    std::fs::create_dir_all(&cwd).unwrap();
    std::fs::create_dir_all(&agent_dir).unwrap();
    let cwd_str = cwd.to_string_lossy().into_owned();
    let agent_dir_str = agent_dir.to_string_lossy().into_owned();
    let settings = SettingsManager::in_memory(Default::default());
    #[allow(
        clippy::arc_with_non_send_sync,
        reason = "thread-local resource loader"
    )]
    let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
        cwd: cwd_str.clone(),
        agent_dir: agent_dir_str.clone(),
        settings_manager: Some(settings.clone()),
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
        session_manager: Some(SessionManager::in_memory(&cwd_str, None, None).unwrap()),
        settings_manager: Some(settings),
        no_tools: Some(NoTools::All),
        memory_enabled_override: Some(false),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    session.bind_extensions(Default::default()).await;
    session
}

#[tokio::test(flavor = "current_thread")]
async fn load_replays_nested_script_calls_as_numbered_steps() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = history_session(dir.path()).await;
            let mut arguments = JsonObject::new();
            arguments.insert("code".into(), json!("await read({path:'a.txt'})"));
            let assistant = AssistantMessage {
                role: AssistantRole::Assistant,
                content: vec![AssistantContentBlock::ToolCall(ToolCall {
                    kind_tool_call: ToolCallKind::ToolCall,
                    id: "cm".into(),
                    name: "codemode".into(),
                    arguments,
                    thought_signature: None,
                    namespace: None,
                    arguments_error: None,
                })],
                api: "faux".into(),
                provider: "faux".into(),
                model: "faux".into(),
                stop_reason: StopReason::ToolUse,
                timestamp: 1,
                ..Default::default()
            };
            let result = ToolResultMessage {
                role: ToolResultRole::ToolResult,
                tool_call_id: "cm".into(),
                tool_name: "codemode".into(),
                content: vec![UserContentBlock::Text(TextContent {
                    kind_text: TextKind::Text,
                    text: "done".into(),
                    text_signature: None,
                })],
                details: Some(json!({})),
                usage: None,
                nested_calls: Some(NestedToolCalls {
                    calls: vec![
                        json!({"id":"cm/1","name":"read","status":"ok",
                            "arguments":{"path":"a.txt"},"durationMs":5}),
                        json!({"id":"cm/2","name":"bash","status":"error",
                            "arguments":{"command":"false"},"durationMs":7,"error":"boom"}),
                    ],
                    complete: true,
                }),
                is_error: false,
                timestamp: 2,
                duration_ms: Some(3019.0),
            };
            session.with_session_manager_mut(|m| {
                m.append_message(AgentMessage::Standard(Message::Assistant(assistant)))
                    .unwrap();
                m.append_message(AgentMessage::Standard(Message::ToolResult(result)))
                    .unwrap();
            });
            let mut feed = Feed::load(&session, false);
            feed.set_tools(ToolDisplay::Detailed);
            assert!(feed.tool_items().any(|item| item["durationMs"] == 3019.0));
            for (locale, first, second) in [
                (Locale::Chinese, "脚本第 1 步", "脚本第 2 步"),
                (Locale::English, "Script step 1", "Script step 2"),
            ] {
                feed.set_locale(locale);
                let rendered = view(&mut feed);
                assert!(rendered.contains(first), "{rendered}");
                assert!(rendered.contains(second), "{rendered}");
                assert!(rendered.contains("boom"), "{rendered}");
            }
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn load_hides_prompt_notes_but_shows_matching_user_text() {
    let dir = tempfile::tempdir().unwrap();
    LocalSet::new()
        .run_until(async {
            let session = history_session(dir.path()).await;
            let message = AgentMessage::Standard(Message::User(kiana_ai::types::UserMessage {
                role: kiana_ai::types::UserRole::User,
                content: kiana_ai::types::UserContent::Text("same visible text".into()),
                timestamp: 123,
            }));
            session.with_session_manager_mut(|manager| {
                manager.append_message(message.clone()).unwrap();
                manager
                    .append_custom_message_entry(
                        "kiana.prompt.note.v1",
                        json!("same visible text"),
                        false,
                        Some(json!({"schemaVersion": 1, "message": message})),
                    )
                    .unwrap();
            });
            let rendered = view(&mut Feed::load(&session, false));
            assert_eq!(
                rendered.matches("same visible text").count(),
                1,
                "{rendered}"
            );
        })
        .await;
}

#[test]
fn failed_shell_shows_reported_denial_in_collapsed_view() {
    let mut feed = Feed::default();
    let item = json!({"id":696,"type":"commandExecution","status":"failed",
        "command":"git add file", "exitCode":128,
        "aggregatedOutput":"fatal: Unable to create '.git/index.lock': Read-only file system\nCommand exited with code 128\n命令报告写入失败，当前策略没有可用的重跑许可。展开可查看完整输出。"});
    feed.start_tool(&item);
    feed.end_tool(&item);
    let rendered = strip_ansi(&view(&mut feed));
    assert!(
        rendered.contains("当前策略没有可用的重跑许可"),
        "{rendered}"
    );
}

mod replay;
