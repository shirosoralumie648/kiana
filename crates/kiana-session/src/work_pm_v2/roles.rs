//! Built-in worker restrictions and output language for governed Work.

use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::{DYNAMIC_BOUNDARY, OutputLanguage, PromptMode};

use crate::agent_definition::{AgentDefinition, AgentDefinitionSource};
use crate::role_charter::{
    RoleCharter, RoleCharterAuthority, RoleCharterError, ValidatedRoleCharter,
    tool_within_charter_mode, validate_role_charter,
};
use crate::subagent::{CanonicalToolId, ToolPermissionSet, stricter_mode};

/// Built-in roles for governed Work with role-specific tool allowlists.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WorkerRole {
    Scout,
    Builder,
    Reviewer,
}

impl WorkerRole {
    /// Returns the tools that this role may request.
    pub const fn tools(self) -> &'static [&'static str] {
        match self {
            Self::Scout => &["read", "grep", "find", "ls", "bash"],
            Self::Builder => &[
                "read",
                "grep",
                "find",
                "ls",
                "edit",
                "write",
                "apply_patch",
                "bash",
            ],
            Self::Reviewer => &["read", "grep", "find", "ls"],
        }
    }

    pub(super) fn validate_charter(
        self,
        charter: &RoleCharter,
        issuer: &str,
        parent: &RoleCharterAuthority,
    ) -> Result<ValidatedRoleCharter, RoleCharterError> {
        if charter.issued_by != issuer {
            return Err(RoleCharterError::IssuerMismatch {
                expected: issuer.to_owned(),
                actual: charter.issued_by.clone(),
            });
        }
        let (role, mode) = match self {
            Self::Scout => ("scout", PermissionMode::ReadOnly),
            Self::Builder => ("builder", PermissionMode::Workspace),
            Self::Reviewer => ("reviewer", PermissionMode::ReadOnly),
        };
        let mut ceiling = restrict_role_tools(parent, mode, self.tools());
        if ceiling.permission_mode == PermissionMode::ReadOnly {
            ceiling.write_scope.clear();
        }
        validate_role_charter(charter, role, PromptMode::AgentPrecision, &ceiling)
    }
}

/// Combine the parent's restrictions with a role's fixed tools and permission mode.
pub fn restrict_role_tools(
    parent: &RoleCharterAuthority,
    role_mode: PermissionMode,
    tools: &[&str],
) -> RoleCharterAuthority {
    let mut ceiling = parent.clone();
    let mode = stricter_mode(parent.permission_mode, role_mode);
    // Use a common narrower mode when the chosen parent mode allows reads
    // that still require approval in the role's mode.
    ceiling.permission_mode = if stricter_mode(role_mode, mode) == mode {
        mode
    } else {
        PermissionMode::ReadOnly
    };
    let role_tools = ToolPermissionSet::from_ids(
        tools
            .iter()
            .map(|name| CanonicalToolId::parse(name))
            .filter(|tool| {
                tool_within_charter_mode(tool, parent.permission_mode, ceiling.permission_mode)
            }),
    );
    ceiling.tools = parent.tools.intersect(&role_tools);
    ceiling
}

/// PM definitions may be constructed before the parent session is known. Bind the inherited
/// language when the runtime renders a built-in Work role for the model.
pub(crate) fn bind_output_language(
    definition: &AgentDefinition,
    prompt: &mut String,
    language: &str,
) {
    if definition.source != AgentDefinitionSource::Builtin
        || !matches!(definition.name.as_str(), "master-pm" | "sub-pm")
    {
        return;
    }
    let Some(boundary) = prompt.find(DYNAMIC_BOUNDARY) else {
        return;
    };
    let open = "\n<output_language>\n";
    let close = "\n</output_language>";
    let Some(start) = prompt[boundary..]
        .find(open)
        .map(|offset| boundary + offset + open.len())
    else {
        return;
    };
    if let Some(end) = prompt[start..].find(close) {
        prompt.replace_range(
            start..start + end,
            &OutputLanguage::from(language).system_rule(),
        );
    }
}
