#![cfg(unix)]
#![allow(clippy::arc_with_non_send_sync)]

use crate::session_support;

use std::path::PathBuf;
use std::sync::Arc;

use kiana_ai::types::UserContentBlock;
use kiana_session::agent_session::AgentSession;
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use kiana_tools::remote::Connection;
use kiana_tools::remote::tool_operations::RemoteToolOperations;
use serde_json::{Value, json};

async fn call(session: &AgentSession, name: &str, args: Value) -> String {
    let result = session
        .execute_tool_for_host(name, args, None)
        .await
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_ne!(result.is_error, Some(true), "{name}: {:?}", result.content);
    result
        .content
        .into_iter()
        .filter_map(|block| match block {
            UserContentBlock::Text(text) => Some(text.text),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn daemon_path() -> PathBuf {
    if let Some(daemon) = std::env::var_os("KIANA_ENV_DAEMON").filter(|value| !value.is_empty()) {
        return PathBuf::from(daemon);
    }
    let test_binary = std::env::current_exe().expect("test executable");
    test_binary
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("kiana-env")
}

#[tokio::test]
async fn session_workspace_tools_use_real_daemon_over_stdio() {
    session_support::run(async {
        let _offline = kiana_core::config::OfflineOverride::enable();
        let daemon = daemon_path();
        assert!(
            daemon.is_file(),
            "Build kiana-env first: {}",
            daemon.display()
        );
        let fixture = session_support::sdk_fixture(None).await;
        let workspace = tempfile::tempdir().expect("remote workspace");
        let workspace_path = workspace.path().to_str().unwrap();
        let connection = Arc::new(Connection::new(vec![
            "env".to_owned(),
            "KIANA_REMOTE_TEST_WORKSPACE=daemon".to_owned(),
            daemon.to_string_lossy().into_owned(),
        ]));
        let remote = Arc::new(
            RemoteToolOperations::connect(connection.clone(), Some(workspace_path))
                .await
                .expect("start real kiana-env"),
        );
        let loader = session_support::empty_loader(
            &fixture.cwd,
            &fixture.agent_dir,
            &fixture.settings_manager,
        )
        .await;
        let result = create_agent_session(CreateAgentSessionOptions {
            cwd: Some(fixture.cwd.clone()),
            agent_dir: Some(fixture.agent_dir.clone()),
            model: fixture.model(Some("faux-1")),
            model_runtime: Some(fixture.model_runtime.clone()),
            settings_manager: Some(fixture.settings_manager.clone()),
            resource_loader: Some(loader),
            session_manager: Some(SessionManager::in_memory(&fixture.cwd, None, None).unwrap()),
            remote_tools: Some(remote.clone()),
            tools: Some(
                ["bash", "read", "write", "edit", "ls", "find", "grep"]
                    .map(String::from)
                    .to_vec(),
            ),
            ..Default::default()
        })
        .await
        .expect("remote session");
        let session = result.session;
        let local_file = PathBuf::from(&fixture.cwd).join("notes.txt");
        std::fs::write(&local_file, "local sentinel\n").unwrap();

        assert!(
            call(
                &session,
                "write",
                json!({"path":"notes.txt","content":"alpha\n"})
            )
            .await
            .contains("Successfully wrote")
        );
        assert!(
            call(&session, "read", json!({"path":"notes.txt"}))
                .await
                .contains("alpha")
        );
        assert!(
            call(
                &session,
                "edit",
                json!({"path":"notes.txt","edits":[{"oldText":"alpha","newText":"beta"}]})
            )
            .await
            .contains("Successfully")
        );
        let output = call(
            &session,
            "bash",
            json!({"command":r#"pwd; cat notes.txt; printf 'workspace=%s\n' "$KIANA_REMOTE_TEST_WORKSPACE""#}),
        )
        .await;
        assert!(output.contains(remote.cwd()), "{output}");
        assert!(output.contains("beta"), "{output}");
        assert!(output.contains("workspace=daemon"), "{output}");
        assert!(call(&session, "ls", json!({})).await.contains("notes.txt"));
        assert!(
            call(&session, "find", json!({"pattern":"*.txt"}))
                .await
                .contains("notes.txt")
        );
        assert!(
            call(&session, "grep", json!({"pattern":"beta","context":1}))
                .await
                .contains("notes.txt:1: beta")
        );

        assert_eq!(
            std::fs::read_to_string(local_file).unwrap(),
            "local sentinel\n"
        );
        assert_eq!(
            std::fs::read_to_string(workspace.path().join("notes.txt")).unwrap(),
            "beta\n"
        );
        session.dispose();
        remote.shutdown().await;
        assert!(
            connection.info().await.is_err(),
            "disposed transport must stay closed"
        );
        fixture.cleanup();
    })
    .await;
}
