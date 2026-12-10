//! Installs tool confinement for an IDE Space.

use std::path::Path;

use kiana_session::agent_session::AgentSession;

pub(in crate::daemon) fn confine_file_tools(session: &AgentSession, root: &Path) {
    session.confine_tools_to_root(root.to_path_buf());
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use kiana_config::settings::SettingsManager;
    use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_session_core::session_manager::SessionManager;
    use serde_json::json;

    use super::super::tests::TempDir;
    use super::*;

    #[tokio::test]
    async fn checks_new_paths_and_symlinks_against_the_bound_space() {
        let space = TempDir::new();
        let other = TempDir::new();
        let root = space.path();
        let cwd = root.to_str().unwrap();
        symlink(other.path(), root.join("outside")).unwrap();
        symlink(root, root.join("inside")).unwrap();
        tokio::task::LocalSet::new()
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.into()),
                    agent_dir: Some(cwd.into()),
                    settings_manager: Some(SettingsManager::in_memory(Default::default())),
                    session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                    tools: Some(vec!["write".into()]),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;
                confine_file_tools(&session, root);
                for path in [
                    other.path().join("new.txt"),
                    root.join("outside/new.txt"),
                    root.join("../new.txt"),
                ] {
                    let args = json!({"path": path, "content": "fixture"});
                    let error = session
                        .execute_tool_for_host("write", args, None)
                        .await
                        .unwrap_err();
                    assert!(
                        error
                            .to_string()
                            .contains("path leaves the authorized Space")
                    );
                }
                for path in ["inside/new.txt", "new-dir/new.txt"] {
                    let args = json!({"path": path, "content": "fixture"});
                    session
                        .execute_tool_for_host("write", args, None)
                        .await
                        .unwrap();
                    assert!(root.join(path).is_file());
                }
                session.dispose();
            })
            .await;
    }
}
