use super::*;
use crate::sdk::{CreateAgentSessionOptions, create_agent_session};
use crate::subagent::task_tool::TASK_TOOL_NAME;
use kiana_config::settings::schema::Settings;
use kiana_tools::definition::create_tool_definition_from_agent_tool;

#[cfg(unix)]
#[tokio::test]
async fn cancelling_session_merge_check_stops_its_child() {
    use crate::subagent::isolation::handoff::{CheckOutcome, MergeCheckRequest};
    use std::time::Duration;
    use tokio_util::sync::CancellationToken;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let cwd = root.to_str().unwrap();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(cwd.to_owned()),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                settings_manager: Some(SettingsManager::in_memory(Settings::default())),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            session.set_permission_mode(PermissionMode::BypassPermissions);
            let cancel = CancellationToken::new();
            let request = MergeCheckRequest {
                source_root: root.clone(),
                merged_root: root.clone(),
                cwd: root.clone(),
                command: "(touch started; sleep 2; touch survived) & wait".into(),
            };
            let stop = cancel.clone();
            let started = root.join("started");
            let watcher = tokio::spawn(async move {
                tokio::time::timeout(Duration::from_secs(10), async {
                    while !started.exists() {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .expect("merge check did not start");
                stop.cancel();
            });
            let outcome = tokio::time::timeout(
                Duration::from_secs(15),
                session.run_merge_check_command(request, Some(cancel)),
            )
            .await
            .expect("merge check did not finish");
            watcher.await.unwrap();
            assert_eq!(outcome, CheckOutcome::Cancelled);
            tokio::time::sleep(Duration::from_millis(2_500)).await;
            assert!(
                !root.join("survived").exists(),
                "child survived cancellation"
            );
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn parameter_concurrency_survives_session_registration() {
    use kiana_agent_core::ConcurrencySafety::{Exclusive, Shared};

    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_str().unwrap();
    let source = kiana_tools::create_tool("read", cwd.to_owned(), None)
        .unwrap()
        .with_concurrency_safety(|params| {
            if params["path"] == "shared.txt" {
                Shared
            } else {
                Exclusive
            }
        });
    let mut definition = create_tool_definition_from_agent_tool(source);
    definition.name = "classified_read".into();
    tokio::task::LocalSet::new()
        .run_until(async {
            let session_manager = SessionManager::create(cwd, Some(cwd), None).unwrap();
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(cwd.to_owned()),
                session_manager: Some(session_manager),
                settings_manager: Some(SettingsManager::in_memory(Settings::default())),
                custom_tools: vec![definition],
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            assert!(session.core.tool_output_budget_options().is_some());
            let tool = session
                .core
                .get_callable_tools()
                .into_iter()
                .find(|tool| tool.name == "classified_read")
                .expect("registered tool");
            assert_eq!(
                tool.concurrency_safety(&serde_json::json!({"path": "shared.txt"})),
                Shared
            );
            assert_eq!(
                tool.concurrency_safety(&serde_json::json!({"path": "private.txt"})),
                Exclusive
            );
            session.dispose();
        })
        .await;
}

#[tokio::test]
async fn registered_bash_classifies_static_read_only_commands_as_shared() {
    use kiana_agent_core::ConcurrencySafety::{Exclusive, Shared};
    use serde_json::json;

    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_str().unwrap();
    let settings = SettingsManager::in_memory(Settings::default());
    tokio::task::LocalSet::new()
        .run_until(async {
            let session = create_agent_session(CreateAgentSessionOptions {
                cwd: Some(cwd.to_owned()),
                agent_dir: Some(cwd.to_owned()),
                session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                settings_manager: Some(settings.clone()),
                tools: Some(vec!["bash".into()]),
                ..Default::default()
            })
            .await
            .unwrap()
            .session;
            let bash = session
                .core
                .get_callable_tools()
                .into_iter()
                .find(|tool| tool.name == "bash")
                .expect("registered bash tool");

            for command in [
                "ls -la",
                "git log --oneline -5",
                "cat a.txt | head -20",
                "ls -la && git diff --stat",
            ] {
                assert_eq!(
                    bash.concurrency_safety(&json!({"command": command})),
                    Shared,
                    "{command}"
                );
            }

            for command in [
                "echo hi > out.txt",
                "cat a | tee out",
                "ls && rm x",
                "ls; touch x",
                "cat $HOME/x",
                "echo $(pwd)",
                "cat <<EOF\nhi\nEOF",
                "ls \\\n-la",
                "sed -i 's/a/b/' f",
                "git branch -D x",
                "git checkout main",
                "touch x",
            ] {
                assert_eq!(
                    bash.concurrency_safety(&json!({"command": command})),
                    Exclusive,
                    "{command}"
                );
            }

            assert_eq!(
                bash.concurrency_safety(&json!({"command": "ls -la", "background": true})),
                Exclusive
            );
            assert_eq!(bash.concurrency_safety(&json!({"command": 42})), Exclusive);

            settings.set_shell_command_prefix(Some("source ~/.env".into()));
            assert_eq!(
                bash.concurrency_safety(&json!({"command": "ls -la"})),
                Exclusive
            );
            settings.set_shell_command_prefix(None);
            assert_eq!(
                bash.concurrency_safety(&json!({"command": "ls -la"})),
                Shared
            );
            session.dispose();
        })
        .await;
}

#[cfg(unix)]
#[tokio::test]
async fn remote_reads_and_rebuilds_do_not_enable_local_workspace_features() {
    use kiana_tools::remote::{Connection, tool_operations::RemoteToolOperations};
    const DAEMON: &str = r#"
import json, struct, sys
cwd = sys.argv[1]
print('KIANA-ENV ' + sys.argv[-1], flush=True)
stdin = sys.stdin.buffer
stdout = sys.stdout.buffer
while True:
    header = stdin.read(4)
    if not header:
        break
    frame = stdin.read(struct.unpack('>I', header)[0])
    if frame[0] != 1:
        continue
    ident, size = struct.unpack('>II', frame[1:9])
    request = json.loads(frame[9:9 + size])
    results = {
        'hello': dict(protocol=1, version='1.1.0', os='linux', arch='x86_64',
                      home=cwd, separator='/', tmpdir='/tmp', cwd=cwd, driveCwds={}, pid=1),
        'realpath': {'path': cwd},
        'lstat': {'kind': 'directory'},
    }
    data = json.dumps(results[request['op']]).encode()
    stdout.write(struct.pack('>IBII', 9 + len(data), 2, ident, len(data)) + data)
    stdout.flush()
"#;
    let temp = tempfile::tempdir().unwrap();
    let cwd = temp.path().to_str().unwrap();
    let nested = temp.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(nested.join("AGENTS.md"), "client-only instructions").unwrap();
    std::fs::write(nested.join("input.txt"), "client-only file").unwrap();
    let settings = SettingsManager::in_memory(Settings::default());
    settings.set_project_trusted(true);
    let connection = Arc::new(Connection::new(vec![
        "python3".to_owned(),
        "-c".to_owned(),
        DAEMON.to_owned(),
        cwd.to_owned(),
    ]));
    let remote = Arc::new(
        RemoteToolOperations::connect(connection, Some(cwd))
            .await
            .unwrap(),
    );

    tokio::task::LocalSet::new()
        .run_until(async {
            for remote_tools in [None, Some(Arc::clone(&remote))] {
                let is_remote = remote_tools.is_some();
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.to_owned()),
                    agent_dir: Some(cwd.to_owned()),
                    session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                    settings_manager: Some(settings.clone()),
                    remote_tools,
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                session.core.rebuild_builtin_tool_definitions();
                assert_eq!(
                    session.get_tool_definition(TASK_TOOL_NAME).is_none(),
                    is_remote
                );
                let ls_request = session
                    .core
                    .tool_permission_request("ls", serde_json::json!({"path": cwd}));
                assert_eq!(ls_request.remote, is_remote);
                assert_eq!(ls_request.session_read_directory().is_some(), !is_remote);
                session.core.remember_instruction_read(
                    "read-1",
                    &serde_json::json!({"path": "nested/input.txt"}),
                );
                session.core.finish_instruction_read("read-1", false);
                assert_eq!(
                    session
                        .instruction_snapshot()
                        .files
                        .iter()
                        .any(|file| file.content.contains("client-only instructions")),
                    !is_remote
                );
                session.dispose();
            }
        })
        .await;
    remote.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn named_workspace_lsp_overrides_disable_discovery_and_keep_environment() {
    use std::os::unix::fs::PermissionsExt;

    let workspace = tempfile::tempdir().unwrap();
    let bin = workspace.path().join(".venv/bin");
    let server = bin.join("pyright-langserver");
    let marker = workspace.path().join("server-env");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        &server,
        r#"#!/bin/sh
printf '%s' "$KIANA_TEST_LSP_ENV" > "$KIANA_TEST_LSP_LOG"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    let settings = SettingsManager::in_memory(
        serde_json::from_value(serde_json::json!({
            "tools": {"lsp": {"servers": {
                "rust-analyzer": {"disabled": true},
                "pyright-langserver": {"env": {
                    "KIANA_TEST_LSP_ENV": "from-named-settings",
                    "KIANA_TEST_LSP_LOG": marker,
                }}
            }}}
        }))
        .unwrap(),
    );
    settings.set_project_trusted(true);

    let bridge = AgentSession::lsp_bridge_for_workspace(workspace.path(), &settings).unwrap();
    let manager = bridge.manager();
    for name in ["rust-analyzer", "pyright-langserver"] {
        assert!(manager.status(name).await.unwrap().is_some(), "{name}");
    }
    let cancel = tokio_util::sync::CancellationToken::new();
    assert!(matches!(
        bridge.route_file(Path::new("main.rs"), &cancel).await,
        Err(kiana_tools::lsp::LspError::NoServerForFile { .. })
    ));
    // This fixture only records the spawned process environment before exiting.
    assert!(
        bridge
            .route_file(Path::new("main.py"), &cancel)
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(marker).unwrap(),
        "from-named-settings"
    );
}
