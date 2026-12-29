//! Project MCP review. The approved identity comes from the effective configuration.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use kiana_config::{McpApprovalState, McpGovernance, McpServerDecision};
use serde_json::{Value, json};

use super::approval_store::{ApprovalStore, StoredDecision};
use super::config::{McpServerEntry, config_to_value};
use super::index::governance_decision;

pub(super) type Fingerprint = BTreeMap<String, String>;

pub(super) fn fingerprint(entry: &McpServerEntry) -> Fingerprint {
    const FIELDS: &[&str] = &[
        "type",
        "command",
        "args",
        "cwd",
        "url",
        "env",
        "headers",
        "oauth",
        "auth",
        "enabled",
        "exposure",
        "toolExposure",
        "writeContracts",
    ];
    let mut config = config_to_value(&entry.config);
    let mut fields: Fingerprint = FIELDS
        .iter()
        .filter_map(|field| {
            config
                .remove(*field)
                .map(|value| ((*field).to_owned(), digest(&value)))
        })
        .collect();
    if !config.is_empty() {
        fields.insert("other".into(), digest(&Value::Object(config)));
    }
    fields.insert(
        "source".into(),
        digest(&json!([entry.source, entry.override_])),
    );
    fields
}

fn digest(value: &Value) -> String {
    kiana_ai::model_catalog::sha256_hex(&kiana_json::stringify_canonical_lexical(value))
}

pub(super) fn stored_decision(
    entry: &McpServerEntry,
    agent_dir: &Path,
    cwd: &Path,
) -> io::Result<StoredDecision> {
    ApprovalStore::new(agent_dir, cwd)?.decision(&entry.name, &fingerprint(entry))
}

/// Retained by live project connections so another session's revocation blocks new requests.
pub(super) struct ProjectAccess {
    cwd: PathBuf,
    store: ApprovalStore,
    fingerprint: Fingerprint,
}

impl ProjectAccess {
    pub(super) fn new(entry: &McpServerEntry, agent_dir: &Path, cwd: &Path) -> io::Result<Self> {
        Ok(Self {
            cwd: cwd.to_owned(),
            store: ApprovalStore::new(agent_dir, cwd)?,
            fingerprint: fingerprint(entry),
        })
    }

    pub(super) fn allowed(&self, name: &str) -> bool {
        self.cwd
            .canonicalize()
            .is_ok_and(|project| project == self.store.project())
            && self
                .store
                .decision(name, &self.fingerprint)
                .is_ok_and(|decision| decision.approved)
    }
}

/// The connection gate for a project server, including policy precedence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectApprovalStatus {
    Approved,
    Pending,
    Rejected,
    PolicyDenied,
    GovernanceUnavailable,
}

impl ProjectApprovalStatus {
    pub(super) fn evaluate(
        entry: &McpServerEntry,
        governance: Option<&McpGovernance>,
        agent_dir: &Path,
        cwd: &Path,
    ) -> Self {
        let Some(governance) = governance else {
            return Self::GovernanceUnavailable;
        };
        let decision = governance_decision(governance, entry);
        if decision.policy == McpServerDecision::Denied {
            return Self::PolicyDenied;
        }
        if decision.approval == McpApprovalState::Rejected {
            return Self::Rejected;
        }
        match stored_decision(entry, agent_dir, cwd) {
            Ok(decision) if decision.approved => Self::Approved,
            Ok(_) => Self::Pending,
            Err(_) => Self::GovernanceUnavailable,
        }
    }

    /// A status that takes precedence over connection state in the manager.
    pub fn describe_state(&self) -> Option<&'static str> {
        match self {
            Self::Approved => None,
            Self::Pending => Some("pending approval"),
            Self::Rejected => Some("rejected"),
            Self::PolicyDenied => Some("blocked by policy"),
            Self::GovernanceUnavailable => Some("approval settings unavailable"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::mcp::approval_store::StoreChoice;
    use crate::builtins::mcp::config::McpServerScope;
    use crate::builtins::mcp::diagnostic::review_transport;
    use kiana_config::McpGovernancePaths;
    use kiana_core::mcp_servers::validate_mcp_server_config;
    use std::fs;

    fn entry(raw: Value) -> McpServerEntry {
        McpServerEntry {
            name: "probe".into(),
            config: validate_mcp_server_config("probe", &raw).unwrap(),
            source: ".kiana/mcp.json".into(),
            scope: Some(McpServerScope::Project),
            override_: None,
        }
    }

    #[test]
    fn approvals_bind_project_and_effective_configuration_without_importing_legacy_grants() {
        use ProjectApprovalStatus::{Approved, Pending, PolicyDenied, Rejected};
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().join("project");
        let sibling = root.path().join("sibling");
        let agent = root.path().join("agent");
        let system = root.path().join("system");
        fs::create_dir(&cwd).unwrap();
        fs::create_dir(&sibling).unwrap();
        fs::create_dir(&agent).unwrap();
        fs::create_dir(&system).unwrap();
        let paths = McpGovernancePaths {
            system_dir: system.clone(),
            managed_settings: system.join("managed-settings.json"),
            enterprise_settings: system.join("enterprise-settings.json"),
            user_settings: agent.join("settings.json"),
        };
        let legacy = br#"{"permissions":{"enabledMcpjsonServers":["probe"],"enableAllProjectMcpServers":true}}"#;
        fs::write(&paths.user_settings, legacy).unwrap();
        let first =
            entry(json!({"command":"test-probe","args":["one"],"env":{"MY_PASSWORD":"fixture-a"}}));
        let changed =
            entry(json!({"command":"test-probe","args":["two"],"env":{"MY_PASSWORD":"fixture-b"}}));
        let evaluate = |entry: &McpServerEntry, project: &Path| {
            let policy = McpGovernance::load_with_paths(project, &paths).unwrap();
            ProjectApprovalStatus::evaluate(entry, Some(&policy), &agent, project)
        };

        assert_eq!(evaluate(&first, &cwd), Pending);
        let store = ApprovalStore::new(&agent, &cwd).unwrap();
        store
            .record("probe", &fingerprint(&first), StoreChoice::Approve)
            .unwrap();
        assert_eq!(fs::read(&paths.user_settings).unwrap(), legacy.as_slice());
        assert_eq!(evaluate(&first, &cwd), Approved);
        let live_connection = ProjectAccess::new(&first, &agent, &cwd).unwrap();
        assert!(live_connection.allowed("probe"));
        assert_eq!(evaluate(&first, &sibling), Pending);
        assert_eq!(evaluate(&changed, &cwd), Pending);
        let decision = stored_decision(&changed, &agent, &cwd).unwrap();
        assert_eq!(decision.changed_fields, ["args", "env"]);

        fs::write(
            &paths.user_settings,
            br#"{"permissions":{"disabledMcpjsonServers":["probe"]}}"#,
        )
        .unwrap();
        assert_eq!(evaluate(&first, &cwd), Rejected);
        fs::write(
            &paths.managed_settings,
            br#"{"deniedMcpServers":[{"serverName":"probe"}]}"#,
        )
        .unwrap();
        assert_eq!(evaluate(&first, &cwd), PolicyDenied);
        fs::remove_file(&paths.managed_settings).unwrap();
        fs::write(&paths.user_settings, legacy).unwrap();

        store
            .record("probe", &fingerprint(&first), StoreChoice::Revoke)
            .unwrap();
        assert!(!live_connection.allowed("probe"));
        assert_eq!(evaluate(&first, &cwd), Pending);
        store
            .record("probe", &fingerprint(&changed), StoreChoice::Suppress)
            .unwrap();
        assert_eq!(evaluate(&changed, &cwd), Pending);
        assert!(stored_decision(&changed, &agent, &cwd).unwrap().suppressed);
        assert!(!stored_decision(&first, &agent, &cwd).unwrap().suppressed);
    }

    #[test]
    fn project_review_preserves_argument_boundaries_and_redacts_url_credentials() {
        let entry = entry(json!({"command":"fixture","args":[
            "value with spaces",
            "--endpoint=https://alice:plainpass@example.test/mcp?key=plainvalue#private-fragment",
            "https://bob:secondpass@example.test/other?secret=secondvalue",
            "--token", "fixture-token"
        ]}));
        let rendered: Vec<String> = serde_json::from_str(&review_transport(&entry)).unwrap();
        assert_eq!(
            rendered,
            [
                "fixture",
                "value with spaces",
                "--endpoint=https://example.test/mcp",
                "https://example.test/other",
                "--token",
                "***",
            ]
        );
    }
}
