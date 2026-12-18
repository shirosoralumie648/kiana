//! 按工作区复用语言服务器连接池，向会话提供与当前项目目录对应的 LSP 桥接。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use kiana_config::settings::SettingsManager;
use kiana_tools::lsp::{
    DiscoveryPolicy, LspConfig, LspServerManager, LspToolOptions, SharedLspBridge,
};
use kiana_tools::path_utils::resolve_to_cwd;
use sha2::{Digest, Sha256};

use super::{AgentSession, Core, lock};

type WorkspacePools = HashMap<(PathBuf, [u8; 32], bool), Weak<LspServerManager>>;

static WORKSPACE_POOLS: OnceLock<Mutex<WorkspacePools>> = OnceLock::new();

impl AgentSession {
    /// Returns the bridge backed by the same language-server manager as the built-in `lsp` tool.
    pub fn lsp_bridge(&self) -> Option<SharedLspBridge> {
        lock(&self.core.lsp_bridge).clone()
    }

    /// Opens a bridge for a workspace using its resolved settings. Retain the bridge to share
    /// its pool with other callers and AgentSessions opened with matching language-server settings.
    pub fn lsp_bridge_for_workspace(
        workspace: &Path,
        settings: &SettingsManager,
    ) -> Option<SharedLspBridge> {
        workspace_lsp_options(workspace, settings).map(|(_, bridge)| bridge)
    }
}

impl Core {
    pub(super) fn builtin_lsp_options(&self) -> Option<LspToolOptions> {
        let (options, bridge) =
            workspace_lsp_options(Path::new(&self.cwd), &self.settings_manager).unzip();
        *lock(&self.lsp_bridge) = bridge;
        options
    }

    pub(super) fn edit_diagnostics_bridge(&self) -> Option<SharedLspBridge> {
        let enabled = self
            .settings_manager
            .get_settings()
            .tools
            .and_then(|tools| tools.lsp)
            .and_then(|lsp| lsp.diagnostics_on_edit)
            .unwrap_or(true);
        enabled.then(|| lock(&self.lsp_bridge).clone()).flatten()
    }
}

fn workspace_lsp_options(
    workspace: &Path,
    settings: &SettingsManager,
) -> Option<(LspToolOptions, SharedLspBridge)> {
    let tools = settings.get_settings().raw("tools").unwrap_or_default();
    let servers = tools.get("lsp").and_then(|lsp| lsp.get("servers"));
    let mut options = if servers.is_some() {
        LspToolOptions::from_tools_value(&tools)?
    } else {
        LspToolOptions::default()
    };
    let cwd = workspace.to_str()?;
    let trusted = settings.is_project_trusted();
    let discovery_policy = if trusted {
        DiscoveryPolicy::TrustedWorkspace
    } else {
        DiscoveryPolicy::SystemOnly
    };
    options.discovery_policy = discovery_policy;
    let root = resolve_to_cwd(".", cwd);
    let root = root.canonicalize().unwrap_or(root);
    // The order of server definitions matters when several servers handle the same file.
    let key = (
        root,
        servers.map_or([0; 32], |servers| {
            Sha256::digest(kiana_json::stringify_native(servers)).into()
        }),
        trusted,
    );

    let mut pools = lock(WORKSPACE_POOLS.get_or_init(Mutex::default));
    pools.retain(|_, manager| manager.strong_count() > 0);
    options.manager = pools.get(&key).and_then(Weak::upgrade);
    if options.manager.is_none() {
        if servers.is_none() {
            options.manager = Some(Arc::new(
                LspServerManager::new(LspConfig::default(), &key.0)
                    .with_discovery_policy(discovery_policy),
            ));
        }
        let bridge = options.shared_bridge(key.0.to_str().unwrap_or(cwd))?;
        pools.insert(key, Arc::downgrade(bridge.manager()));
    }
    let bridge = options.shared_bridge(cwd)?;
    Some((options, bridge))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdk::{CreateAgentSessionOptions, create_agent_session};
    use kiana_session_core::session_manager::SessionManager;
    use serde_json::json;

    fn settings(command: &str) -> SettingsManager {
        SettingsManager::in_memory(
            serde_json::from_value(json!({
                "tools": {"lsp": {"servers": [{"command": command, "fileExtensions": [".rs"]}]}}
            }))
            .unwrap(),
        )
    }

    #[tokio::test]
    async fn builtin_lsp_reuses_the_pool_opened_for_the_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        let cwd = workspace.path().to_str().unwrap();
        let missing_executable = workspace.path().join("missing-language-server");
        let settings = settings(missing_executable.to_str().unwrap());
        let editor = AgentSession::lsp_bridge_for_workspace(workspace.path(), &settings).unwrap();
        tokio::task::LocalSet::new()
            .run_until(async {
                let session = create_agent_session(CreateAgentSessionOptions {
                    cwd: Some(cwd.to_owned()),
                    agent_dir: Some(cwd.to_owned()),
                    session_manager: Some(SessionManager::in_memory(cwd, None, None).unwrap()),
                    settings_manager: Some(settings),
                    tools: Some(vec!["lsp".to_owned()]),
                    ..Default::default()
                })
                .await
                .unwrap()
                .session;

                assert!(Arc::ptr_eq(
                    editor.manager(),
                    session.lsp_bridge().unwrap().manager()
                ));
                session.core.rebuild_builtin_tool_definitions();
                assert!(Arc::ptr_eq(
                    editor.manager(),
                    session.lsp_bridge().unwrap().manager()
                ));
                let result = session
                    .execute_tool_for_host(
                        "lsp",
                        json!({"operation": "workspaceSymbol", "query": "fixture"}),
                        None,
                    )
                    .await;
                assert!(result.is_err());
                let status = editor.manager().status("0").await.unwrap().unwrap();
                assert!(status.last_error.is_some());
                session.dispose();
            })
            .await;
    }

    #[test]
    fn absent_servers_builds_a_shared_discovery_manager() {
        let workspace = tempfile::tempdir().unwrap();
        let settings = SettingsManager::in_memory(Default::default());
        let first = AgentSession::lsp_bridge_for_workspace(workspace.path(), &settings).unwrap();
        let second = AgentSession::lsp_bridge_for_workspace(workspace.path(), &settings).unwrap();
        assert!(Arc::ptr_eq(first.manager(), second.manager()));
    }

    #[test]
    fn workspace_pool_is_separate_for_trusted_and_untrusted_discovery() {
        let workspace = tempfile::tempdir().unwrap();
        let settings = SettingsManager::in_memory(Default::default());
        let (trusted, first) = workspace_lsp_options(workspace.path(), &settings).unwrap();
        assert_eq!(trusted.discovery_policy, DiscoveryPolicy::TrustedWorkspace);
        settings.set_project_trusted(false);
        let (untrusted, second) = workspace_lsp_options(workspace.path(), &settings).unwrap();
        assert_eq!(untrusted.discovery_policy, DiscoveryPolicy::SystemOnly);
        assert!(!Arc::ptr_eq(first.manager(), second.manager()));
        settings.set_project_trusted(true);
        let (_, restored) = workspace_lsp_options(workspace.path(), &settings).unwrap();
        assert!(Arc::ptr_eq(first.manager(), restored.manager()));
    }

    #[test]
    fn distinct_workspaces_and_server_configurations_have_distinct_pools() {
        let first = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let first_settings = settings("test-lsp");
        let other_settings = settings("other-lsp");
        let editor = AgentSession::lsp_bridge_for_workspace(first.path(), &first_settings).unwrap();
        let other_workspace =
            AgentSession::lsp_bridge_for_workspace(other.path(), &first_settings).unwrap();
        let other_config =
            AgentSession::lsp_bridge_for_workspace(first.path(), &other_settings).unwrap();
        assert!(!Arc::ptr_eq(editor.manager(), other_workspace.manager()));
        assert!(!Arc::ptr_eq(editor.manager(), other_config.manager()));
        let same_config =
            AgentSession::lsp_bridge_for_workspace(first.path(), &first_settings).unwrap();
        assert!(Arc::ptr_eq(editor.manager(), same_config.manager()));
    }
}
