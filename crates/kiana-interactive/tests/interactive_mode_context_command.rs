//! Context reports and Context X-Ray through the interactive command.

#![allow(
    clippy::await_holding_lock,
    reason = "Tests share process-wide theme state"
)]

mod common;

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use kiana_agent_core::AgentMessage;
use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_text,
    faux_tool_call,
};
use kiana_ai::types::{
    Message, StopReason, ToolResultMessage, UserContent, UserContentBlock, UserMessage,
};
use kiana_ai::utils::text::get_system_message_text;
use kiana_ai::utils::transcript::get_current_system_prompt;
use kiana_config::settings::TuiMode as SettingsTuiMode;
use kiana_interactive::interactive_mode::{InteractiveMode, InteractiveModeOptions};
use kiana_memory::{
    MemoryConfig, MemoryEntryDraft, MemoryService, MemoryStore, MemoryType, ScopePaths, WriteBatch,
    WriteSource,
};
use kiana_session::agent_session_runtime::AgentSessionRuntime;
use kiana_session_core::session_manager::SessionManager;
use kiana_tui::text::strip_terminal_sequences;
use kiana_tui::tui::TuiMode;

static THEME_LOCK: Mutex<()> = Mutex::new(());

fn mode(runtime: AgentSessionRuntime) -> InteractiveMode {
    InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::new())),
            tui_mode: Some(SettingsTuiMode::Regular),
            ..Default::default()
        },
    )
}

fn inspect_mode(runtime: AgentSessionRuntime, width: usize) -> InteractiveMode {
    InteractiveMode::new(
        runtime,
        InteractiveModeOptions {
            terminal: Some(Box::new(common::TestTerminal::with_size(width, 60))),
            tui_mode: Some(SettingsTuiMode::Regular),
            ..Default::default()
        },
    )
}

fn screen_lines(mode: &mut InteractiveMode) -> Vec<String> {
    mode.test_ui_render_now();
    mode.test_ui_screen_lines()
        .iter()
        .map(|line| strip_terminal_sequences(line))
        .collect()
}

#[tokio::test(flavor = "current_thread")]
async fn context_command_shows_usage_warning() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let mut mode = mode(host.runtime);
        mode.test_set_editor_text("/context foo");
        mode.test_dispatch_submit("/context foo");
        common::yield_tasks(5).await;

        assert_eq!(mode.test_editor_text(), "");
        assert_eq!(mode.test_pending_user_input_count(), 0);
        assert!(mode.chat_render_text().contains("Usage: /context [all]"));
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn context_command_shows_report_in_chat() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let mut mode = mode(host.runtime);
        mode.test_dispatch_submit("/context\tall");
        common::yield_tasks(5).await;

        let text = mode.chat_render_text();
        assert!(text.contains("Context Usage"), "{text}");
        assert!(text.contains("Model: faux/faux-1"), "{text}");
        assert!(text.contains("Segments"), "{text}");
        assert_eq!(mode.test_pending_user_input_count(), 0);
        assert_eq!(host.faux.state().call_count(), 0);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn context_inspect_shows_the_live_cache_ledger_and_provider_prompt_in_both_locales() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        let captured = Arc::new(Mutex::new(Vec::new()));
        host.set_responses(
            (0..2)
                .map(|_| {
                    let captured = Arc::clone(&captured);
                    FauxResponseStep::message_factory(move |input| {
                        let captured = Arc::clone(&captured);
                        async move {
                            let prompt = input
                                .context
                                .as_context()
                                .messages
                                .iter()
                                .find_map(|message| match message {
                                    Message::System(system) => {
                                        Some(get_system_message_text(system))
                                    }
                                    _ => None,
                                })
                                .expect("system prompt sent to faux provider");
                            captured.lock().unwrap().push(prompt);
                            faux_assistant_message("Done.", Default::default())
                        }
                    })
                })
                .collect(),
        );
        let mut mode = inspect_mode(host.runtime, 100);
        mode.init().await;
        let session = mode.session();
        session
            .prompt("First turn".into(), Default::default())
            .await
            .unwrap();
        session
            .set_model(
                host.faux.get_model(Some("faux-2")).unwrap().clone(),
                Default::default(),
            )
            .await
            .unwrap();
        session
            .prompt("Second turn".into(), Default::default())
            .await
            .unwrap();
        let prompt = captured.lock().unwrap().last().unwrap().clone();
        let contract = prompt
            .lines()
            .find(|line| line.starts_with("You are Kiana running"))
            .expect("English agent-mode contract");
        assert!(contract.contains("**Agent Mode (Precision Execution)**"));
        assert!(prompt.contains("<output_language>"));

        for (locale, language_slot, first, latest, raw_title) in [
            (
                "en",
                "4e · Output language",
                "Normal suffix growth · 1 requests",
                "Latest cause · Model or prefix changed",
                "Raw system prompt",
            ),
            (
                "zh-CN",
                "4e · 输出语言",
                "正常新增后缀 · 1 次请求",
                "最近一次原因 · 模型或前缀变更",
                "系统提示词原文",
            ),
        ] {
            mode.test_apply_ui_locale(locale);
            mode.test_dispatch_submit("/context inspect");
            common::yield_tasks(10).await;
            let lines = screen_lines(&mut mode);
            let screen = lines.join("\n");
            for expected in [language_slot, first, latest, raw_title] {
                assert!(
                    screen.contains(expected),
                    "{locale}: missing {expected:?}\n{screen}"
                );
            }
            assert!(
                lines.iter().any(|line| line.trim_end() == contract),
                "{locale}: provider contract missing from raw prompt\n{screen}"
            );
            mode.test_ui_handle_input("\x1b");
            common::yield_tasks(10).await;
            assert_eq!(mode.test_tui_mode(), TuiMode::Regular);
        }
        assert_eq!(host.faux.state().call_count(), 2);
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn context_inspect_drawer_expands_and_collapses_with_enter() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let host = common::runtime_host(common::RuntimeHostOptions::new()).await;
        host.set_responses(vec![
            faux_assistant_message("Done.", Default::default()).into(),
        ]);
        let mut mode = inspect_mode(host.runtime, 120);
        mode.init().await;
        mode.test_apply_ui_locale("en");
        mode.session()
            .prompt("Inspect the prompt".into(), Default::default())
            .await
            .unwrap();
        mode.test_dispatch_submit("/context inspect");
        common::yield_tasks(10).await;
        assert_eq!(mode.test_tui_mode(), TuiMode::Fullscreen);

        for (expanded, action) in [
            (false, "[Enter] Show raw system prompt"),
            (true, "[Enter] Hide raw system prompt"),
            (false, "[Enter] Show raw system prompt"),
        ] {
            let screen = screen_lines(&mut mode).join("\n");
            assert!(screen.contains(action), "{screen}");
            assert_eq!(
                screen.contains("You are Kiana running"),
                expanded,
                "{screen}"
            );
            mode.test_ui_handle_input("\r");
            common::yield_tasks(10).await;
        }
        assert_eq!(host.faux.state().call_count(), 1);
    })
    .await;
}

fn seed_context_memory(workspace: &Path) {
    let paths = ScopePaths::project_at(workspace);
    let store = MemoryStore::open(paths, MemoryConfig::default()).unwrap();
    MemoryService::trusted(store)
        .apply(
            WriteBatch::new().add(MemoryEntryDraft::new(
                "review-note",
                "Review guidance",
                MemoryType::User,
                "Run the review checks.",
            )),
            WriteSource::Tool,
        )
        .unwrap();
}

fn context_session(cwd: &str) -> SessionManager {
    let mut session = SessionManager::in_memory(cwd, None, None).unwrap();
    let read = faux_tool_call(
        "read",
        [("path".into(), "guide.txt".into())].into_iter().collect(),
    );
    let result = ToolResultMessage {
        role: Default::default(),
        tool_call_id: read.id.clone(),
        tool_name: read.name.clone(),
        content: vec![UserContentBlock::Text(faux_text("Original guide."))],
        details: None,
        usage: None,
        nested_calls: None,
        is_error: false,
        timestamp: 2,
        duration_ms: None,
    };
    for message in [
        Message::User(UserMessage {
            role: Default::default(),
            content: UserContent::Text("Read the guide".into()),
            timestamp: 1,
        }),
        Message::Assistant(faux_assistant_message(
            read,
            FauxAssistantMessageOptions {
                stop_reason: Some(StopReason::ToolUse),
                ..Default::default()
            },
        )),
        Message::ToolResult(result),
        Message::Assistant(faux_assistant_message(
            "Read the guide.",
            Default::default(),
        )),
    ] {
        session
            .append_message(AgentMessage::Standard(message))
            .unwrap();
    }
    session
}

fn recorded_request(requests: &Arc<Mutex<Vec<Vec<Message>>>>) -> FauxResponseStep {
    let requests = Arc::clone(requests);
    FauxResponseStep::message_factory(move |input| {
        let requests = Arc::clone(&requests);
        async move {
            let messages = &input.context.as_context().messages;
            // Memory recall makes a separate model call with just its selection prompt.
            if !messages
                .iter()
                .any(|message| matches!(message, Message::ToolResult(result) if result.tool_name == "read"))
            {
                return faux_assistant_message("[]", Default::default());
            }
            requests.lock().unwrap().push(messages.clone());
            faux_assistant_message("Done.", Default::default())
        }
    })
}

fn assert_context_request(messages: &[Message], pinned: bool, memory: bool) {
    let pin = messages.iter().find_map(|message| match message {
        Message::User(user) => match &user.content {
            UserContent::Text(text)
                if text.starts_with("<kiana-pinned-file path=\"guide.txt\">") =>
            {
                Some(text)
            }
            _ => None,
        },
        _ => None,
    });
    assert_eq!(pin.is_some(), pinned);
    if let Some(text) = pin {
        assert!(text.contains("Updated guide for the next request."));
    }
    let prompt = get_current_system_prompt(messages);
    assert_eq!(prompt.contains("topics/review-note.md"), memory, "{prompt}");
}

#[tokio::test(flavor = "current_thread")]
async fn context_drawer_actions_change_the_next_provider_request_and_reset() {
    let _theme = THEME_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    kiana_tui::theme::init_theme(Some("dark"), false);
    common::run_local(async {
        let workspace = tempfile::tempdir().unwrap();
        let file = workspace.path().join("guide.txt");
        fs::write(&file, "Original guide.").unwrap();
        seed_context_memory(workspace.path());
        let cwd = workspace.path().to_str().unwrap();
        let host = common::runtime_host(common::RuntimeHostOptions {
            cwd: Some(cwd.into()),
            session_manager: Some(context_session(cwd)),
            agent_settings: Some(serde_json::json!({
                "memory": {"enabled": true, "autoExtract": false, "scopes": {"user": false}},
            })),
            project_trusted: true,
            ..Default::default()
        })
        .await;
        let requests = Arc::new(Mutex::new(Vec::new()));
        host.set_responses(vec![recorded_request(&requests); 6]);
        let mut mode = inspect_mode(host.runtime, 120);
        mode.init().await;
        mode.test_apply_ui_locale("en");
        let session = mode.session();
        session
            .prompt("Review the guide".into(), Default::default())
            .await
            .unwrap();
        mode.test_dispatch_submit("/context inspect");
        common::yield_tasks(10).await;
        let initial = screen_lines(&mut mode).join("\n");
        assert!(initial.contains("▸ File · guide.txt"), "{initial}");
        assert!(initial.contains("Memory · review-note"), "{initial}");

        for key in ["p", "\x1b[B", "x"] {
            mode.test_ui_handle_input(key);
            common::yield_tasks(10).await;
        }
        let changed = screen_lines(&mut mode).join("\n");
        assert!(mode.test_editor_text().is_empty());
        assert!(changed.contains("Pinned · guide.txt"), "{changed}");
        assert!(changed.contains("▸ Excluded · review-note"), "{changed}");
        fs::write(&file, "Updated guide for the next request.").unwrap();
        session
            .prompt("Check the controls".into(), Default::default())
            .await
            .unwrap();

        mode.test_ui_handle_input("r");
        common::yield_tasks(10).await;
        let reset = screen_lines(&mut mode).join("\n");
        assert!(reset.contains("File · guide.txt"), "{reset}");
        assert!(!reset.contains("Excluded · review-note"), "{reset}");
        session
            .prompt("Check the reset".into(), Default::default())
            .await
            .unwrap();

        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        for (messages, (pinned, memory)) in
            requests
                .iter()
                .zip([(false, true), (true, false), (false, true)])
        {
            assert_context_request(messages, pinned, memory);
        }
    })
    .await;
}
