//! 直接经过会话工具调度、外部审批处理器和工单执行器，不启动模型。

use super::*;
use crate::agent_definition::{AgentDefinitionSource, parse_markdown_definition};
use crate::subagent::{SubagentApprovalMode, SubagentError, SubagentRuntimeOptions};
use kiana_test_support::temp::TempProject;
use serde_json::json;

async fn edit_session(project: &TempProject) -> AgentSession {
    let cwd = project.project_dir().to_str().unwrap();
    let session = create_agent_session(CreateAgentSessionOptions {
        cwd: Some(cwd.into()),
        agent_dir: Some(project.agent_dir().to_str().unwrap().into()),
        session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
        settings_manager: Some(SettingsManager::in_memory(Settings::default())),
        tools: Some(vec!["edit".into(), "read".into()]),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    session.set_permission_mode(PermissionMode::Default);
    session
        .agent()
        .set_messages(vec![AgentMessage::Standard(Message::Assistant(
            AssistantMessage::default(),
        ))]);
    session
}

async fn invoke(
    session: &AgentSession,
    id: &str,
    name: &str,
    args: JsonValue,
) -> AgentToolCallOutcome {
    let host = SessionNestedHost {
        core: Arc::downgrade(&session.core),
    };
    let call = AgentToolCall {
        id: id.into(),
        name: name.into(),
        arguments: serde_json::from_value(args).unwrap(),
        ..Default::default()
    };
    host.run_tool_call(call, "parent", None, |_| Box::pin(async {}))
        .await
}

fn edit(old: &str) -> JsonValue {
    json!({"path":"price.py","edits":[{"oldText":old,"newText":"total = 1"}]})
}

fn allow() -> PermissionPromptOutcome {
    PermissionPromptOutcome::Allow {
        updated_input: None,
        updated_permissions: Vec::new(),
        tool_use_id: None,
    }
}

async fn read_price(session: &AgentSession, id: &str) {
    let read = invoke(session, id, "read", json!({"path":"price.py"})).await;
    assert!(!read.is_error, "{}", tool_result_text(&read.result.content));
}

async fn blocked(session: &AgentSession, id: &str, args: JsonValue, expected: &str) {
    let result = invoke(session, id, "edit", args).await;
    let message = tool_result_text(&result.result.content);
    assert!(
        result.is_error && result.duration_ms.is_none(),
        "{id}: {message}"
    );
    assert!(message.contains(expected), "{id}: {message}");
    assert!(!message.contains("private fixture"), "{id}: {message}");
}

#[tokio::test]
async fn only_the_corrected_edit_reaches_the_external_approver() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = TempProject::new();
            let source = "total = 0\n# private fixture 0\n";
            let file = project.write_project_file("price.py", source);
            let session = edit_session(&project).await;
            let handler = Arc::new(FixedOutcomeHandler::new(allow()));
            let events = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = events.clone();
            let unsubscribe = session.subscribe(Arc::new(move |event| {
                if matches!(event, AgentSessionEvent::PermissionRequested { .. }) {
                    count.fetch_add(1, Ordering::SeqCst);
                }
            }));
            session.set_external_permission_handler(Some(handler.clone()));
            for id in ["unread", "still-unread"] {
                blocked(
                    &session,
                    id,
                    edit("total = 0"),
                    "还没读过这个文件，已让它先读一遍",
                )
                .await;
            }
            read_price(&session, "read").await;
            blocked(&session, "missing", edit("absent"), "找不到").await;
            blocked(&session, "ambiguous", edit("0"), "匹配了多处").await;
            let mut overlap = edit("total = 0");
            overlap["edits"]
                .as_array_mut()
                .unwrap()
                .push(json!({"oldText":"total","newText":"price"}));
            blocked(&session, "overlap", overlap, "重叠").await;
            assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
            project.write_project_file("price.py", "total = 2\n");
            blocked(&session, "changed", edit("total = 0"), "发生了变化").await;
            assert!(handler.reasons.lock().unwrap().is_empty());
            assert_eq!(events.load(Ordering::SeqCst), 0);
            assert!(session.permission_denials().is_empty());
            read_price(&session, "reread").await;
            let done = invoke(&session, "corrected", "edit", edit("total = 2")).await;
            assert!(!done.is_error, "{}", tool_result_text(&done.result.content));
            assert_eq!(handler.reasons.lock().unwrap().len(), 1);
            assert_eq!(events.load(Ordering::SeqCst), 1);
            unsubscribe();
            assert_eq!(std::fs::read_to_string(file).unwrap(), "total = 1\n");
            session.dispose();
        })
        .await;
}

struct ConcurrentChange(PathBuf);

impl ExternalPermissionHandler for ConcurrentChange {
    fn decide(
        &self,
        _: PermissionPromptRequest,
        _: CancellationToken,
    ) -> ExternalPermissionFuture<'_> {
        use kiana_core::atomic_file::{AtomicWriteMode, write_atomic};
        write_atomic(&self.0, b"total = 3\n", AtomicWriteMode::ProjectShared).unwrap();
        Box::pin(async { Ok(allow()) })
    }
}

#[tokio::test]
async fn approving_does_not_bypass_the_write_time_check() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = TempProject::new();
            let file = project.write_project_file("price.py", "total = 0\n");
            let session = edit_session(&project).await;
            read_price(&session, "read").await;
            session.set_external_permission_handler(Some(Arc::new(ConcurrentChange(file.clone()))));
            let done = invoke(&session, "race", "edit", edit("total = 0")).await;
            let message = tool_result_text(&done.result.content);
            assert!(done.is_error && done.duration_ms.is_some(), "{message}");
            assert!(message.contains("FileChangedSinceRead"), "{message}");
            assert_eq!(std::fs::read_to_string(file).unwrap(), "total = 3\n");
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn worker_checks_its_own_read_scope_before_contacting_the_broker() {
    tokio::task::LocalSet::new().run_until(async {
        let project = TempProject::new();
        let file = project.write_project_file("price.py", "total = 0\n");
        let session = edit_session(&project).await;
        read_price(&session, "parent-read").await;
        let definition = parse_markdown_definition(
            "---\ndescription: edits\ntools: *\n---\nedit", "editor", AgentDefinitionSource::Project, None,
        ).unwrap();
        let worker = session.prepare_subagent(definition, SubagentRuntimeOptions {
            approval: SubagentApprovalMode::Interactive,
            ..Default::default()
        }).unwrap();
        let error = worker.dispatch_tool("child-edit", "edit", edit("total = 0")).await.unwrap_err();
        assert!(matches!(error, SubagentError::ToolFailed { ref message, .. } if message.contains("还没读过")), "{error}");
        worker.dispatch_tool("child-read", "read", json!({"path":"price.py"})).await.unwrap();
        let error = worker.dispatch_tool("bad-match", "edit", edit("absent")).await.unwrap_err();
        assert!(matches!(error, SubagentError::ToolFailed { ref message, .. } if message.contains("找不到")), "{error}");
        assert!(!worker.is_terminal());
        assert_eq!(std::fs::read_to_string(file).unwrap(), "total = 0\n");
        session.dispose();
    }).await;
}

#[tokio::test]
async fn denial_and_workspace_boundary_take_priority_over_unread_feedback() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let project = TempProject::new();
            let file = project.write_project_file("price.py", "private fixture");
            let outside = project.write_file("outside.py", "private fixture");
            let session = edit_session(&project).await;
            let handler = Arc::new(FixedOutcomeHandler::new(allow()));
            session.set_external_permission_handler(Some(handler.clone()));
            let unread = session
                .core
                .tool_permission_refusal("edit".to_owned(), edit("absent"), None)
                .await
                .unwrap();
            assert!(unread.contains("还没读过"), "{unread}");
            session.set_permission_rules(vec![
                PermissionRule::path(file, kiana_policy::RuleDecision::Deny)
                    .with_reason("protected file"),
            ]);
            blocked(&session, "forbidden", edit("absent"), "protected file").await;
            session.confine_tools_to_root(project.project_dir().to_owned());
            let mut args = edit("absent");
            args["path"] = json!(outside);
            blocked(
                &session,
                "outside",
                args,
                crate::workspace_confinement::SPACE_PATH_DENIAL,
            )
            .await;
            assert!(handler.reasons.lock().unwrap().is_empty());
            session.dispose();
        })
        .await;
}
