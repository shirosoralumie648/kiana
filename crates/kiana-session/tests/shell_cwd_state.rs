//! 验证会话公开的 cwd 读取接口跟随内建 bash 工具。

use crate::common;
use crate::session_support::{SdkFixture, empty_loader, sdk_fixture, settings};

use std::fs;
use std::path::Path;

use common::{
    HarnessOptions, create_harness, faux_text_response, faux_tool_response, get_message_text,
    get_tool_result, run, settings_from_json, strip_elapsed_note,
};
use kiana_agent_core::types::{AgentMessage, AgentTool};
use kiana_ai::providers::faux::faux_tool_call;
use kiana_ai::types::{Message, StopReason, UserContentBlock};
use kiana_core::shell::shell_quote;
use kiana_extensions::with_cwd_override;
use kiana_json::stringify;
use kiana_policy::{PermissionMode, PermissionPolicy, PermissionRule, RuleDecision};
use kiana_session::agent_definition::builtin_agent_definitions;
use kiana_session::agent_session::{AgentSession, PromptOptions};
use kiana_session::continuity::tool_result_text;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session::subagent::{
    SubagentParentContext, SubagentRuntime, SubagentRuntimeOptions, ToolPool,
};
use kiana_session_core::session_manager::SessionManager;
use kiana_tools::index::{
    create_apply_patch_tool, create_bash_tool, create_find_tool, create_ls_tool, create_read_tool,
};
use serde_json::json;

async fn run_bash(bash: &AgentTool, tool_call_id: &str, command: &str) -> String {
    let result = bash
        .execute
        .execute(tool_call_id, json!({"command": command}), None, None)
        .await
        .expect("run bash");
    assert_eq!(result.is_error, None, "{result:?}");
    let [UserContentBlock::Text(output)] = result.content.as_slice() else {
        panic!("Expected bash output, got {:?}", result.content);
    };
    strip_elapsed_note(&output.text)
        .trim_end_matches('\n')
        .to_string()
}

async fn run_tool_text(
    tool: &AgentTool,
    tool_call_id: &str,
    args: serde_json::Value,
) -> (bool, String) {
    let result = tool
        .execute
        .execute(tool_call_id, args, None, None)
        .await
        .expect("run tool");
    let [UserContentBlock::Text(output)] = result.content.as_slice() else {
        panic!("Expected text output, got {:?}", result.content);
    };
    (result.is_error == Some(true), output.text.clone())
}

fn session_tool(session: &AgentSession, name: &str) -> AgentTool {
    session
        .state()
        .tools
        .into_iter()
        .find(|tool| tool.name == name)
        .unwrap_or_else(|| panic!("missing tool {name}"))
}

/// 去掉 bash 在目录变化时追加的提示，只留下命令自身的输出。
fn strip_cwd_notice(output: &str) -> &str {
    output
        .split_once("\nShell cwd is now ")
        .map_or(output, |(before, _)| before.trim_end_matches('\n'))
}

#[tokio::test(flavor = "current_thread")]
async fn session_cwd_follows_shell() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "shell": {"persistCwd": true, "snapshot": {"enabled": false}}
            }))),
            initial_active_tool_names: Some(vec!["bash".into()]),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::BypassPermissions);
        let project = harness.temp_dir.path();
        assert_eq!(session.session_cwd(), project.to_string_lossy());

        let bash = session
            .state()
            .tools
            .into_iter()
            .find(|tool| tool.name == "bash")
            .expect("bash tool");
        let changed = run_bash(&bash, "change-cwd", "mkdir -p sub && cd sub && pwd").await;
        let expected = project.join("sub").canonicalize().expect("sub");
        let expected = expected.to_string_lossy();
        assert_eq!(strip_cwd_notice(&changed), expected.as_ref());
        assert!(
            changed.contains(&format!("Shell cwd is now {expected}")),
            "{changed}"
        );
        assert_eq!(session.session_cwd(), expected);
        assert_eq!(run_bash(&bash, "read-cwd", "pwd").await, expected);

        // 共用工作区的子代理覆盖目录可以与工具定义的目录相同。
        let scoped = with_cwd_override(
            project.to_path_buf(),
            run_bash(
                &bash,
                "scoped-cwd",
                "pwd -P && mkdir -p scoped && cd scoped",
            ),
        )
        .await;
        let project_physical = project.canonicalize().expect("project cwd");
        assert_eq!(scoped, project_physical.to_string_lossy());
        assert!(project.join("scoped").is_dir());
        assert_eq!(session.session_cwd(), expected);

        let command = "printf x > blocked.txt";
        let blocked = project.join("sub/blocked.txt");
        let reason = "blocked in persisted cwd";
        session.set_permission_rules(vec![
            PermissionRule::path(&blocked, RuleDecision::Deny).with_reason(reason),
        ]);
        let refusal = session
            .bash_permission_refusal(command)
            .await
            .expect("permission check must use persisted cwd");
        assert!(refusal.contains(reason), "{refusal}");
        let error = session
            .execute_bash(command.to_string(), None, None)
            .await
            .expect_err("SDK must reject write in persisted cwd");
        assert!(error.to_string().contains(reason), "{error}");

        harness.set_responses(vec![
            faux_tool_response(
                faux_tool_call("bash", [("command".to_string(), json!(command))].into()),
                StopReason::ToolUse,
            ),
            faux_text_response("done"),
        ]);
        session
            .prompt("run bash".to_string(), PromptOptions::default())
            .await
            .expect("prompt");
        let result = get_tool_result(&harness, "bash");
        assert!(result.is_error);
        let text = get_message_text(&AgentMessage::Standard(Message::ToolResult(result)));
        assert!(text.contains(reason), "{text}");
        assert!(!blocked.exists());
        assert!(!project.join("blocked.txt").exists());
        session.dispose();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn builtin_tools_keep_project_root_after_shell_cwd_change() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "shell": {"persistCwd": true, "snapshot": {"enabled": false}}
            }))),
            initial_active_tool_names: Some(vec!["bash".into(), "read".into(), "ls".into()]),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::BypassPermissions);
        let project = harness.temp_dir.path();
        fs::write(project.join("root-only.txt"), "root only").expect("write root fixture");
        let sub = project.join("sub");
        fs::create_dir(&sub).expect("create subdirectory");
        fs::write(sub.join("f.txt"), "inside sub").expect("write subdirectory fixture");

        let bash = session_tool(session, "bash");
        let read = session_tool(session, "read");
        let ls = session_tool(session, "ls");

        let changed = run_bash(&bash, "change-cwd", "mkdir -p sub && cd sub && pwd").await;
        let expected = sub.canonicalize().expect("sub");
        assert!(
            changed.contains(&format!("Shell cwd is now {}", expected.to_string_lossy())),
            "{changed}"
        );
        assert_eq!(session.session_cwd(), expected.to_string_lossy());

        let error = read
            .execute
            .execute("read-relative", json!({"path": "f.txt"}), None, None)
            .await
            .expect_err("root-relative read must not find the subdirectory file");
        assert!(error.message.contains("ENOENT"), "{error:?}");
        assert!(
            error
                .message
                .contains(&project.join("f.txt").to_string_lossy().to_string()),
            "{error:?}"
        );

        let (is_error, text) = run_tool_text(
            &read,
            "read-root-relative",
            json!({"path": "root-only.txt"}),
        )
        .await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root only"), "{text}");

        let (is_error, text) = run_tool_text(&ls, "ls-root", json!({})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root-only.txt"), "{text}");
        assert!(text.contains("sub/"), "{text}");
        assert!(!text.contains("f.txt"), "{text}");
        assert_eq!(session.session_cwd(), expected.to_string_lossy());
        session.dispose();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn builtin_tools_reset_outside_shell_cwd_before_returning() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "shell": {"persistCwd": true, "snapshot": {"enabled": false}}
            }))),
            initial_active_tool_names: Some(vec!["bash".into(), "read".into(), "ls".into()]),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::BypassPermissions);
        let project = harness.temp_dir.path();
        fs::write(project.join("root-only.txt"), "root only").expect("write root fixture");
        let outside = tempfile::tempdir().expect("create directory outside project");
        fs::write(outside.path().join("marker-outside.txt"), "outside")
            .expect("write outside fixture");

        let tools = session.state().tools;
        let bash = tools
            .iter()
            .find(|tool| tool.name == "bash")
            .expect("bash tool");
        let read = tools
            .iter()
            .find(|tool| tool.name == "read")
            .expect("read tool");
        let ls = tools
            .iter()
            .find(|tool| tool.name == "ls")
            .expect("ls tool");

        run_bash(bash, "enter-sub", "mkdir -p sub && cd sub && pwd").await;
        let command = format!(
            "cd {} && false",
            shell_quote(&outside.path().to_string_lossy())
        );
        let (is_error, text) =
            run_tool_text(bash, "leave-roots", json!({"command": command})).await;
        assert!(is_error, "{text}");
        assert!(
            text.contains(&format!("Shell cwd was reset to {}", project.display())),
            "{text}"
        );
        assert_eq!(session.session_cwd(), project.to_string_lossy());

        let (is_error, text) =
            run_tool_text(read, "read-fallback", json!({"path": "root-only.txt"})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root only"), "{text}");

        let (is_error, text) = run_tool_text(ls, "ls-fallback", json!({})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root-only.txt"), "{text}");
        assert!(!text.contains("marker-outside.txt"), "{text}");

        let (is_error, text) =
            run_tool_text(bash, "pwd-after-outside", json!({"command": "pwd"})).await;
        assert!(!is_error, "{text}");
        let project_physical = project.canonicalize().expect("project cwd");
        assert_eq!(
            strip_elapsed_note(&text).trim_end(),
            project_physical.to_string_lossy()
        );
        assert_eq!(session.session_cwd(), project.to_string_lossy());
        session.dispose();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn file_tools_keep_project_root_after_shell_cd_web() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "shell": {"persistCwd": true, "snapshot": {"enabled": false}},
                "tools": {"applyPatch": {"models": ["*"]}}
            }))),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::BypassPermissions);
        let project = harness.temp_dir.path();
        let web = project.join("web");
        fs::create_dir_all(web.join("src")).expect("create web/src");
        fs::create_dir_all(project.join("src")).expect("create project src");
        fs::write(project.join("src/app.py"), "needle = 1\n").expect("write root app");
        fs::write(web.join("src/app.py"), "other = 2\n").expect("write web app");
        fs::write(web.join("index.html"), "<html></html>\n").expect("write web index");
        fs::write(project.join("root-only.py"), "root only\n").expect("write root file");

        let bash = session_tool(session, "bash");
        let read = session_tool(session, "read");
        let write = session_tool(session, "write");
        let patch = session_tool(session, "apply_patch");
        let grep = session_tool(session, "grep");
        let find = session_tool(session, "find");
        let ls = session_tool(session, "ls");

        let changed = run_bash(&bash, "cd-web", "cd web && ls").await;
        let web_physical = web.canonicalize().expect("web");
        let web_expected = web_physical.to_string_lossy();
        assert!(changed.contains("index.html"), "{changed}");
        assert!(changed.contains("src"), "{changed}");
        assert!(
            changed.contains(&format!("Shell cwd is now {web_expected}")),
            "{changed}"
        );
        assert_eq!(session.session_cwd(), web_expected);

        let (is_error, text) =
            run_tool_text(&read, "read-root-app", json!({"path": "src/app.py"})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("needle = 1"), "{text}");
        assert!(!text.contains("other = 2"), "{text}");

        let (is_error, text) =
            run_tool_text(&grep, "grep-root-needle", json!({"pattern": "needle"})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("src/app.py"), "{text}");
        assert!(!text.contains("web/src/app.py"), "{text}");

        let (is_error, text) = run_tool_text(
            &write,
            "write-root-new",
            json!({"path": "src/new.py", "content": "value = 42\n"}),
        )
        .await;
        assert!(!is_error, "{text}");
        assert!(text.contains("Successfully wrote to src/new.py"), "{text}");
        assert_eq!(
            fs::read_to_string(project.join("src/new.py")).expect("root new file"),
            "value = 42\n"
        );
        assert!(!web.join("src/new.py").exists());

        let patch_text = "*** Begin Patch\n*** Update File: src/app.py\n@@\n-needle = 1\n+needle = 2\n*** End Patch";
        let (is_error, text) =
            run_tool_text(&patch, "patch-root-app", json!({"patch": patch_text})).await;
        assert!(!is_error, "{text}");
        assert_eq!(
            fs::read_to_string(project.join("src/app.py")).expect("patched root app"),
            "needle = 2\n"
        );
        assert_eq!(
            fs::read_to_string(web.join("src/app.py")).expect("web app untouched"),
            "other = 2\n"
        );

        let (is_error, text) =
            run_tool_text(&find, "find-root-file", json!({"pattern": "root-only.py"})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root-only.py"), "{text}");

        let (is_error, text) = run_tool_text(&ls, "ls-root", json!({})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root-only.py"), "{text}");
        assert!(text.contains("src/"), "{text}");
        assert!(!text.contains("index.html"), "{text}");

        let (is_error, text) = run_tool_text(
            &bash,
            "workdir-src",
            json!({"command": "pwd", "workdir": "src"}),
        )
        .await;
        assert!(!is_error, "{text}");
        let src_expected = project.join("src").canonicalize().expect("src");
        assert_eq!(
            strip_elapsed_note(&text).trim(),
            src_expected.to_string_lossy()
        );
        assert!(!text.contains("Shell cwd is now"), "{text}");
        assert_eq!(session.session_cwd(), web_expected);

        let (is_error, text) =
            run_tool_text(&bash, "pwd-still-web", json!({"command": "pwd"})).await;
        assert!(!is_error, "{text}");
        assert_eq!(strip_elapsed_note(&text).trim(), web_expected.as_ref());
        session.dispose();
    })
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn subagent_file_and_shell_tools_use_parent_project_root() {
    run(async {
        let temp = tempfile::tempdir().expect("temp dir");
        let project = temp.path().join("project");
        fs::create_dir_all(project.join("sub")).expect("create sub");
        fs::write(project.join("root.txt"), "root content\n").expect("write root");
        fs::write(project.join("root-only.py"), "root only\n").expect("write root find");
        fs::write(project.join("sub/f.txt"), "inside sub\n").expect("write sub file");
        let cwd = project.canonicalize().expect("canonical project");
        let cwd_str = cwd.to_string_lossy().into_owned();
        let pool = ToolPool::new([
            create_read_tool(cwd_str.clone(), None),
            create_ls_tool(cwd_str.clone(), None),
            create_bash_tool(cwd_str.clone(), None),
            create_find_tool(cwd_str.clone(), None),
            create_apply_patch_tool(cwd_str, None),
        ]);
        let definition = builtin_agent_definitions()
            .into_iter()
            .find(|definition| definition.name == "general-purpose")
            .expect("general-purpose definition");
        let parent = SubagentParentContext::new("parent-session", cwd.as_path(), pool)
            .with_permission_policy(PermissionPolicy::new(
                PermissionMode::BypassPermissions,
                cwd.as_path(),
            ));
        let runtime = SubagentRuntime::prepare(
            definition,
            parent,
            SubagentRuntimeOptions::default(),
        )
        .expect("prepare subagent");
        let sub = cwd.join("sub");

        let bash = runtime
            .dispatch_tool("cd-sub", "bash", json!({"command": "cd sub && pwd"}))
            .await
            .expect("bash cd");
        let bash_text = tool_result_text(&bash.content);
        assert_eq!(
            strip_elapsed_note(&bash_text).trim(),
            sub.to_string_lossy()
        );
        assert!(!bash_text.contains("Shell cwd is now"), "{bash_text}");

        let read = runtime
            .dispatch_tool("read-root", "read", json!({"path": "root.txt"}))
            .await
            .expect("read");
        let read_text = tool_result_text(&read.content);
        assert!(read_text.contains("root content"), "{read_text}");
        assert!(!read_text.contains("inside sub"), "{read_text}");

        let ls = runtime
            .dispatch_tool("ls-root", "ls", json!({}))
            .await
            .expect("ls");
        let ls_text = tool_result_text(&ls.content);
        assert!(ls_text.contains("root.txt"), "{ls_text}");
        assert!(!ls_text.contains("f.txt"), "{ls_text}");

        let find = runtime
            .dispatch_tool("find-root", "find", json!({"pattern": "root-only.py"}))
            .await
            .expect("find");
        let find_text = tool_result_text(&find.content);
        assert!(find_text.contains("root-only.py"), "{find_text}");

        let patch_text =
            "*** Begin Patch\n*** Update File: root.txt\n@@\n-root content\n+root updated\n*** End Patch";
        let patch = runtime
            .dispatch_tool("patch-root", "apply_patch", json!({"patch": patch_text}))
            .await
            .expect("apply_patch");
        let patch_text = tool_result_text(&patch.content);
        assert!(!patch_text.contains("Permission denied"), "{patch_text}");
        assert_eq!(
            fs::read_to_string(project.join("root.txt")).expect("updated root"),
            "root updated\n"
        );

        let workdir = runtime
            .dispatch_tool(
                "workdir-sub",
                "bash",
                json!({"command": "pwd", "workdir": "sub"}),
            )
            .await
            .expect("bash workdir");
        let workdir_text = tool_result_text(&workdir.content);
        assert_eq!(
            strip_elapsed_note(&workdir_text).trim(),
            sub.to_string_lossy()
        );
        assert!(!workdir_text.contains("Shell cwd is now"), "{workdir_text}");

        let pwd = runtime
            .dispatch_tool("pwd-root", "bash", json!({"command": "pwd"}))
            .await
            .expect("bash pwd");
        let pwd_text = tool_result_text(&pwd.content);
        assert_eq!(
            strip_elapsed_note(&pwd_text).trim(),
            cwd.to_string_lossy()
        );
    })
    .await;
}

async fn open_recorded_session(fixture: &SdkFixture, path: &Path, sessions: &Path) -> AgentSession {
    let manager = SessionManager::open(
        &path.to_string_lossy(),
        Some(&sessions.to_string_lossy()),
        None,
    )
    .expect("open recorded session");
    let loader = empty_loader(&fixture.cwd, &fixture.agent_dir, &fixture.settings_manager).await;
    create_agent_session(CreateAgentSessionOptions {
        agent_dir: Some(fixture.agent_dir.clone()),
        model: fixture.model(Some("faux-1")),
        model_runtime: Some(fixture.model_runtime.clone()),
        settings_manager: Some(fixture.settings_manager.clone()),
        session_manager: Some(manager),
        resource_loader: Some(loader),
        ..Default::default()
    })
    .await
    .expect("create session with recorded cwd")
    .session
}

#[tokio::test]
async fn resumed_session_keeps_file_tools_at_project_root() {
    run(async {
        let fixture = sdk_fixture(Some(settings(json!({
            "permissions": {"mode": "bypass"},
            "shell": {"persistCwd": true, "snapshot": {"enabled": false}, "login": false},
        }))))
        .await;
        let sessions = fixture.temp_dir.path().join("sessions");
        fs::create_dir(&sessions).expect("sessions directory");
        let project = Path::new(&fixture.cwd);
        fs::create_dir(project.join("sub")).expect("subdirectory");
        fs::write(project.join("root-only.txt"), "root only\n").expect("root file");
        fs::write(project.join("sub/f.txt"), "inside sub\n").expect("sub file");
        let session_path = sessions.join("recorded.jsonl");
        let header = stringify(&json!({
            "type": "session",
            "id": "recorded-session",
            "cwd": fixture.cwd,
        }));
        fs::write(&session_path, format!("{header}\n")).expect("write session");

        let session = open_recorded_session(&fixture, &session_path, &sessions).await;
        let bash = session_tool(&session, "bash");
        let read = session_tool(&session, "read");
        let ls = session_tool(&session, "ls");
        let changed = run_bash(&bash, "change-cwd", "cd sub && pwd").await;
        let sub_cwd = project.join("sub").canonicalize().expect("canonical sub");
        assert!(
            changed.contains(&format!("Shell cwd is now {}", sub_cwd.to_string_lossy())),
            "{changed}"
        );
        assert_eq!(
            fs::canonicalize(session.session_cwd()).expect("session cwd"),
            sub_cwd
        );
        let (is_error, text) =
            run_tool_text(&read, "read-root", json!({"path": "root-only.txt"})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root only"), "{text}");
        let (is_error, text) = run_tool_text(&ls, "ls-root", json!({})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root-only.txt"), "{text}");
        assert!(!text.contains("f.txt"), "{text}");

        let session_file = session.session_file().expect("session file");
        session.dispose();

        let resumed = open_recorded_session(&fixture, Path::new(&session_file), &sessions).await;
        assert_eq!(resumed.session_cwd(), fixture.cwd);
        let read = session_tool(&resumed, "read");
        let ls = session_tool(&resumed, "ls");
        let bash = session_tool(&resumed, "bash");
        let (is_error, text) =
            run_tool_text(&read, "resumed-read", json!({"path": "root-only.txt"})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root only"), "{text}");
        let (is_error, text) = run_tool_text(&ls, "resumed-ls", json!({})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root-only.txt"), "{text}");
        assert!(!text.contains("f.txt"), "{text}");
        let pwd = run_bash(&bash, "resumed-pwd", "pwd").await;
        let project_physical = project.canonicalize().expect("canonical project");
        assert_eq!(
            strip_elapsed_note(&pwd).trim(),
            project_physical.to_string_lossy()
        );
        resumed.dispose();
        fixture.cleanup();
    })
    .await;
}

#[tokio::test]
async fn file_tools_keep_project_root_after_compaction() {
    run(async {
        let harness = create_harness(HarnessOptions {
            settings: Some(settings_from_json(json!({
                "shell": {"persistCwd": true, "snapshot": {"enabled": false}},
                "compaction": {"keepRecentTokens": 1}
            }))),
            ..Default::default()
        })
        .await;
        let session = &harness.session;
        session.set_permission_mode(PermissionMode::BypassPermissions);
        let project = harness.temp_dir.path();
        fs::create_dir_all(project.join("sub")).expect("create sub");
        fs::write(project.join("root-only.txt"), "root only\n").expect("root file");
        fs::write(project.join("sub/f.txt"), "inside sub\n").expect("sub file");

        harness.set_responses(vec![faux_text_response("first answer")]);
        session
            .prompt("hello".to_string(), PromptOptions::default())
            .await
            .expect("prompt");

        let bash = session_tool(session, "bash");
        let changed = run_bash(&bash, "change-cwd", "cd sub && pwd").await;
        let sub_cwd = project.join("sub").canonicalize().expect("canonical sub");
        assert!(changed.contains("Shell cwd is now"), "{changed}");
        assert_eq!(session.session_cwd(), sub_cwd.to_string_lossy());

        harness.set_responses(vec![faux_text_response("summary")]);
        session.compact(None).await.expect("compact");

        let read = session_tool(session, "read");
        let ls = session_tool(session, "ls");
        let (is_error, text) = run_tool_text(
            &read,
            "read-root-after-compact",
            json!({"path": "root-only.txt"}),
        )
        .await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root only"), "{text}");
        let (is_error, text) = run_tool_text(&ls, "ls-root-after-compact", json!({})).await;
        assert!(!is_error, "{text}");
        assert!(text.contains("root-only.txt"), "{text}");
        assert!(!text.contains("f.txt"), "{text}");
        let pwd = run_bash(&bash, "pwd-after-compact", "pwd").await;
        assert_eq!(strip_elapsed_note(&pwd).trim(), sub_cwd.to_string_lossy());
        session.dispose();
    })
    .await;
}
