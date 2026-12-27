use crate::common;

use std::fs::{self, File, FileTimes};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use common::{
    Harness, HarnessOptions, create_harness, faux_text_response, faux_tool_response,
    get_message_text, get_tool_result, run, simple_tool_definition,
};
use kiana_agent_core::types::AgentMessage;
use kiana_ai::providers::faux::{FauxResponseStep, faux_assistant_message, faux_tool_call};
use kiana_ai::types::{Message, StopReason};
use kiana_policy::{PermissionMode, PermissionRule, RuleDecision};
use kiana_session::agent_session::{AgentSessionEvent, PromptOptions};
use serde_json::json;

const NOTEBOOK: &[u8] =
    include_bytes!("../../kiana-tools/tests/fixtures/notebook_edit/before_replace.ipynb");
const NO_UI: &str = "No interactive UI is available to approve this action.";
const ASK_REASON: &str = "Writing this file requires approval.";

fn file_state(path: &Path) -> (Vec<u8>, SystemTime) {
    let bytes = fs::read(path).expect("read fixture");
    let mtime = fs::metadata(path).unwrap().modified().unwrap();
    (bytes, mtime)
}

fn denial_text(harness: &Harness, tool: &str) -> String {
    let result = get_tool_result(harness, tool);
    assert!(result.is_error, "expected a failed {tool} call: {result:?}");
    get_message_text(&AgentMessage::Standard(Message::ToolResult(result)))
}

#[tokio::test]
async fn wp16_permission_denied_read_and_notebook_edit_preserve_bytes_and_mtime() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        let text = harness.temp_dir.path().join("private.txt");
        let notebook = harness.temp_dir.path().join("private.ipynb");
        fs::write(&text, b"private contents\n").unwrap();
        fs::write(&notebook, NOTEBOOK).unwrap();
        let fixture_mtime = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
        for path in [&text, &notebook] {
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(fixture_mtime))
                .unwrap();
        }
        let text_before = file_state(&text);
        let notebook_before = file_state(&notebook);

        // Satisfy the editor's prior-read requirement before adding the Deny rules.
        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("read", [("path".into(), json!("private.ipynb"))].into()),
                StopReason::ToolUse,
            ),
            faux_text_response("Notebook loaded"),
        ]);
        harness
            .session
            .prompt("Read the notebook".into(), PromptOptions::default())
            .await
            .unwrap();
        assert!(!get_tool_result(&harness, "read").is_error);

        harness.session.set_permission_rules(vec![
            PermissionRule::path(&text, RuleDecision::Deny),
            PermissionRule::path(&notebook, RuleDecision::Deny),
        ]);
        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("read", [("path".into(), json!("private.txt"))].into()),
                StopReason::ToolUse,
            ),
            faux_tool_response(
                faux_tool_call(
                    "notebook_edit",
                    [
                        ("notebook_path".into(), json!("private.ipynb")),
                        ("cell_id".into(), json!("run")),
                        ("new_source".into(), json!("print('changed')\n")),
                    ]
                    .into(),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("Done"),
        ]);
        harness
            .session
            .prompt(
                "Read the text and edit the notebook".into(),
                PromptOptions::default(),
            )
            .await
            .unwrap();

        assert_eq!(
            denial_text(&harness, "read"),
            "Permission denied by rule for tool 'read' (read)."
        );
        assert_eq!(
            denial_text(&harness, "notebook_edit"),
            "Permission denied by rule for tool 'notebook_edit' (write)."
        );
        assert_eq!(file_state(&text), text_before);
        assert_eq!(file_state(&notebook), notebook_before);
        harness.cleanup();
    })
    .await;
}

#[tokio::test]
async fn wp16_permission_denied_headless_workspace_ask_fails_fast_without_ui() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        assert_eq!(
            harness.session.permission_mode(),
            Some(PermissionMode::Workspace)
        );
        let target = harness.temp_dir.path().join("blocked.txt");
        harness.session.set_permission_rules(vec![
            PermissionRule::path(&target, RuleDecision::Ask).with_reason(ASK_REASON),
        ]);

        let deadline = Duration::from_millis(100);
        let start = Instant::now();
        let error = tokio::time::timeout(
            deadline,
            harness
                .session
                .execute_bash("echo must-not-run > blocked.txt".into(), None, None),
        )
        .await
        .expect("headless approval must return within 100 ms")
        .expect_err("headless approval must reject the command");
        let elapsed = start.elapsed();
        assert!(elapsed < deadline, "headless rejection took {elapsed:?}");

        let diagnostic = error.to_string();
        assert!(diagnostic.ends_with(NO_UI), "{diagnostic}");
        let requested = harness.events_of_type("permission_requested");
        let [
            AgentSessionEvent::PermissionRequested {
                tool_name, reason, ..
            },
        ] = requested.as_slice()
        else {
            panic!("expected one approval request: {requested:?}");
        };
        assert_eq!(tool_name, "bash");
        assert_eq!(reason, ASK_REASON);
        let denied = harness.events_of_type("permission_denied");
        let [
            AgentSessionEvent::PermissionDenied {
                tool_name, reason, ..
            },
        ] = denied.as_slice()
        else {
            panic!("expected one permission denial: {denied:?}");
        };
        assert_eq!(tool_name, "bash");
        assert_eq!(reason, &format!("{ASK_REASON} {NO_UI}"));
        assert!(harness.events_of_type("permission_decided").is_empty());
        assert!(
            !target.exists(),
            "a denied write created {}",
            target.display()
        );
        harness.cleanup();
    })
    .await;
}

/// #420：用 `file_path` 别名调用 `read` 不能绕过针对修复后路径的禁止规则。
#[tokio::test]
async fn wp16_file_path_alias_cannot_bypass_permission_deny_rule() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        let private = harness.temp_dir.path().join("private.txt");
        let public = harness.temp_dir.path().join("public.txt");
        fs::write(&private, b"private contents\n").unwrap();
        fs::write(&public, b"public contents\n").unwrap();
        harness
            .session
            .set_permission_rules(vec![PermissionRule::path(&private, RuleDecision::Deny)]);

        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("read", [("file_path".into(), json!("private.txt"))].into()),
                StopReason::ToolUse,
            ),
            faux_tool_response(
                faux_tool_call("read", [("file_path".into(), json!("public.txt"))].into()),
                StopReason::ToolUse,
            ),
            faux_text_response("Done"),
        ]);
        harness
            .session
            .prompt("Read both files".into(), PromptOptions::default())
            .await
            .unwrap();

        let results: Vec<_> = harness
            .session
            .messages()
            .into_iter()
            .filter_map(|message| match message {
                AgentMessage::Standard(Message::ToolResult(result))
                    if result.tool_name == "read" =>
                {
                    Some(result)
                }
                _ => None,
            })
            .collect();
        assert_eq!(results.len(), 2);
        assert!(results[0].is_error, "deny rule must block the alias call");
        let denied = get_message_text(&AgentMessage::Standard(Message::ToolResult(
            results[0].clone(),
        )));
        assert!(
            denied.starts_with("Permission denied by rule for tool 'read' (read)."),
            "{denied}"
        );
        assert!(
            denied.contains(
                "Note: arguments were repaired automatically (renamed 'file_path' to 'path')."
            ),
            "{denied}"
        );
        assert!(
            !results[1].is_error,
            "non-denied alias should run: {results:?}"
        );
        let allowed = get_message_text(&AgentMessage::Standard(Message::ToolResult(
            results[1].clone(),
        )));
        assert!(allowed.contains("public contents"), "{allowed}");
        assert!(
            allowed.contains(
                "Note: arguments were repaired automatically (renamed 'file_path' to 'path')."
            ),
            "{allowed}"
        );
        harness.cleanup();
    })
    .await;
}

/// #396：无人值守运行时，权限被拒给模型的文字不再出现审批卡尾注，改说明没人能
/// 批准、不要重试，并给出可照抄的 `--allow` 建议（网络命令的规则本身放行不了，
/// 还要说明可用 `--yes`）。
#[tokio::test]
async fn unattended_permission_denial_for_network_bash_explains_and_suggests_flags() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        harness.session.set_unattended(true);

        let error = harness
            .session
            .execute_bash("curl https://example.com".into(), None, None)
            .await
            .expect_err("network command must be denied without an interactive user");
        let diagnostic = error.to_string();
        assert!(
            diagnostic.starts_with("Permission required for this action:\n"),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("Tool: bash\nAction: execute\n"),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("Command: curl https://example.com\n"),
            "{diagnostic}"
        );
        assert!(diagnostic.contains("Network: yes\n"), "{diagnostic}");
        assert!(diagnostic.contains("Working directory: "), "{diagnostic}");
        assert!(
            diagnostic.contains("Reason: command may access the network"),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("This run is non-interactive: no one can approve this action."),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("Do not retry the same command or tool call."),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("list in your final reply what was not done and why"),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("Suggested --allow rule: --allow \"command:curl\""),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("does not allow this action on its own"),
            "{diagnostic}"
        );
        assert!(diagnostic.contains("`--yes`"), "{diagnostic}");
        assert!(
            !diagnostic.contains("Yes allows this action for the rest of this session."),
            "{diagnostic}"
        );

        let denied = harness.events_of_type("permission_denied");
        let [
            AgentSessionEvent::PermissionDenied {
                tool_name, reason, ..
            },
        ] = denied.as_slice()
        else {
            panic!("expected one permission denial: {denied:?}");
        };
        assert_eq!(tool_name, "bash");
        assert!(reason.ends_with(NO_UI), "{reason}");
        assert!(!reason.contains("Yes allows"), "{reason}");
        assert!(harness.events_of_type("permission_decided").is_empty());
        harness.cleanup();
    })
    .await;
}

/// #396：规则自带的 reason 仍保留在 `Reason:` 里；显式 Ask 规则不会被同一条
/// `--allow` 建议放行，文案如实说明并指向 `--yes`。
#[tokio::test]
async fn unattended_permission_denial_keeps_rule_reason_and_explains_rule_is_not_enough() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        harness.session.set_unattended(true);
        harness.session.set_permission_rules(vec![
            PermissionRule::command(vec!["echo".into()], RuleDecision::Ask).with_reason(ASK_REASON),
        ]);

        let error = harness
            .session
            .execute_bash("echo hello".into(), None, None)
            .await
            .expect_err("explicit Ask rule must be denied without an interactive user");
        let diagnostic = error.to_string();
        assert!(
            diagnostic.contains(&format!("Reason: {ASK_REASON}")),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("Suggested --allow rule: --allow \"command:echo\""),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("does not allow this action on its own"),
            "{diagnostic}"
        );
        assert!(diagnostic.contains("`--yes`"), "{diagnostic}");
        assert!(
            !diagnostic.contains("Yes allows this action for the rest of this session."),
            "{diagnostic}"
        );

        let denied = harness.events_of_type("permission_denied");
        let [
            AgentSessionEvent::PermissionDenied {
                tool_name, reason, ..
            },
        ] = denied.as_slice()
        else {
            panic!("expected one permission denial: {denied:?}");
        };
        assert_eq!(tool_name, "bash");
        assert_eq!(reason, &format!("{ASK_REASON} {NO_UI}"));
        harness.cleanup();
    })
    .await;
}

/// #396：单条简单命令（`cat` 工作区外文件）给出的 `--allow "command:cat"` 确实能
/// 放行这条调用，文案用 “To allow it” 而不是“规则本身不够”。
#[tokio::test]
async fn unattended_permission_denial_suggests_command_prefix_that_would_allow_the_call() {
    run(async {
        let outside = tempfile::tempdir().expect("outside dir");
        let file = outside.path().join("outside.txt");
        fs::write(&file, b"outside contents\n").unwrap();
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        harness.session.set_unattended(true);

        let error = harness
            .session
            .execute_bash(format!("cat {}", file.display()), None, None)
            .await
            .expect_err("reading outside the workspace must be denied without an interactive user");
        let diagnostic = error.to_string();
        assert!(
            diagnostic.contains("Reason: command reads or writes paths outside the workspace"),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("To allow it, the user can re-run with: --allow \"command:cat\""),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("Suggested --allow rule"),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("does not allow this action on its own"),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("Yes allows this action for the rest of this session."),
            "{diagnostic}"
        );

        let denied = harness.events_of_type("permission_denied");
        let [AgentSessionEvent::PermissionDenied { reason, .. }] = denied.as_slice() else {
            panic!("expected one permission denial: {denied:?}");
        };
        assert!(reason.ends_with(NO_UI), "{reason}");
        assert!(!reason.contains("Yes allows"), "{reason}");
        harness.cleanup();
    })
    .await;
}

/// #396：非单条简单命令（带重定向）无法用 `command:` 前缀放行，建议退回
/// `tool:bash` 并说明这是宽泛的工具规则；命令确实没有执行。
#[tokio::test]
async fn unattended_permission_denial_for_compound_command_suggests_tool_rule_with_note() {
    run(async {
        let outside = tempfile::tempdir().expect("outside dir");
        let target = outside.path().join("blocked.txt");
        let harness = create_harness(HarnessOptions::default()).await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        harness.session.set_unattended(true);

        let error = harness
            .session
            .execute_bash(format!("echo hi > {}", target.display()), None, None)
            .await
            .expect_err("writing outside the workspace must be denied without an interactive user");
        let diagnostic = error.to_string();
        assert!(
            diagnostic.contains("Reason: command reads or writes paths outside the workspace"),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains("To allow it, the user can re-run with: --allow \"tool:bash\""),
            "{diagnostic}"
        );
        assert!(
            diagnostic.contains(
                "This is not a single simple command, so a `command:` prefix rule cannot allow it; the fallback above is a broad tool rule."
            ),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("Yes allows this action for the rest of this session."),
            "{diagnostic}"
        );
        assert!(
            !target.exists(),
            "a denied write created {}",
            target.display()
        );
        harness.cleanup();
    })
    .await;
}

/// #396：网络工具（`web_fetch`）被拒时按域名给出能直接放行的
/// `--allow "domain:example.com"`。
#[tokio::test]
async fn unattended_permission_denial_suggests_domain_allow_for_web_fetch() {
    run(async {
        let mut web_fetch = simple_tool_definition("web_fetch", "fixture network tool", None);
        web_fetch.parameters = json!({
            "type": "object",
            "properties": { "url": { "type": "string" } }
        });
        let harness = create_harness(HarnessOptions {
            custom_tools: vec![web_fetch],
            ..Default::default()
        })
        .await;
        harness
            .session
            .set_permission_mode(PermissionMode::Workspace);
        harness.session.set_unattended(true);

        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call(
                    "web_fetch",
                    [("url".into(), json!("https://example.com/page"))].into(),
                ),
                StopReason::ToolUse,
            ),
            faux_text_response("Done"),
        ]);
        harness
            .session
            .prompt("Fetch the page".into(), PromptOptions::default())
            .await
            .unwrap();

        let diagnostic = denial_text(&harness, "web_fetch");
        assert!(
            diagnostic
                .contains("Reason: workspace mode asks before network actions (tool 'web_fetch')."),
            "{diagnostic}"
        );
        assert!(
            diagnostic
                .contains("To allow it, the user can re-run with: --allow \"domain:example.com\""),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("Suggested --allow rule"),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("does not allow this action on its own"),
            "{diagnostic}"
        );
        assert!(
            !diagnostic.contains("Yes allows this action for the rest of this session."),
            "{diagnostic}"
        );

        let denied = harness.events_of_type("permission_denied");
        let [AgentSessionEvent::PermissionDenied { reason, .. }] = denied.as_slice() else {
            panic!("expected one permission denial: {denied:?}");
        };
        assert!(reason.ends_with(NO_UI), "{reason}");
        assert!(!reason.contains("Yes allows"), "{reason}");
        harness.cleanup();
    })
    .await;
}

/// #396 / #471：无人值守时工具表与系统提示都不再提供 `AskUserQuestion`，系统提示说明
/// 非交互运行、信息不全时按最合理默认继续并在最终回复末尾列 `我替你决定了什么`；有 UI 时工具仍在。
#[tokio::test]
async fn unattended_hides_ask_user_question_and_adds_non_interactive_prompt_section() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        assert!(!harness.session.is_unattended());
        assert!(
            harness
                .session
                .get_tool_definition("AskUserQuestion")
                .is_some()
        );
        assert!(
            harness
                .session
                .get_all_tools()
                .iter()
                .any(|tool| tool.name == "AskUserQuestion")
        );
        let interactive_prompt = harness.session.system_prompt();
        assert!(
            !interactive_prompt.contains("<unattended_mode>"),
            "{interactive_prompt}"
        );
        assert!(
            !interactive_prompt.contains("This run is non-interactive"),
            "{interactive_prompt}"
        );

        // 能回答问题（有 UI）时，`AskUserQuestion` 可以被激活使用。
        harness
            .session
            .set_active_tools_by_name(vec!["read".into(), "AskUserQuestion".into()]);
        assert!(
            harness
                .session
                .get_active_tool_names()
                .iter()
                .any(|name| name == "AskUserQuestion")
        );

        harness.session.set_unattended(true);
        assert!(harness.session.is_unattended());
        assert!(
            !harness
                .session
                .get_active_tool_names()
                .iter()
                .any(|name| name == "AskUserQuestion")
        );
        assert!(
            harness
                .session
                .get_tool_definition("AskUserQuestion")
                .is_none()
        );
        assert!(
            !harness
                .session
                .get_all_tools()
                .iter()
                .any(|tool| tool.name == "AskUserQuestion")
        );

        let prompt = harness.session.system_prompt();
        assert!(prompt.contains("<unattended_mode>"), "{prompt}");
        assert!(
            prompt.contains(
                "This run is non-interactive: no interactive user is available to answer questions."
            ),
            "{prompt}"
        );
        assert!(
            prompt.contains("The AskUserQuestion tool is not available."),
            "{prompt}"
        );
        assert!(prompt.contains("我替你决定了什么"), "{prompt}");
        assert!(prompt.contains("most reasonable default"), "{prompt}");
        assert!(prompt.contains("dangerous action"), "{prompt}");
        assert!(
            prompt.contains("do not retry the same command or tool call"),
            "{prompt}"
        );
        assert!(prompt.contains("--allow"), "{prompt}");
        assert!(prompt.contains("--yes"), "{prompt}");
        assert!(
            !prompt.contains("Yes allows this action for the rest of this session."),
            "{prompt}"
        );
        harness.cleanup();
    })
    .await;
}

/// #471：无人值守系统提示要求模型在最终回复末尾用 `我替你决定了什么` 列出自作的
/// 决定；模型按提示输出该小节时，回复原样保留。
#[tokio::test]
async fn unattended_prompt_asks_for_decisions_section_and_reply_keeps_it() {
    run(async {
        let harness = create_harness(HarnessOptions::default()).await;
        harness.session.set_unattended(true);
        let captured: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&captured);
        harness.set_responses(vec![FauxResponseStep::message_factory(move |input| {
            let sink = Arc::clone(&sink);
            let context = input.context.as_context().clone();
            async move {
                let prompt =
                    kiana_ai::utils::transcript::get_current_system_prompt(&context.messages);
                *sink.lock().unwrap() = prompt;
                faux_assistant_message(
                    "完成。\n\n我替你决定了什么\n- 用 SQLite：影响：无需安装数据库；不同意可改 config。",
                    Default::default(),
                )
            }
        })]);

        harness
            .session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .unwrap();

        let prompt = captured.lock().unwrap().clone();
        assert!(prompt.contains("我替你决定了什么"), "{prompt}");
        assert!(prompt.contains("most reasonable default"), "{prompt}");
        let texts = common::get_assistant_texts(&harness);
        assert!(
            texts.iter().any(|text| text.contains("我替你决定了什么")),
            "{texts:?}"
        );
        harness.cleanup();
    })
    .await;
}
