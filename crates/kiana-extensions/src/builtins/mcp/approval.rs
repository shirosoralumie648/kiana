//! Approval of project-defined MCP servers and persistence of the user's choice.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use kiana_config::atomic_file::{AtomicWriteMode, acquire_lock_sync_with_retry, write_atomic};
use kiana_config::settings::permissions::local_settings_path;
use kiana_config::{McpApprovalState, McpGovernance, McpGovernancePaths, McpServerDecision};
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::ExtensionContextApi;
use kiana_ext_api::ui::ExtensionUIDialogOptions;
use serde_json::{Value, json};

use super::config::{McpServerConfig, McpServerEntry, McpServerScope};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectApprovalChoice {
    Approve,
    ApproveAll,
    Reject,
    Dismiss,
}

pub(super) const APPROVAL_OPTIONS: [(&str, ProjectApprovalChoice); 3] = [
    ("Approve", ProjectApprovalChoice::Approve),
    ("Approve all", ProjectApprovalChoice::ApproveAll),
    ("Reject", ProjectApprovalChoice::Reject),
];

pub(super) fn approval_choice(label: Option<&str>) -> ProjectApprovalChoice {
    APPROVAL_OPTIONS
        .iter()
        .find_map(|&(text, choice)| (label == Some(text)).then_some(choice))
        .unwrap_or(ProjectApprovalChoice::Dismiss)
}

pub trait ApprovalPrompt {
    fn has_ui(&self) -> bool;
    fn ask(&mut self, server: &str) -> LocalBoxFuture<'_, ProjectApprovalChoice>;
}

pub struct ContextApprovalPrompt(pub Arc<dyn ExtensionContextApi>);

impl ApprovalPrompt for ContextApprovalPrompt {
    fn has_ui(&self) -> bool {
        self.0.has_ui()
    }

    fn ask(&mut self, server: &str) -> LocalBoxFuture<'_, ProjectApprovalChoice> {
        let title = format!("Allow project MCP server \"{server}\" to connect?");
        Box::pin(async move {
            let options = APPROVAL_OPTIONS.map(|(text, _)| text.to_owned());
            let opts = ExtensionUIDialogOptions {
                signal: self.0.signal(),
                ..Default::default()
            };
            let selection = self.0.ui().select(&title, &options, Some(opts)).await;
            approval_choice(selection.as_deref())
        })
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
    pub fn from_governance(entry: &McpServerEntry, governance: Option<&McpGovernance>) -> Self {
        let Some(governance) = governance else {
            return Self::GovernanceUnavailable;
        };
        let decision = match &entry.config {
            McpServerConfig::Stdio(config) => {
                let command: Vec<_> = std::iter::once(config.command.clone())
                    .chain(config.args.iter().flatten().cloned())
                    .collect();
                governance.decision(&entry.name, Some(&command), None)
            }
            McpServerConfig::Http(config) => {
                governance.decision(&entry.name, None, Some(&config.url))
            }
        };
        if decision.policy == McpServerDecision::Denied {
            return Self::PolicyDenied;
        }
        match decision.approval {
            McpApprovalState::Approved => Self::Approved,
            McpApprovalState::Pending => Self::Pending,
            McpApprovalState::Rejected => Self::Rejected,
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

/// Visit pending project servers in order. Reload governance after each saved choice so an
/// approval applies only if it is effective, and Approve all skips the remaining prompts.
pub async fn run_project_approvals(
    prompt: &mut dyn ApprovalPrompt,
    cwd: &Path,
    paths: &McpGovernancePaths,
    governance: &mut McpGovernance,
    servers: &[McpServerEntry],
    mut log: impl FnMut(&str),
) -> Result<(), String> {
    let has_ui = prompt.has_ui();
    for server in servers {
        if server.scope != Some(McpServerScope::Project)
            || ProjectApprovalStatus::from_governance(server, Some(governance))
                != ProjectApprovalStatus::Pending
        {
            continue;
        }
        if !has_ui {
            log(&format!(
                "mcp: server \"{}\" pending approval (non-interactive)",
                server.name
            ));
            continue;
        }
        let choice = prompt.ask(&server.name).await;
        if choice != ProjectApprovalChoice::Dismiss {
            let path = local_settings_path(cwd);
            write_project_approval(&path, &server.name, choice)
                .map_err(|error| format!("Could not update {}: {error}", path.display()))?;
            *governance = McpGovernance::load_with_paths(cwd, paths)
                .map_err(|error| format!("Could not reload MCP governance: {error}"))?;
        }
    }
    Ok(())
}

pub(super) fn write_project_approval(
    path: &Path,
    server: &str,
    choice: ProjectApprovalChoice,
) -> io::Result<()> {
    let key = match choice {
        ProjectApprovalChoice::Approve => "enabledMcpjsonServers",
        ProjectApprovalChoice::ApproveAll => "enableAllProjectMcpServers",
        ProjectApprovalChoice::Reject => "disabledMcpjsonServers",
        ProjectApprovalChoice::Dismiss => return Ok(()),
    };
    // Use the same lock as other settings writers. The general permissions writer forces
    // 0600 on existing local files, so use the atomic writer's preserve-or-private mode here.
    let parent = path
        .parent()
        .expect("local settings have a parent directory");
    check_settings_path(parent, true)?;
    fs::create_dir_all(parent)?;
    let _lock = acquire_lock_sync_with_retry(path).map_err(io::Error::other)?;
    check_settings_path(parent, true)?;
    check_settings_path(path, false)?;
    let mut root: Value = match fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => serde_json::from_str(&text)?,
        Ok(_) => json!({}),
        Err(error) if error.kind() == io::ErrorKind::NotFound => json!({}),
        Err(error) => return Err(error),
    };
    let permissions = root
        .as_object_mut()
        .ok_or_else(|| invalid_settings("settings must be a JSON object"))?
        .entry("permissions")
        .or_insert(Value::Null);
    if permissions.is_null() {
        *permissions = json!({});
    }
    let permissions = permissions
        .as_object_mut()
        .ok_or_else(|| invalid_settings("permissions must be a JSON object"))?;
    if choice == ProjectApprovalChoice::ApproveAll {
        if permissions.get(key) == Some(&Value::Bool(true)) {
            return Ok(());
        }
        permissions.insert(key.to_owned(), Value::Bool(true));
    } else {
        let names = permissions.entry(key).or_insert(Value::Null);
        if names.is_null() {
            *names = json!([]);
        }
        let names = names
            .as_array_mut()
            .ok_or_else(|| invalid_settings(format!("permissions.{key} must be an array")))?;
        if names.iter().any(|name| name.as_str() == Some(server)) {
            return Ok(());
        }
        names.push(Value::String(server.to_owned()));
    }
    let text = kiana_json::js_object::stringify_pretty(&root, 2);
    kiana_config::settings::watch::mark_internal_write(path);
    write_atomic(path, text.as_bytes(), AtomicWriteMode::PreserveOrPrivate)
}

fn invalid_settings(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn check_settings_path(path: &Path, directory: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if directory && metadata.is_dir() => Ok(()),
        Ok(metadata) if !directory && metadata.is_file() && !metadata.permissions().readonly() => {
            Ok(())
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("Refusing to edit local settings through {}", path.display()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
