//! Effective configuration, approval and administrator policy in CLI reports.
use super::super::diagnostic::describe_transport;
use super::*;
use kiana_config::{ConfigLayers, ManagedPolicy};

pub(super) struct ReportGovernance {
    cwd: PathBuf,
    agent_dir: PathBuf,
    governance: McpGovernance,
    pub(super) show_policy: bool,
    pub(super) diagnostics: Vec<String>,
}

impl ReportGovernance {
    pub(super) fn load(
        loaded: &LoadedMcpConfig,
        cwd: &Path,
        agent_dir: &Path,
        paths: &McpGovernancePaths,
        error: &McpCommandCallback,
    ) -> Option<Self> {
        let (layers, load_errors) = ConfigLayers::with_paths(cwd, paths);
        let governance = match McpGovernance::from_layers(&layers) {
            Ok(governance) => governance,
            Err(load_error) => {
                error(&format!("Could not load MCP governance: {load_error}"));
                return None;
            }
        };
        // Preserve the JSON shape of legacy global-only configurations without governance rules.
        let show_policy = loaded.servers.iter().any(|entry| {
            entry.override_.is_some()
                || matches!(
                    entry.scope,
                    Some(McpServerScope::Project | McpServerScope::Local)
                )
        }) || layers.layers().iter().any(|layer| {
            let policy = ManagedPolicy::from_value(&layer.value);
            policy.deny_all_mcp_servers
                || !policy.denied_mcp_servers.is_empty()
                || (layer.source.is_policy_source() && policy.allowed_mcp_servers.is_some())
        });
        let diagnostics = governance
            .diagnostics()
            .iter()
            .map(|line| redact_secrets(line).0)
            .chain(
                load_errors
                    .iter()
                    .map(|error| redact_secrets(&error.to_string()).0),
            )
            .collect();
        Some(Self {
            cwd: cwd.to_owned(),
            agent_dir: agent_dir.to_owned(),
            governance,
            show_policy,
            diagnostics,
        })
    }

    pub(super) fn report(
        &self,
        entry: &McpServerEntry,
        config: &Map<String, Value>,
    ) -> ServerReport {
        let decision = governance_decision(&self.governance, entry);
        let project_status = (entry.scope == Some(McpServerScope::Project)).then(|| {
            ProjectApprovalStatus::evaluate(
                entry,
                Some(&self.governance),
                &self.agent_dir,
                &self.cwd,
            )
        });
        let approval = project_status.as_ref().map(|status| match status {
            ProjectApprovalStatus::Approved => "allowed",
            ProjectApprovalStatus::Rejected | ProjectApprovalStatus::PolicyDenied => "denied",
            ProjectApprovalStatus::Pending | ProjectApprovalStatus::GovernanceUnavailable => {
                "pending"
            }
        });
        let display = display_config(config);
        let enabled = entry.config.base().enabled != Some(false);
        let (state, blocked_by) = match (decision.policy, approval, enabled) {
            (McpServerDecision::Denied, _, _) => (
                "blocked",
                Some(redact_connection_error(
                    policy_reason_label(decision.reason.as_ref()).to_owned(),
                    entry,
                    config,
                    &display,
                )),
            ),
            (_, Some("denied"), _) => ("rejected", Some("project approval".to_string())),
            _ if project_status == Some(ProjectApprovalStatus::GovernanceUnavailable) => {
                ("blocked", Some("approval settings unavailable".to_string()))
            }
            (_, _, false) => ("disabled", None),
            (_, Some("pending"), true) => ("pending approval", None),
            _ => ("configured", None),
        };
        ServerReport {
            name: entry.name.clone(),
            scope: scope_string(entry),
            source: entry.source.clone(),
            override_: entry.override_.clone(),
            enabled,
            exposure: entry
                .config
                .base()
                .exposure
                .unwrap_or(kiana_core::mcp_servers::McpExposure::Codemode)
                .as_str()
                .to_string(),
            transport: describe_transport(entry, config),
            config: display,
            state,
            approval,
            policy: (self.show_policy || decision.policy != McpServerDecision::Unspecified)
                .then_some(match decision.policy {
                    McpServerDecision::Allowed => "allowed",
                    McpServerDecision::Denied => "denied",
                    McpServerDecision::Unspecified => "unspecified",
                }),
            blocked_by,
            tools: Vec::new(),
            tool_exposure: None,
            resources: None,
            error: None,
        }
    }
}

pub(super) fn login_denial(
    governance: &McpGovernance,
    entry: &McpServerEntry,
    options: &McpCommandOptions,
) -> Option<String> {
    let decision = governance_decision(governance, entry);
    if decision.policy == McpServerDecision::Denied {
        let reason = blocked_by_policy(policy_reason_label(decision.reason.as_ref()));
        let reason = super::super::diagnostic::safe_diagnostic(entry, reason);
        return Some(format!("MCP server {:?}: {reason}", entry.name));
    }
    (entry.scope == Some(McpServerScope::Project)
        && (ProjectApprovalStatus::evaluate(
            entry,
            Some(governance),
            &options.agent_dir,
            &options.cwd,
        ) != ProjectApprovalStatus::Approved
            || entry.config.base().enabled == Some(false)))
    .then(|| "Project MCP server is unavailable. Review it in the terminal's /mcp panel.".into())
}
