#![cfg(unix)]

mod session_support;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_ai::providers::faux::{
    FauxAssistantMessageOptions, FauxResponseStep, FauxToolCallOptions, faux_assistant_message,
    faux_tool_call_with,
};
use kiana_ai::types::{Message, StopReason, UserContent, UserContentBlock};
use kiana_hooks::HookAuditOutcome;
use kiana_session::agent_session::{AgentSession, AgentSessionEvent, PromptOptions};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::{Value, json};
use session_support::{
    SdkFixture, build_loader, faux_provider_factory, lock, run, sdk_fixture, settings,
};

async fn session(hooks: Value) -> (SdkFixture, AgentSession) {
    let fixture = sdk_fixture(Some(settings(json!({
        "permissions": {"mode": "bypass"},
        "hooks": hooks,
    }))))
    .await;
    let loader = build_loader(
        &fixture.cwd,
        &fixture.agent_dir,
        &fixture.settings_manager,
        vec![faux_provider_factory(&fixture.faux)],
    )
    .await;
    let session = create_agent_session(CreateAgentSessionOptions {
        model: fixture.model(Some("faux-1")),
        cwd: Some(fixture.cwd.clone()),
        agent_dir: Some(fixture.agent_dir.clone()),
        settings_manager: Some(fixture.settings_manager.clone()),
        model_runtime: Some(fixture.model_runtime.clone()),
        resource_loader: Some(loader),
        session_manager: Some(SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
        ..Default::default()
    })
    .await
    .unwrap()
    .session;
    (fixture, session)
}

fn command(command: &str) -> Value {
    json!({"type": "command", "command": command, "asyncRewake": true})
}

async fn eventually(mut ready: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("condition did not become true");
}

fn response() -> FauxResponseStep {
    faux_assistant_message("done", Default::default()).into()
}

fn bash_response(command: &str) -> FauxResponseStep {
    faux_assistant_message(
        faux_tool_call_with(
            "bash",
            [("command".to_owned(), json!(command))]
                .into_iter()
                .collect(),
            FauxToolCallOptions {
                id: Some("lint-call".to_owned()),
            },
        ),
        FauxAssistantMessageOptions {
            stop_reason: Some(StopReason::ToolUse),
            ..Default::default()
        },
    )
    .into()
}

fn capture_reminders(captured: Arc<Mutex<Vec<String>>>) -> FauxResponseStep {
    FauxResponseStep::message_factory(move |request| {
        let captured = Arc::clone(&captured);
        async move {
            for message in &request.context.0.messages {
                if let Message::User(user) = message {
                    let mut texts = Vec::new();
                    match &user.content {
                        UserContent::Text(text) => texts.push(text.as_str()),
                        UserContent::Blocks(blocks) => {
                            texts.extend(blocks.iter().filter_map(|block| match block {
                                UserContentBlock::Text(text) => Some(text.text.as_str()),
                                _ => None,
                            }))
                        }
                    }
                    lock(&captured).extend(
                        texts
                            .into_iter()
                            .filter(|text| text.contains("<hook-async-rewake>"))
                            .map(str::to_owned),
                    );
                }
            }
            faux_assistant_message("done", Default::default())
        }
    })
}

#[tokio::test]
async fn async_rewake_exit_two_wakes_agent() {
    run(async {
        let hook = "while [ ! -e release ]; do sleep .01; done; printf 'blocked by lint <check>' >&2; exit 2";
        let (fixture, session) = session(json!({
            "PreToolUse": [{"matcher": "bash", "hooks": [command(hook)]}],
        })).await;
        let captured = Arc::new(Mutex::new(Vec::new()));
        fixture.set_responses(vec![
            bash_response("printf tool-ran"),
            response(),
            capture_reminders(Arc::clone(&captured)),
        ]);
        tokio::time::timeout(Duration::from_secs(3), session.prompt("run tool".to_owned(), PromptOptions::default()))
            .await.expect("the hook blocked the tool").unwrap();
        assert_eq!(fixture.faux.state().call_count(), 2);
        let transcript = session.messages();
        assert!(transcript.iter().any(|message| session_support::message_text(message).contains("tool-ran")));
        assert!(session.hook_audit_records().iter().any(|record| record.outcome == HookAuditOutcome::AsyncStarted));
        std::fs::write(Path::new(&fixture.cwd).join("release"), "").unwrap();
        eventually(|| !lock(&captured).is_empty()).await;
        session.wait_for_idle().await;
        assert_eq!(fixture.faux.state().call_count(), 3);
        let reminders = lock(&captured);
        assert_eq!(reminders.len(), 1);
        assert!(reminders[0].contains("<system-reminder>\n<hook-async-rewake>"));
        assert!(reminders[0].contains("blocked by lint &lt;check&gt;"));
        session.dispose();
    }).await;
}

#[tokio::test]
async fn async_rewake_is_consumed_before_the_next_tool_followup_request() {
    run(async {
        let (fixture, session) = session(json!({
            "PreToolUse": [{"matcher": "bash", "hooks": [
                command("printf 'lint needs attention' >&2; exit 2"),
                command("exit 1"),
            ]}],
        }))
        .await;
        let captured = Arc::new(Mutex::new(Vec::new()));
        let completed = Arc::new(tokio::sync::Notify::new());
        let notice = Arc::clone(&completed);
        let _unsubscribe = session.subscribe(Arc::new(move |event| {
            if matches!(event, AgentSessionEvent::HookNotification { .. }) {
                notice.notify_one();
            }
        }));
        fixture.set_responses(vec![
            bash_response("while [ ! -e release-tool ]; do sleep .01; done; printf tool-ran"),
            capture_reminders(Arc::clone(&captured)),
        ]);
        tokio::time::timeout(Duration::from_secs(5), async {
            let (result, ()) = tokio::join!(
                session.prompt("run tool".to_owned(), PromptOptions::default()),
                async {
                    completed.notified().await;
                    assert_eq!(fixture.faux.state().call_count(), 1);
                    std::fs::write(Path::new(&fixture.cwd).join("release-tool"), "").unwrap();
                },
            );
            result.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(fixture.faux.state().call_count(), 2);
        let reminders = lock(&captured);
        assert_eq!(reminders.len(), 1);
        assert!(reminders[0].contains("lint needs attention"));
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn async_rewake_exit_zero_or_one_does_not_wake() {
    run(async {
        let (fixture, session) = session(json!({
            "UserPromptSubmit": [{"hooks": [
                command("printf 'success output'; exit 0"),
                command("printf 'lint warning' >&2; exit 1"),
            ]}],
        }))
        .await;
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&warnings);
        let owner = std::thread::current().id();
        let _unsubscribe = session.subscribe(Arc::new(move |event| {
            if let AgentSessionEvent::HookNotification { level, message, .. } = event {
                assert_eq!(std::thread::current().id(), owner);
                assert_eq!(level, "warning");
                let (captured, message) = (Arc::clone(&captured), message.clone());
                tokio::task::spawn_local(async move {
                    lock(&captured).push(message);
                });
            }
        }));
        fixture.set_responses(vec![response(), response()]);
        session
            .prompt("hello".to_owned(), PromptOptions::default())
            .await
            .unwrap();
        eventually(|| !lock(&warnings).is_empty()).await;
        assert_eq!(fixture.faux.state().call_count(), 1);
        assert_eq!(lock(&warnings).len(), 1);
        assert!(lock(&warnings)[0].contains("lint warning"));
        let records = session.hook_audit_records();
        assert!(
            records
                .iter()
                .any(|record| record.outcome == HookAuditOutcome::Success)
        );
        assert!(
            records
                .iter()
                .any(|record| record.outcome == HookAuditOutcome::Warning)
        );
        assert_eq!(fixture.faux.get_pending_response_count(), 1);
        session.dispose();
    })
    .await;
}

#[tokio::test]
async fn async_rewake_dedupes_and_caps() {
    run(async {
        let mut commands: Vec<_> = (0..101)
            .map(|index| format!("printf 'lint-{index:03}' >&2; exit 2"))
            .collect();
        commands.push(commands[100].clone());
        let hooks: Vec<_> = commands.iter().map(|text| command(text)).collect();
        let (fixture, session) = session(json!({
            "SessionStart": [{"hooks": hooks}],
        }))
        .await;
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&warnings);
        let _unsubscribe = session.subscribe(Arc::new(move |event| {
            if let AgentSessionEvent::HookNotification { message, .. } = event {
                lock(&captured).push(message.clone());
            }
        }));
        session.run_session_start_hook("startup").await;
        eventually(|| {
            session
                .hook_audit_records()
                .iter()
                .filter(|record| record.outcome == HookAuditOutcome::Blocked)
                .count()
                == 102
                && !lock(&warnings).is_empty()
        })
        .await;
        let records = session.hook_audit_records();
        let oldest = records
            .iter()
            .find(|record| record.outcome == HookAuditOutcome::Blocked)
            .unwrap();
        let oldest = oldest.summary.split('\'').nth(1).unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        fixture.set_responses(vec![capture_reminders(Arc::clone(&captured))]);
        session
            .prompt("hello".to_owned(), PromptOptions::default())
            .await
            .unwrap();
        let reminders = lock(&captured);
        assert_eq!(reminders.len(), 100);
        assert!(!reminders.iter().any(|message| message.contains(oldest)));
        assert_eq!(
            reminders
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            100
        );
        assert_eq!(lock(&warnings).len(), 1);
        assert!(lock(&warnings)[0].contains("Dropped the oldest"));
        assert_eq!(fixture.faux.state().call_count(), 1);
        session.dispose();
    })
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancel_and_dispose_drop_late_rewakes() {
    run(async {
        for dispose in [false, true] {
            let hook = "printf '%s' \"$$\" > pid.tmp; mv pid.tmp pid; sleep 5; exit 2";
            let event = if dispose {
                "SessionStart"
            } else {
                "UserPromptSubmit"
            };
            let (fixture, session) = session(json!({
                (event): [{"hooks": [command(hook)]}],
            }))
            .await;
            fixture.set_responses(vec![response(), response()]);
            if dispose {
                session.run_session_start_hook("startup").await;
            } else {
                session
                    .prompt("hello".to_owned(), PromptOptions::default())
                    .await
                    .unwrap();
            }
            let pid_file = Path::new(&fixture.cwd).join("pid");
            eventually(|| pid_file.exists()).await;
            let pid = std::fs::read_to_string(pid_file).unwrap();
            let process = format!("/proc/{pid}");
            assert!(Path::new(&process).exists());
            if dispose {
                session.dispose();
            } else {
                tokio::time::timeout(Duration::from_secs(5), session.abort())
                    .await
                    .unwrap();
            }
            tokio::time::timeout(
                Duration::from_secs(2),
                eventually(|| !Path::new(&process).exists()),
            )
            .await
            .expect("cancelled hook was still running");
            assert_eq!(fixture.faux.state().call_count(), u64::from(!dispose));
            assert_eq!(session.hook_audit_records().len(), 1);
            if !dispose {
                session.dispose();
            }
        }
    })
    .await;
}
