use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::PromptMode;

use crate::agent_definition::{AgentEffort, AgentModel};
use crate::role_charter::{RoleCharterAuthority, tool_within_charter_mode, validate_role_charter};
use crate::subagent::{CanonicalToolId, ToolPattern, ToolPermissionSet, stricter_mode};

use super::registry::RoleDefinition;
use super::scope::{validate_scope, within};
use super::{AgentConfiguration, AgentPatch, FleetAuthority, FleetError, SpawnRequest};

pub(super) struct PreparedRole {
    pub config: AgentConfiguration,
    pub ceiling: RoleCharterAuthority,
}

pub(super) fn prepare_role(
    role: &RoleDefinition,
    parent: &FleetAuthority,
    request: &SpawnRequest,
) -> Result<PreparedRole, FleetError> {
    validate_scope(&parent.rules.write_scope)?;
    validate_scope(&role.write_scope)?;
    let permission_mode = stricter_mode(parent.rules.permission_mode, role.permission_mode);
    let role_scope = if permission_mode == PermissionMode::ReadOnly {
        Vec::new()
    } else if role.write_scope.is_empty() {
        parent.rules.write_scope.clone()
    } else if within(&role.write_scope, &parent.rules.write_scope) {
        role.write_scope.clone()
    } else {
        return Err(FleetError::Permission(
            "role scope exceeds parent's scope".into(),
        ));
    };
    let mut ceiling = RoleCharterAuthority {
        tools: role_tools(
            role,
            &parent.rules.tools,
            parent.rules.permission_mode,
            permission_mode,
        )?,
        write_scope: role_scope,
        permission_mode,
        max_turns: minimum(role.max_turns, parent.rules.max_turns),
        max_tokens: parent.rules.max_tokens,
        max_budget_usd: minimum(role.max_budget_usd, parent.rules.max_budget_usd),
        verification_checks: parent.rules.verification_checks.clone(),
    };
    let mut model = if role.model == "inherit" {
        parent.model.clone()
    } else {
        role.model.clone()
    };
    let mut thinking = role
        .thinking
        .clone()
        .unwrap_or_else(|| parent.thinking.clone());
    let mut charter_prompt = None;
    let mut default_scope = role.write_scope.clone();
    if let Some(charter) = &request.charter {
        if charter.issued_by != parent.issuer {
            return Err(FleetError::Permission(
                "charter issuer does not match the caller".into(),
            ));
        }
        let mode = if role.id == "verifier" {
            PromptMode::IndependentVerifier
        } else {
            PromptMode::AgentPrecision
        };
        let validated = validate_role_charter(charter, &role.id, mode, &ceiling)
            .map_err(|err| FleetError::Permission(err.to_string()))?;
        ceiling = validated.authority().clone();
        if let Some(AgentModel::Named(name)) = validated.model() {
            model = name.clone();
        } else if validated.model().is_some() {
            model = parent.model.clone();
        }
        if let Some(effort) = validated.thinking() {
            thinking = effort_name(effort)?;
        }
        if let Some(scope) = &charter.overrides.write_scope {
            default_scope = scope.clone();
        }
        charter_prompt = Some(validated.prompt_text().to_owned());
    }
    if ceiling.permission_mode == PermissionMode::ReadOnly {
        default_scope.clear();
    }
    let config = AgentConfiguration {
        role: role.id.clone(),
        model,
        thinking,
        harness: role.harness,
        permission_mode: ceiling.permission_mode,
        tools: ceiling
            .tools
            .ids()
            .expect("roles have an explicit tool universe")
            .iter()
            .map(CanonicalToolId::raw_name)
            .collect(),
        write_scope: default_scope,
        max_budget_usd: ceiling.max_budget_usd,
        max_turns: ceiling.max_turns,
        max_tokens: ceiling.max_tokens,
        skills: role.skills.clone(),
        instructions: role.body.clone(),
        charter_prompt,
        additional_constraints: Vec::new(),
    };
    let config = apply(&config, &request.overrides, &ceiling, &parent.model)?;
    Ok(PreparedRole { config, ceiling })
}

pub(super) fn apply(
    config: &AgentConfiguration,
    patch: &AgentPatch,
    ceiling: &RoleCharterAuthority,
    inherited_model: &str,
) -> Result<AgentConfiguration, FleetError> {
    let mut config = config.clone();
    if let Some(model) = &patch.model {
        config.model = if model == "inherit" {
            inherited_model.to_owned()
        } else {
            model.clone()
        };
    }
    if config.model.trim().is_empty() {
        return Err(FleetError::Invalid("model must be specified".into()));
    }
    if let Some(thinking) = &patch.thinking {
        config.thinking = thinking.clone();
    }
    if !matches!(
        config.thinking.as_str(),
        "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
    ) {
        return Err(FleetError::Invalid(format!(
            "unknown thinking level {:?}",
            config.thinking
        )));
    }
    if let Some(scope) = &patch.write_scope {
        config.write_scope = scope.clone();
    }
    validate_scope(&config.write_scope)?;
    if !within(&config.write_scope, &ceiling.write_scope) {
        return Err(FleetError::Permission(
            "agent write scope exceeds its authority".into(),
        ));
    }
    if let Some(budget) = patch.max_budget_usd {
        config.max_budget_usd = Some(budget);
    }
    if config
        .max_budget_usd
        .is_some_and(|budget| !budget.is_finite() || budget < 0.0)
    {
        return Err(FleetError::Invalid(
            "agent budget must be finite and nonnegative".into(),
        ));
    }
    if wider_budget(config.max_budget_usd, ceiling.max_budget_usd) {
        return Err(FleetError::Permission(
            "agent budget exceeds its authority".into(),
        ));
    }
    if config.role == "verifier" && !patch.additional_constraints.is_empty() {
        return Err(FleetError::Permission(
            "verifier instructions are locked".into(),
        ));
    }
    if patch
        .additional_constraints
        .iter()
        .any(|entry| entry.trim().is_empty())
    {
        return Err(FleetError::Invalid(
            "agent constraint must not be empty".into(),
        ));
    }
    config
        .additional_constraints
        .extend(patch.additional_constraints.clone());
    Ok(config)
}

pub(super) fn widens(candidate: &AgentConfiguration, current: &AgentConfiguration) -> bool {
    let candidate_tools = candidate
        .tools
        .iter()
        .map(|name| CanonicalToolId::parse(name));
    let current_tools = current
        .tools
        .iter()
        .map(|name| CanonicalToolId::parse(name));
    !within(&candidate.write_scope, &current.write_scope)
        || wider_budget(candidate.max_budget_usd, current.max_budget_usd)
        || wider_budget(candidate.max_tokens, current.max_tokens)
        || wider_budget(candidate.max_turns, current.max_turns)
        || !ToolPermissionSet::from_ids(candidate_tools)
            .is_subset_of(&ToolPermissionSet::from_ids(current_tools))
        || stricter_mode(current.permission_mode, candidate.permission_mode)
            != candidate.permission_mode
}

pub(super) fn agent_authority(
    config: &AgentConfiguration,
    verification_checks: &RoleCharterAuthority,
) -> RoleCharterAuthority {
    RoleCharterAuthority {
        tools: ToolPermissionSet::from_ids(
            config.tools.iter().map(|tool| CanonicalToolId::parse(tool)),
        ),
        write_scope: config.write_scope.clone(),
        permission_mode: config.permission_mode,
        max_turns: config.max_turns,
        max_tokens: config.max_tokens,
        max_budget_usd: config.max_budget_usd,
        verification_checks: verification_checks.verification_checks.clone(),
    }
}

fn role_tools(
    role: &RoleDefinition,
    parent: &ToolPermissionSet,
    parent_mode: PermissionMode,
    mode: PermissionMode,
) -> Result<ToolPermissionSet, FleetError> {
    let allowed = role.tools.as_ref().map(|tools| {
        tools
            .iter()
            .cloned()
            .map(ToolPattern::new)
            .collect::<Vec<_>>()
    });
    let denied = role
        .disallowed_tools
        .iter()
        .cloned()
        .map(ToolPattern::new)
        .collect::<Vec<_>>();
    let universe = if let Some(parent) = parent.ids() {
        parent.iter().cloned().collect::<Vec<_>>()
    } else {
        role.tools
            .as_ref()
            .filter(|tools| tools.iter().all(|name| !name.contains('*')))
            .ok_or_else(|| {
                FleetError::Invalid("host must provide an explicit tool universe".into())
            })?
            .iter()
            .map(|name| CanonicalToolId::parse(name))
            .collect()
    };
    Ok(ToolPermissionSet::from_ids(universe.into_iter().filter(
        |tool| {
            let raw = tool.raw_name();
            allowed
                .as_ref()
                .is_none_or(|allowed| allowed.iter().any(|pattern| pattern.matches(tool, &raw)))
                && !denied.iter().any(|pattern| pattern.matches(tool, &raw))
                && tool_within_charter_mode(tool, parent_mode, mode)
        },
    )))
}

fn wider_budget<T: PartialOrd>(candidate: Option<T>, limit: Option<T>) -> bool {
    limit.is_some_and(|limit| candidate.is_none_or(|candidate| candidate > limit))
}

fn minimum<T: PartialOrd>(first: Option<T>, second: Option<T>) -> Option<T> {
    match (first, second) {
        (Some(first), Some(second)) if second < first => Some(second),
        (first, second) => first.or(second),
    }
}

fn effort_name(effort: AgentEffort) -> Result<String, FleetError> {
    let name = match effort {
        AgentEffort::Low => "low",
        AgentEffort::Medium => "medium",
        AgentEffort::High => "high",
        AgentEffort::XHigh => "xhigh",
        AgentEffort::Max => "max",
        AgentEffort::Tokens(_) => {
            return Err(FleetError::Invalid(
                "fleet thinking requires a named level".into(),
            ));
        }
    };
    Ok(name.to_owned())
}
