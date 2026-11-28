//! Project MCP approval and server policy for a settings snapshot.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;

pub use crate::settings::layers::ConfigPaths as McpGovernancePaths;
use crate::settings::layers::{
    ConfigLayerSource, ConfigLayers, ConfigLayersError, ManagedPolicy, ManagedPolicyConflict,
    McpServerDecision, McpServerDecisionReason, ordered_layers,
};

/// The user's approval state for a project MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpApprovalState {
    Approved,
    Rejected,
    Pending,
}

/// Independent policy and project approval results for an MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpGovernanceDecision {
    /// The approval state to use for project servers.
    pub approval: McpApprovalState,
    /// The policy result for any server scope.
    pub policy: McpServerDecision,
    /// The matching rule or restriction, if any.
    pub reason: Option<McpServerDecisionReason>,
}

/// Approval and policy settings captured at load time.
#[derive(Debug, Clone)]
pub struct McpGovernance {
    enabled: HashSet<String>,
    disabled: HashSet<String>,
    enable_all_project_servers: bool,
    policy: ManagedPolicy,
    conflicts: Vec<ManagedPolicyConflict>,
    diagnostics: Vec<String>,
}

impl McpGovernance {
    /// Load standard settings paths for the given project directory.
    pub fn load_standard(cwd: &Path) -> Result<Self, ConfigLayersError> {
        Self::load_with_paths(cwd, &McpGovernancePaths::default())
    }

    /// Load settings with explicit host and user paths. Unreadable files are reported
    /// through `diagnostics()` according to the standard layer loader's behavior.
    pub fn load_with_paths(
        cwd: &Path,
        paths: &McpGovernancePaths,
    ) -> Result<Self, ConfigLayersError> {
        let (layers, errors) = ConfigLayers::with_paths(cwd, paths);
        let mut governance = Self::from_layers(&layers)?;
        governance
            .diagnostics
            .extend(errors.iter().map(ToString::to_string));
        Ok(governance)
    }

    /// Build from raw source layers so project settings cannot grant their own approval.
    pub fn from_layers(layers: &ConfigLayers) -> Result<Self, ConfigLayersError> {
        let merged = layers.resolve()?;
        let conflicts = merged.policy_conflicts().to_vec();
        let mut diagnostics: Vec<_> = merged
            .diagnostics()
            .iter()
            .map(ToString::to_string)
            .collect();
        diagnostics.extend(
            conflicts
                .iter()
                .map(|conflict| format!("{}: {}", conflict.server, conflict.message)),
        );
        let mut governance = Self {
            enabled: HashSet::new(),
            disabled: HashSet::new(),
            enable_all_project_servers: false,
            policy: merged.policy().clone(),
            conflicts,
            diagnostics,
        };
        for layer in ordered_layers(layers.layers()) {
            if !matches!(
                layer.source,
                ConfigLayerSource::User | ConfigLayerSource::Local
            ) || layer.is_rejected()
            {
                continue;
            }
            let Some(permissions) = layer.value.get("permissions").and_then(Value::as_object)
            else {
                continue;
            };
            for (key, names) in [
                ("enabledMcpjsonServers", &mut governance.enabled),
                ("disabledMcpjsonServers", &mut governance.disabled),
            ] {
                if let Some(entries) = permissions.get(key).and_then(Value::as_array) {
                    names.extend(entries.iter().filter_map(Value::as_str).map(normalize_name));
                }
            }
            if let Some(enable_all) = permissions
                .get("enableAllProjectMcpServers")
                .and_then(Value::as_bool)
            {
                governance.enable_all_project_servers = enable_all;
            }
        }
        Ok(governance)
    }

    /// Explicit rejection takes precedence over every approval path.
    pub fn approval_state(&self, server_name: &str) -> McpApprovalState {
        let name = normalize_name(server_name);
        if self.disabled.contains(&name) {
            McpApprovalState::Rejected
        } else if self.enabled.contains(&name) || self.enable_all_project_servers {
            McpApprovalState::Approved
        } else {
            McpApprovalState::Pending
        }
    }

    /// Evaluate policy independently of approval, including when approval was granted.
    pub fn decision(
        &self,
        server_name: &str,
        server_command: Option<&[String]>,
        server_url: Option<&str>,
    ) -> McpGovernanceDecision {
        let (policy, reason) =
            self.policy
                .mcp_server_decision_with_reason(server_name, server_command, server_url);
        McpGovernanceDecision {
            approval: self.approval_state(server_name),
            policy,
            reason,
        }
    }

    /// Conflicts between policy allow rules and deny rules from any layer.
    pub fn conflicts(&self) -> &[ManagedPolicyConflict] {
        &self.conflicts
    }

    /// Settings load and validation diagnostics, including policy conflicts.
    pub fn diagnostics(&self) -> &[String] {
        &self.diagnostics
    }
}

fn normalize_name(name: &str) -> String {
    name.replace('-', "_")
}
