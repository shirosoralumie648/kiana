//! 验证按路径规则在会话中的加载时机：无关请求不带规则，读匹配文件后注入，
//! 写工具执行前先让模型看到规则，压缩后保留，重载后清空。

#![allow(clippy::arc_with_non_send_sync)]

use crate::common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::*;
use kiana_ai::compat::{ApiProvider, register_api_provider};
use kiana_ai::providers::faux::{FauxResponseStep, faux_tool_call};
use kiana_ai::types::{Context, Message, StopReason, ToolResultMessage, UserContentBlock};
use kiana_ai::utils::transcript::get_current_system_prompt;
use kiana_config::settings::SettingsManager;
use kiana_policy::PermissionMode;
use kiana_resources::loader::instructions::InstructionOrigin;
use kiana_resources::loader::{DefaultResourceLoader, DefaultResourceLoaderOptions};
use kiana_session::agent_session::PromptOptions;
use kiana_session::panel_commands::execute_headless;
use serde_json::json;

fn write(root: &Path, relative: &str, contents: &str) -> PathBuf {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, contents).unwrap();
    path
}

fn slash_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

async fn real_loader(
    cwd: &Path,
    project_trusted: bool,
) -> (Arc<DefaultResourceLoader>, SettingsManager) {
    let agent_dir = cwd.join(".test-agent");
    std::fs::create_dir_all(&agent_dir).unwrap();
    let cwd_string = cwd.to_string_lossy().into_owned();
    let agent_string = agent_dir.to_string_lossy().into_owned();
    let settings = SettingsManager::create_with_options(
        &cwd_string,
        &agent_string,
        kiana_config::settings::SettingsManagerCreateOptions {
            project_trusted: Some(project_trusted),
        },
    );
    let loader = Arc::new(DefaultResourceLoader::new(DefaultResourceLoaderOptions {
        cwd: cwd_string,
        agent_dir: agent_string,
        settings_manager: Some(settings.clone()),
        ..Default::default()
    }));
    loader.reload(None).await.unwrap();
    (loader, settings)
}

fn read(path: &str) -> FauxResponseStep {
    faux_tool_response(
        faux_tool_call(
            "read",
            serde_json::from_value(json!({"path": path})).unwrap(),
        ),
        StopReason::ToolUse,
    )
}

fn write_step(path: &str, content: &str) -> FauxResponseStep {
    faux_tool_response(
        faux_tool_call(
            "write",
            serde_json::from_value(json!({"path": path, "content": content})).unwrap(),
        ),
        StopReason::ToolUse,
    )
}

async fn prompt_requests(
    harness: &Harness,
    prompt: &str,
    steps: Vec<FauxResponseStep>,
) -> Vec<Context> {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let steps = steps
        .into_iter()
        .map(|step| {
            let response = match step {
                FauxResponseStep::Message(message) => message,
                FauxResponseStep::Factory(_) => panic!("fixture expects scripted messages"),
            };
            let captured = Arc::clone(&captured);
            FauxResponseStep::message_factory(move |request| {
                captured.lock().unwrap().push(request.context.0);
                std::future::ready(response.clone())
            })
        })
        .collect();
    harness.set_responses(steps);
    harness
        .session
        .prompt(prompt.to_owned(), PromptOptions::default())
        .await
        .unwrap();
    assert_eq!(harness.get_pending_response_count(), 0);
    std::mem::take(&mut *captured.lock().unwrap())
}

async fn read_requests(harness: &Harness, path: &str) -> Vec<Context> {
    let requests = prompt_requests(
        harness,
        "Read the fixture",
        vec![read(path), faux_text_response("done")],
    )
    .await;
    assert_eq!(requests.len(), 2);
    requests
}

async fn reload(harness: &Harness) {
    harness.session.reload(None).await.unwrap();
    // 会话重载重置进程级 provider 注册表，夹具须重新安装其中的 Faux 实现。
    register_api_provider(
        ApiProvider::from_streams(harness.faux.api(), Arc::new(harness.faux.clone())),
        None,
    );
}

fn rule_overlays(context: &Context) -> Vec<String> {
    user_texts_in_context(context)
        .into_iter()
        .filter(|text| text.starts_with("Rule "))
        .collect()
}

fn tool_result_text(result: &ToolResultMessage) -> String {
    result
        .content
        .iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn conditional_rule_absent_from_unrelated_request_and_loaded_once_after_read() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let rule = write(
            &cwd,
            ".kiana/rules/migrations.md",
            "---\npaths:\n  - \"migrations/**\"\n---\nuse reversible migrations",
        );
        write(&cwd, "migrations/001.sql", "CREATE TABLE users (id INT);");
        let (loader, settings) = real_loader(&cwd, true).await;
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;

        // 问别的问题时请求里没有这条规则。
        let unrelated = prompt_requests(
            &harness,
            "What does this project do?",
            vec![faux_text_response("A project.")],
        )
        .await;
        assert!(rule_overlays(&unrelated[0]).is_empty());
        assert!(harness.session.instruction_snapshot().files.is_empty());

        // 读匹配文件后，下一次请求带上规则；后续请求仍保留但只加载一次。
        let first = read_requests(&harness, "migrations/001.sql").await;
        assert!(rule_overlays(&first[0]).is_empty());
        let expected = format!(
            "Rule {} (matched by migrations/001.sql):\n\n---\npaths:\n  - \"migrations/**\"\n---\nuse reversible migrations",
            slash_path(&rule)
        );
        assert_eq!(rule_overlays(&first[1]), [expected.clone()]);
        let snapshot = harness.session.instruction_snapshot();
        assert_eq!(snapshot.files.len(), 1);
        assert_eq!(snapshot.files[0].origin, InstructionOrigin::Rule);
        assert_eq!(
            snapshot.files[0].rule_trigger.as_deref(),
            Some("migrations/001.sql")
        );

        let second = read_requests(&harness, "migrations/001.sql").await;
        assert_eq!(rule_overlays(&second[0]), [expected.clone()]);
        assert_eq!(rule_overlays(&second[1]), [expected]);
        assert_eq!(harness.session.instruction_snapshot(), snapshot);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn write_rule_loads_before_new_file_is_created_and_blocks_until_model_sees_it() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let rule = write(
            &cwd,
            ".kiana/rules/migrations.md",
            "---\npaths: \"migrations/**\"\n---\nuse reversible migrations",
        );
        let (loader, settings) = real_loader(&cwd, true).await;
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            settings_manager: Some(settings),
            initial_active_tool_names: Some(vec!["write".into()]),
            ..Default::default()
        })
        .await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);

        let requests = prompt_requests(
            &harness,
            "Create the first migration",
            vec![
                write_step("migrations/2026_01_init.sql", "CREATE TABLE t (id INT);"),
                write_step("migrations/2026_01_init.sql", "CREATE TABLE t (id INT);"),
                faux_text_response("done"),
            ],
        )
        .await;
        assert_eq!(requests.len(), 3);
        assert!(rule_overlays(&requests[0]).is_empty());
        let expected = format!(
            "Rule {} (matched by migrations/2026_01_init.sql):\n\n---\npaths: \"migrations/**\"\n---\nuse reversible migrations",
            slash_path(&rule)
        );
        // 重试之前的那次请求里已经能看到规则。
        assert_eq!(rule_overlays(&requests[1]), [expected.clone()]);
        assert_eq!(rule_overlays(&requests[2]), [expected]);

        let write_results: Vec<_> = harness
            .session
            .messages()
            .into_iter()
            .filter_map(|message| match message {
                kiana_agent_core::types::AgentMessage::Standard(Message::ToolResult(result))
                    if result.tool_name == "write" =>
                {
                    Some(result)
                }
                _ => None,
            })
            .collect();
        assert_eq!(write_results.len(), 2);
        assert!(write_results[0].is_error);
        let blocked = tool_result_text(&write_results[0]);
        assert!(
            blocked.contains("Loaded path rules before this tool call:")
                && blocked.contains("migrations.md")
                && blocked.contains("retry this tool call"),
            "{blocked}"
        );
        assert!(!write_results[1].is_error, "{}", tool_result_text(&write_results[1]));
        assert_eq!(
            std::fs::read_to_string(cwd.join("migrations/2026_01_init.sql")).unwrap(),
            "CREATE TABLE t (id INT);"
        );
        let snapshot = harness.session.instruction_snapshot();
        assert_eq!(snapshot.files.len(), 1);
        assert_eq!(
            snapshot.files[0].rule_trigger.as_deref(),
            Some("migrations/2026_01_init.sql")
        );
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn claude_rules_work_and_untrusted_project_skips_project_rules() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let claude_rule = write(
            &cwd,
            ".claude/rules/database.md",
            "---\npaths: \"migrations/**\"\n---\ndatabase conventions",
        );
        write(&cwd, "migrations/001.sql", "SELECT 1;");
        let (loader, settings) = real_loader(&cwd, true).await;
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let requests = read_requests(&harness, "migrations/001.sql").await;
        assert_eq!(
            rule_overlays(&requests[1]),
            [format!(
                "Rule {} (matched by migrations/001.sql):\n\n---\npaths: \"migrations/**\"\n---\ndatabase conventions",
                slash_path(&claude_rule)
            )]
        );
        harness.cleanup();
    })
    .await;

    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        write(
            &cwd,
            ".kiana/rules/project.md",
            "---\npaths: \"*.txt\"\n---\nproject rule",
        );
        write(
            &cwd,
            ".claude/rules/claude.md",
            "---\npaths: \"*.txt\"\n---\nclaude rule",
        );
        let global_rule = write(
            &cwd,
            ".test-agent/rules/global.md",
            "---\npaths: \"*.txt\"\n---\nglobal rule",
        );
        write(&cwd, "notes.txt", "hello");
        let (loader, settings) = real_loader(&cwd, false).await;
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let requests = read_requests(&harness, "notes.txt").await;
        let overlays = rule_overlays(&requests[1]);
        assert_eq!(overlays.len(), 1, "{overlays:?}");
        assert!(overlays[0].starts_with(&format!("Rule {} ", slash_path(&global_rule))));
        assert!(overlays[0].contains("global rule"));
        assert!(!overlays[0].contains("project rule"));
        assert!(!overlays[0].contains("claude rule"));
        let snapshot = harness.session.instruction_snapshot();
        assert_eq!(snapshot.files.len(), 1);
        assert_eq!(snapshot.files[0].origin, InstructionOrigin::UserRule);
        let skipped: Vec<_> = snapshot
            .diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic
                    .message
                    .starts_with("Project rules skipped because the project is not trusted: ")
            })
            .collect();
        assert_eq!(skipped.len(), 2, "{:?}", snapshot.diagnostics);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn eager_rules_join_the_first_request_and_invalid_pattern_reports_line() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let eager = write(
            &cwd,
            ".kiana/rules/eager.md",
            "always follow repository conventions",
        );
        let claude_eager = write(&cwd, ".claude/rules/eager-claude.md", "claude eager rule");
        let bad = write(
            &cwd,
            ".kiana/rules/bad.md",
            "---\npaths:\n  - \"migrations/**\"\n  - \"[\"\n---\nconditional body",
        );
        let (loader, settings) = real_loader(&cwd, true).await;
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let snapshot = harness.session.instruction_snapshot();
        assert_eq!(snapshot.files.len(), 2);
        assert!(
            snapshot
                .files
                .iter()
                .all(|file| file.origin == InstructionOrigin::Rule && file.rule_trigger.is_none())
        );
        assert!(
            snapshot
                .files
                .iter()
                .any(|file| file.path == slash_path(&eager))
        );
        assert!(
            snapshot
                .files
                .iter()
                .any(|file| file.path == slash_path(&claude_eager))
        );
        let diagnostic = snapshot
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.path.as_deref() == Some(slash_path(&bad).as_str()))
            .expect("invalid pattern diagnostic");
        assert!(
            diagnostic.message.starts_with(&format!(
                "Invalid rule path pattern \"[\" in {} at line 4:",
                slash_path(&bad)
            )),
            "{}",
            diagnostic.message
        );

        let requests =
            prompt_requests(&harness, "Say hello", vec![faux_text_response("hello")]).await;
        let system = get_current_system_prompt(&requests[0].messages);
        assert!(system.contains("always follow repository conventions"));
        assert!(system.contains("claude eager rule"));
        assert!(!system.contains("conditional body"));
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn loaded_rule_survives_compaction_and_clears_on_reload() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        write(
            &cwd,
            ".kiana/rules/migrations.md",
            "---\npaths: \"migrations/**\"\n---\nuse reversible migrations",
        );
        write(&cwd, "migrations/001.sql", "CREATE TABLE users (id INT);");
        let (loader, settings) = real_loader(&cwd, true).await;
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let first = read_requests(&harness, "migrations/001.sql").await;
        let expected = rule_overlays(&first[1]);
        assert_eq!(expected.len(), 1);

        harness
            .settings_manager
            .apply_overrides(settings_from_json(json!({
                "compaction": { "keepRecentTokens": 1 }
            })));
        harness.set_responses(vec![faux_text_response("summary")]);
        harness.session.compact(None).await.unwrap();
        let after = prompt_requests(
            &harness,
            "Continue after compaction",
            vec![faux_text_response("ok")],
        )
        .await;
        assert_eq!(rule_overlays(&after[0]), expected);
        assert_eq!(harness.session.instruction_snapshot().files.len(), 1);

        reload(&harness).await;
        assert!(harness.session.instruction_snapshot().files.is_empty());
        let after_reload =
            prompt_requests(&harness, "After reload", vec![faux_text_response("ok")]).await;
        assert!(rule_overlays(&after_reload[0]).is_empty());
        let reread = read_requests(&harness, "migrations/001.sql").await;
        assert_eq!(rule_overlays(&reread[1]), expected);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn context_report_lists_rule_source_trigger_and_size() {
    run(async {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().to_path_buf();
        let content = "---\npaths: \"migrations/**\"\n---\nuse reversible migrations";
        write(&cwd, ".kiana/rules/migrations.md", content);
        write(&cwd, "migrations/001.sql", "CREATE TABLE users (id INT);");
        let (loader, settings) = real_loader(&cwd, true).await;
        let harness = create_harness(HarnessOptions {
            temp_dir: Some(temp),
            resource_loader: Some(loader),
            settings_manager: Some(settings),
            ..Default::default()
        })
        .await;
        let _ = read_requests(&harness, "migrations/001.sql").await;
        let text = execute_headless(&harness.session, "/context")
            .await
            .expect("context panel")
            .expect("summary");
        assert!(text.contains("\nInstruction Files (1)\n"), "{text}");
        let line = text
            .lines()
            .find(|line| line.contains(".kiana/rules/migrations.md"))
            .expect("rule line");
        assert!(line.contains(&format!("{} bytes", content.len())), "{line}");
        assert!(line.contains("tokens"), "{line}");
        assert!(line.contains(" rule"), "{line}");
        assert!(line.contains("(matched by migrations/001.sql)"), "{line}");
        assert!(line.starts_with("  .kiana/rules/migrations.md"), "{line}");
        harness.cleanup();
    })
    .await;
}
