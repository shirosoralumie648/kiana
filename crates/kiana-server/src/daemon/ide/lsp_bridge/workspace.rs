//! Tracks the language-server state associated with each IDE workspace.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_session::agent_session::AgentSession;
use kiana_tools::lsp::SharedLspBridge;
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::Space;
use super::diagnostics::DiagnosticUpdates;

const IDLE_REAP_INTERVAL: Duration = Duration::from_secs(60);

pub(super) struct Workspaces {
    default: Option<Arc<Workspace>>,
    settings: SettingsManager,
    others: Mutex<HashMap<PathBuf, Arc<Workspace>>>,
}

pub(super) struct Workspace {
    pub(super) bridge: SharedLspBridge,
    pub(super) diagnostics: DiagnosticUpdates,
    _reaper: Option<DropGuard>,
}

impl Workspaces {
    pub(super) fn new(session: &AgentSession) -> Self {
        let default = session.lsp_bridge().map(|bridge| {
            Space::register_lsp_manager(bridge.manager().workspace_root(), bridge.manager());
            Workspace::retained(bridge)
        });
        Self {
            default,
            settings: session.settings_manager(),
            others: Mutex::default(),
        }
    }

    pub(super) fn get(&self, space: &Space, default: bool) -> Option<Arc<Workspace>> {
        if default && let Some(workspace) = &self.default {
            Space::register_lsp_manager(&space.root, workspace.bridge.manager());
            return Some(workspace.clone());
        }
        let mut others = crate::lock_unpoisoned(&self.others);
        if let Some(workspace) = others.get(&space.root) {
            Space::register_lsp_manager(&space.root, workspace.bridge.manager());
            return Some(workspace.clone());
        }

        let settings = if default {
            self.settings.clone()
        } else {
            self.space_settings(space)?
        };
        let workspace = Workspace::retained(AgentSession::lsp_bridge_for_workspace(
            &space.root,
            &settings,
        )?);
        Space::register_lsp_manager(&space.root, workspace.bridge.manager());
        others.insert(space.root.clone(), workspace.clone());
        Some(workspace)
    }

    fn space_settings(&self, space: &Space) -> Option<SettingsManager> {
        let cwd = space.root.to_str()?;
        let agent_dir = self.settings.agent_dir();
        let agent_dir = agent_dir.to_str()?;
        let options = SettingsManagerCreateOptions {
            project_trusted: Some(true),
        };
        let policy = self.settings.load_policy();
        Some(match self.settings.watch_source() {
            Some(source) => SettingsManager::create_with_config_paths_and_policy(
                cwd,
                agent_dir,
                options,
                &source.paths,
                policy,
            ),
            None => {
                SettingsManager::create_with_policy_and_options(cwd, agent_dir, policy, options)
            }
        })
    }
}

impl Workspace {
    fn retained(bridge: SharedLspBridge) -> Arc<Self> {
        let reaper = tokio::runtime::Handle::try_current().ok().map(|handle| {
            let cancel = CancellationToken::new();
            let guard = cancel.clone().drop_guard();
            let manager = Arc::downgrade(bridge.manager());
            handle.spawn(async move {
                let mut ticker =
                    interval_at(Instant::now() + IDLE_REAP_INTERVAL, IDLE_REAP_INTERVAL);
                ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => break,
                        _ = ticker.tick() => {
                            let Some(manager) = manager.upgrade() else { break };
                            let _ = manager.reap_idle_servers().await;
                        }
                    }
                }
            });
            guard
        });
        Arc::new(Self {
            bridge,
            diagnostics: DiagnosticUpdates::new(),
            _reaper: reaper,
        })
    }

    #[cfg(test)]
    pub(super) fn for_test(bridge: SharedLspBridge) -> Self {
        Self {
            bridge,
            diagnostics: DiagnosticUpdates::new(),
            _reaper: None,
        }
    }
}
