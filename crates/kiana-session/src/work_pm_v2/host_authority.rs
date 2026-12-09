//! Authority and checkpoint types shared by Work and the local fleet host.

use kiana_agent_core::budget::with_budget;
use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::PromptMode;

use crate::agent_session::AgentSession;
use crate::fleet::registry::RoleDefinition;
use crate::fleet::{FleetAuthority, FleetError, scope};
use crate::role_charter::{
    RoleCharter, RoleCharterAuthority, ValidatedRoleCharter, tool_within_charter_mode,
    validate_role_charter,
};
use crate::subagent::{ToolPattern, ToolPermissionSet, stricter_mode};

pub use kiana_core::storage::workflow_checkpoint::WorkflowCheckpointStore;

/// Snapshot the tools, modes and remaining budgets of an authenticated host session.
pub fn session_authority(session: &AgentSession, issuer: String) -> FleetAuthority {
    let parent = session.subagent_parent_context();
    let tools = ToolPermissionSet::from_ids(
        parent
            .tools
            .canonical_ids()
            .into_iter()
            .filter(|tool| parent.allowed_tools.allows(tool)),
    );
    let permission_mode = parent.permission_mode;
    let write_scope = workspace_scope(permission_mode);
    let budget = session.agent().budget();
    let (max_turns, max_tokens, max_budget_usd) =
        budget.as_ref().map_or((None, None, None), |handle| {
            with_budget(handle, |budget| {
                let limits = budget.config();
                let usage = budget.snapshot();
                (
                    limits.max_turns.map(|cap| {
                        cap.saturating_sub(usage.turns)
                            .try_into()
                            .unwrap_or(u32::MAX)
                    }),
                    limits
                        .max_tokens
                        .map(|cap| cap.saturating_sub(usage.tokens)),
                    limits
                        .max_cost_usd
                        .map(|cap| (cap - usage.cost_usd).max(0.0)),
                )
            })
        });
    FleetAuthority {
        issuer,
        model: parent.model.map_or_else(
            || "inherit".into(),
            |model| format!("{}/{}", model.provider, model.id),
        ),
        thinking: serde_json::to_value(parent.thinking_level.unwrap_or_default())
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "off".into()),
        rules: RoleCharterAuthority {
            tools,
            write_scope,
            permission_mode,
            max_turns,
            max_tokens,
            max_budget_usd,
            verification_checks: Default::default(),
        },
    }
}

fn workspace_scope(mode: PermissionMode) -> Vec<String> {
    if mode == PermissionMode::ReadOnly {
        Vec::new()
    } else {
        vec!["**".into()]
    }
}

/// Validate an edit without launching a worker or reserving a worktree.
/// Fleet applies the same boundaries again when the charter is dispatched.
pub fn validate_host_charter(
    charter: &RoleCharter,
    role: &RoleDefinition,
    parent: &FleetAuthority,
) -> Result<ValidatedRoleCharter, FleetError> {
    if charter.issued_by != parent.issuer {
        return Err(FleetError::Permission(
            "charter issuer does not match the authenticated PM".into(),
        ));
    }
    let mode = match role.id.as_str() {
        "master-pm" => PromptMode::WorkMasterPm,
        "sub-pm" => PromptMode::WorkSubPm,
        "verifier" => PromptMode::IndependentVerifier,
        _ => PromptMode::AgentPrecision,
    };
    let mut ceiling = parent.rules.clone();
    let permission_mode = stricter_mode(ceiling.permission_mode, role.permission_mode);
    ceiling.tools = role_tools(role, &ceiling, permission_mode);
    ceiling.permission_mode = permission_mode;
    if permission_mode == PermissionMode::ReadOnly {
        ceiling.write_scope.clear();
    } else if !role.write_scope.is_empty() {
        scope::validate_scope(&role.write_scope)?;
        if !scope::within(&role.write_scope, &ceiling.write_scope) {
            return Err(FleetError::Permission(
                "role scope exceeds the authenticated PM's scope".into(),
            ));
        }
        ceiling.write_scope.clone_from(&role.write_scope);
    }
    ceiling.max_turns = lower_limit(ceiling.max_turns, role.max_turns);
    ceiling.max_budget_usd = lower_limit(ceiling.max_budget_usd, role.max_budget_usd);
    validate_role_charter(charter, &role.id, mode, &ceiling)
        .map_err(|error| FleetError::Permission(error.to_string()))
}

fn role_tools(
    role: &RoleDefinition,
    parent: &RoleCharterAuthority,
    mode: PermissionMode,
) -> ToolPermissionSet {
    let patterns = |names: &[String]| {
        names
            .iter()
            .cloned()
            .map(ToolPattern::new)
            .collect::<Vec<_>>()
    };
    let allowed = role.tools.as_deref().map(patterns);
    let denied = patterns(&role.disallowed_tools);
    ToolPermissionSet::from_ids(
        parent
            .tools
            .ids()
            .into_iter()
            .flatten()
            .filter(|tool| {
                let name = tool.raw_name();
                allowed.as_ref().is_none_or(|patterns| {
                    patterns.iter().any(|pattern| pattern.matches(tool, &name))
                }) && !denied.iter().any(|pattern| pattern.matches(tool, &name))
                    && tool_within_charter_mode(tool, parent.permission_mode, mode)
            })
            .cloned(),
    )
}

fn lower_limit<T: PartialOrd>(parent: Option<T>, role: Option<T>) -> Option<T> {
    match (parent, role) {
        (Some(parent), Some(role)) if parent < role => Some(parent),
        (parent, role) => role.or(parent),
    }
}
