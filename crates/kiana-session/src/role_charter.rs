//! Validate a delegated role assignment against trusted host authority before rendering it.

use std::collections::BTreeSet;

use kiana_ai::utils::estimate::estimate_text_tokens;
use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::PromptMode;
use serde::{Deserialize, Serialize};

use crate::agent_definition::{AgentEffort, AgentModel};
use crate::subagent::{CanonicalToolId, ToolNamespace, ToolPermissionSet, stricter_mode};

/// Maximum estimated tokens for the complete serialized charter.
pub const MAX_ROLE_CHARTER_TOKENS: u64 = 400;

/// Assignment artifacts and checks. For a verifier, checks are frozen acceptance IDs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleCharterDeliverable {
    pub artifacts: Vec<String>,
    pub required_checks: Vec<String>,
}

/// Optional overrides applied inside the selected role and its parent's authority.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleCharterOverrides {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_scope: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_budget_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
}

/// The six assignment fields, issuer metadata, and optional overrides from a PM.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleCharter {
    pub charter_id: String,
    pub issued_by: String,
    pub base_template: String,
    pub domain_expertise: String,
    pub mission: String,
    pub project_standards: Vec<String>,
    pub watch_outs: Vec<String>,
    pub frozen_interfaces: Vec<String>,
    pub deliverable_and_checks: RoleCharterDeliverable,
    #[serde(default)]
    pub overrides: RoleCharterOverrides,
}

/// A host-supplied ceiling after applying the parent and role template restrictions.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleCharterAuthority {
    pub tools: ToolPermissionSet,
    /// Exact repository-relative paths, terminal `/**` subtrees, or `**` for the whole repository.
    pub write_scope: Vec<String>,
    pub permission_mode: PermissionMode,
    pub max_turns: Option<u32>,
    pub max_tokens: Option<u64>,
    pub max_budget_usd: Option<f64>,
    /// IDs from the host's frozen acceptance contract, never from the charter author.
    pub verification_checks: BTreeSet<String>,
}

/// A charter approved for its target role. Only validation can produce this value.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedRoleCharter {
    prompt_text: String,
    estimated_tokens: u64,
    authority: RoleCharterAuthority,
    model: Option<AgentModel>,
    thinking: Option<AgentEffort>,
}

impl ValidatedRoleCharter {
    /// Data to place below the system prompt's dynamic boundary.
    pub fn prompt_text(&self) -> &str {
        &self.prompt_text
    }

    pub fn estimated_tokens(&self) -> u64 {
        self.estimated_tokens
    }

    pub fn authority(&self) -> &RoleCharterAuthority {
        &self.authority
    }

    /// Test an exact repository-relative path against the validated write scope.
    /// Filesystem dispatch must also enforce the permission mode and resolved worktree boundary.
    pub fn write_scope_contains(&self, path: &str) -> bool {
        let Ok(candidate) = ScopeEntry::parse(path) else {
            return false;
        };
        !candidate.subtree
            && self
                .authority
                .write_scope
                .iter()
                .any(|entry| ScopeEntry::parse(entry).is_ok_and(|entry| entry.covers(&candidate)))
    }

    pub fn model(&self) -> Option<&AgentModel> {
        self.model.as_ref()
    }

    pub fn thinking(&self) -> Option<AgentEffort> {
        self.thinking
    }
}

/// Typed rejections for dispatch and UI.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoleCharterError {
    #[error("charter base template {actual:?} does not match dispatch target {expected:?}")]
    BaseTemplateMismatch { expected: String, actual: String },
    #[error("the Master PM cannot receive a role charter")]
    MasterPmLocked,
    #[error("the authenticated caller may not issue a charter for this role")]
    UnauthorizedIssuer,
    #[error("charter issuer {actual:?} does not match the authenticated issuer {expected:?}")]
    IssuerMismatch { expected: String, actual: String },
    #[error("invalid role charter field {field}")]
    InvalidField { field: &'static str },
    #[error("could not serialize the role charter")]
    Serialization,
    #[error("role charter estimates {estimated} tokens, above the {limit}-token limit")]
    TokenLimitExceeded { estimated: u64, limit: u64 },
    #[error("tool {tool:?} is not an exact tool in the allowed set")]
    ToolEscalation { tool: String },
    #[error("invalid role charter write scope {path:?}")]
    InvalidWriteScope { path: String },
    #[error("write scope {path:?} exceeds the parent scope")]
    WriteScopeEscalation { path: String },
    #[error("permission mode {requested} exceeds the parent mode {allowed}")]
    PermissionEscalation {
        requested: PermissionMode,
        allowed: PermissionMode,
    },
    #[error("role charter budget {field} exceeds the parent budget")]
    BudgetEscalation { field: &'static str },
    #[error("independent verifier charters cannot set {field}")]
    VerifierLocked { field: &'static str },
    #[error("verification check {check:?} is not an approved acceptance ID")]
    UnapprovedVerificationCheck { check: String },
}

/// Validate the full charter and return the prompt data and authority for dispatch.
/// The host supplies `base_template`, `mode`, and `parent` from the dispatch target and
/// binds `issued_by` to the authenticated PM, as the Work PM dispatch preparation does.
pub fn validate_role_charter(
    charter: &RoleCharter,
    base_template: &str,
    mode: PromptMode,
    parent: &RoleCharterAuthority,
) -> Result<ValidatedRoleCharter, RoleCharterError> {
    if charter.base_template != base_template {
        return Err(RoleCharterError::BaseTemplateMismatch {
            expected: base_template.to_owned(),
            actual: charter.base_template.clone(),
        });
    }
    if mode == PromptMode::WorkMasterPm {
        return Err(RoleCharterError::MasterPmLocked);
    }
    for (field, value) in [
        ("charter_id", charter.charter_id.as_str()),
        ("issued_by", charter.issued_by.as_str()),
        ("base_template", base_template),
    ] {
        if !is_identifier(value) {
            return Err(RoleCharterError::InvalidField { field });
        }
    }
    let verifier = mode == PromptMode::IndependentVerifier || base_template == "verifier";
    if verifier {
        validate_verifier(charter, parent)?;
    } else {
        validate_assignment(charter)?;
    }
    let authority = narrow_authority(&charter.overrides, parent, mode, verifier)?;
    let model = charter.overrides.model.as_deref().map(AgentModel::parse);
    let thinking = charter
        .overrides
        .thinking
        .as_deref()
        .map(parse_thinking)
        .transpose()?;
    let wire = serde_json::to_value(charter).map_err(|_| RoleCharterError::Serialization)?;
    let serialized = kiana_json::stringify_native(&wire);
    let estimated_tokens = estimate_text_tokens(&serialized);
    if estimated_tokens > MAX_ROLE_CHARTER_TOKENS {
        return Err(RoleCharterError::TokenLimitExceeded {
            estimated: estimated_tokens,
            limit: MAX_ROLE_CHARTER_TOKENS,
        });
    }
    let prompt_text = if verifier {
        if charter.deliverable_and_checks.required_checks.is_empty() {
            String::new()
        } else {
            kiana_json::stringify_native(&serde_json::json!({
                "acceptance_check_ids": charter.deliverable_and_checks.required_checks
            }))
        }
    } else {
        serialized
    };
    Ok(ValidatedRoleCharter {
        prompt_text,
        estimated_tokens,
        authority,
        model,
        thinking,
    })
}

fn validate_assignment(charter: &RoleCharter) -> Result<(), RoleCharterError> {
    for (field, value) in [
        ("domain_expertise", Some(charter.domain_expertise.as_str())),
        ("mission", Some(charter.mission.as_str())),
        ("overrides.model", charter.overrides.model.as_deref()),
    ] {
        if value.is_some_and(|value| value.trim().is_empty()) {
            return Err(RoleCharterError::InvalidField { field });
        }
    }
    for (field, entries) in [
        ("project_standards", &charter.project_standards),
        ("watch_outs", &charter.watch_outs),
        ("frozen_interfaces", &charter.frozen_interfaces),
        (
            "deliverable_and_checks.artifacts",
            &charter.deliverable_and_checks.artifacts,
        ),
        (
            "deliverable_and_checks.required_checks",
            &charter.deliverable_and_checks.required_checks,
        ),
    ] {
        if entries.iter().any(|entry| entry.trim().is_empty()) {
            return Err(RoleCharterError::InvalidField { field });
        }
    }
    Ok(())
}

fn validate_verifier(
    charter: &RoleCharter,
    parent: &RoleCharterAuthority,
) -> Result<(), RoleCharterError> {
    for (field, empty) in [
        ("domain_expertise", charter.domain_expertise.is_empty()),
        ("mission", charter.mission.is_empty()),
        ("project_standards", charter.project_standards.is_empty()),
        ("watch_outs", charter.watch_outs.is_empty()),
        ("frozen_interfaces", charter.frozen_interfaces.is_empty()),
        (
            "deliverable_and_checks.artifacts",
            charter.deliverable_and_checks.artifacts.is_empty(),
        ),
        (
            "overrides",
            charter.overrides == RoleCharterOverrides::default(),
        ),
    ] {
        if !empty {
            return Err(RoleCharterError::VerifierLocked { field });
        }
    }
    for check in &charter.deliverable_and_checks.required_checks {
        if !is_identifier(check) || !parent.verification_checks.contains(check) {
            return Err(RoleCharterError::UnapprovedVerificationCheck {
                check: check.clone(),
            });
        }
    }
    Ok(())
}

fn is_identifier(value: &str) -> bool {
    value.starts_with(|character: char| character.is_ascii_alphanumeric())
        && value.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | ':')
        })
}

fn narrow_authority(
    overrides: &RoleCharterOverrides,
    parent: &RoleCharterAuthority,
    mode: PromptMode,
    verifier: bool,
) -> Result<RoleCharterAuthority, RoleCharterError> {
    let permission_mode = overrides.permission_mode.unwrap_or(parent.permission_mode);
    if stricter_mode(parent.permission_mode, permission_mode) != permission_mode {
        return Err(RoleCharterError::PermissionEscalation {
            requested: permission_mode,
            allowed: parent.permission_mode,
        });
    }
    let mut tools = match &overrides.tools {
        Some(requested) => narrow_tools(requested, &parent.tools)?,
        None => parent.tools.clone(),
    };
    let mut write_scope =
        narrow_write_scope(overrides.write_scope.as_deref(), &parent.write_scope)?;
    let permission_mode = if verifier {
        let allowed = [
            "read",
            "grep",
            "find",
            "ls",
            "run_verification",
            "record_verdict",
        ];
        tools = tools.intersect(&ToolPermissionSet::from_ids(
            allowed.into_iter().map(CanonicalToolId::parse),
        ));
        PermissionMode::ReadOnly
    } else {
        permission_mode
    };
    if permission_mode == PermissionMode::ReadOnly
        && !matches!(
            parent.permission_mode,
            PermissionMode::ReadOnly | PermissionMode::BypassPermissions
        )
    {
        let ids = tools.ids().ok_or(RoleCharterError::InvalidField {
            field: "parent.tools",
        })?;
        let allowed = |tool: &CanonicalToolId| {
            tool_within_charter_mode(tool, parent.permission_mode, permission_mode)
        };
        if overrides.tools.is_some()
            && let Some(tool) = ids.iter().find(|tool| !allowed(tool))
        {
            return Err(RoleCharterError::ToolEscalation {
                tool: tool.raw_name(),
            });
        }
        tools = ToolPermissionSet::from_ids(ids.iter().filter(|tool| allowed(tool)).cloned());
    }
    if (mode != PromptMode::WorkSubPm && permission_mode == PermissionMode::ReadOnly) || verifier {
        if let Some(path) = overrides
            .write_scope
            .as_ref()
            .and_then(|scope| scope.first())
        {
            return Err(RoleCharterError::WriteScopeEscalation { path: path.clone() });
        }
        write_scope.clear();
    }
    if parent
        .max_budget_usd
        .is_some_and(|value| !value.is_finite() || value < 0.0)
    {
        return Err(RoleCharterError::InvalidField {
            field: "parent.max_budget_usd",
        });
    }
    if overrides
        .max_budget_usd
        .is_some_and(|value| !value.is_finite() || value < 0.0)
    {
        return Err(RoleCharterError::InvalidField {
            field: "overrides.max_budget_usd",
        });
    }
    Ok(RoleCharterAuthority {
        tools,
        write_scope,
        permission_mode,
        max_turns: narrow_budget("max_turns", overrides.max_turns, parent.max_turns)?,
        max_tokens: narrow_budget("max_tokens", overrides.max_tokens, parent.max_tokens)?,
        max_budget_usd: narrow_budget(
            "max_budget_usd",
            overrides.max_budget_usd,
            parent.max_budget_usd,
        )?,
        verification_checks: parent.verification_checks.clone(),
    })
}

/// Exclude tools whose gates can become more permissive upon entering read-only mode.
pub(crate) fn tool_within_charter_mode(
    tool: &CanonicalToolId,
    parent: PermissionMode,
    child: PermissionMode,
) -> bool {
    child != PermissionMode::ReadOnly
        || matches!(
            parent,
            PermissionMode::ReadOnly | PermissionMode::BypassPermissions
        )
        || (!matches!(
            tool.namespace,
            ToolNamespace::Mcp(_) | ToolNamespace::McpResources
        ) && !matches!(
            tool.raw_name().as_str(),
            "bash" | "web_fetch" | "web_search"
        ))
}

fn narrow_budget<T: Copy + PartialOrd>(
    field: &'static str,
    requested: Option<T>,
    allowed: Option<T>,
) -> Result<Option<T>, RoleCharterError> {
    if requested
        .zip(allowed)
        .is_some_and(|(requested, allowed)| requested > allowed)
    {
        return Err(RoleCharterError::BudgetEscalation { field });
    }
    Ok(requested.or(allowed))
}

fn narrow_tools(
    requested: &[String],
    allowed: &ToolPermissionSet,
) -> Result<ToolPermissionSet, RoleCharterError> {
    let mut selected = Vec::new();
    for tool in requested {
        let invalid = || RoleCharterError::ToolEscalation { tool: tool.clone() };
        if tool.is_empty()
            || tool.chars().any(|character| {
                character == '*' || character.is_whitespace() || character.is_control()
            })
        {
            return Err(invalid());
        }
        let id = if let Some(ids) = allowed.ids() {
            let mut matches = ids
                .iter()
                .filter(|id| *tool == id.raw_name() || *tool == id.display());
            let id = matches.next().ok_or_else(invalid)?;
            if matches.next().is_some() {
                return Err(invalid());
            }
            id.clone()
        } else {
            CanonicalToolId::parse(tool)
        };
        if id.name.is_empty() {
            return Err(invalid());
        }
        selected.push(id);
    }
    Ok(ToolPermissionSet::from_ids(selected))
}

fn narrow_write_scope(
    requested: Option<&[String]>,
    allowed: &[String],
) -> Result<Vec<String>, RoleCharterError> {
    let parent: Vec<_> = allowed
        .iter()
        .map(|path| ScopeEntry::parse(path))
        .collect::<Result<_, _>>()?;
    let Some(requested) = requested else {
        return Ok(allowed.to_vec());
    };
    for path in requested {
        let child = ScopeEntry::parse(path)?;
        if !parent.iter().any(|allowed| allowed.covers(&child)) {
            return Err(RoleCharterError::WriteScopeEscalation { path: path.clone() });
        }
    }
    Ok(requested.to_vec())
}

struct ScopeEntry<'a> {
    path: &'a str,
    subtree: bool,
}

impl<'a> ScopeEntry<'a> {
    fn parse(raw: &'a str) -> Result<Self, RoleCharterError> {
        if raw == "**" {
            return Ok(Self {
                path: "",
                subtree: true,
            });
        }
        let (path, subtree) = raw
            .strip_suffix("/**")
            .map_or((raw, false), |path| (path, true));
        if path.starts_with('~')
            || path.split('/').any(|part| {
                part.trim() != part
                    || part.is_empty()
                    || part.ends_with('.')
                    || part.chars().any(|character| {
                        character.is_control()
                            || matches!(character, '\\' | ':' | '*' | '?' | '[' | ']' | '{' | '}')
                    })
            })
        {
            return Err(RoleCharterError::InvalidWriteScope {
                path: raw.to_owned(),
            });
        }
        Ok(Self { path, subtree })
    }

    fn covers(&self, child: &Self) -> bool {
        if self.path == child.path {
            return self.subtree == child.subtree;
        }
        self.subtree
            && (self.path.is_empty()
                || child
                    .path
                    .strip_prefix(self.path)
                    .is_some_and(|suffix| suffix.starts_with('/')))
    }
}

fn parse_thinking(value: &str) -> Result<AgentEffort, RoleCharterError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "low" => Ok(AgentEffort::Low),
        "medium" | "med" => Ok(AgentEffort::Medium),
        "high" => Ok(AgentEffort::High),
        "xhigh" | "x-high" => Ok(AgentEffort::XHigh),
        "max" => Ok(AgentEffort::Max),
        other => other
            .parse::<u32>()
            .ok()
            .filter(|value| *value > 0)
            .map(AgentEffort::Tokens)
            .ok_or(RoleCharterError::InvalidField {
                field: "overrides.thinking",
            }),
    }
}
