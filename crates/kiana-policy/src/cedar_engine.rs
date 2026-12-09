//! Deterministic authorization over trusted host request data and Cedar policies.

use cedar_policy::{Authorizer, Decision, Effect, EntityId, Request, Response};
pub use cedar_policy::{Context, Entities, EntityUid, PolicySet};
use serde::{Deserialize, Serialize};

use crate::RuleDecision;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "id",
    rename_all = "kebab-case",
    deny_unknown_fields
)]
pub enum CedarPrincipal {
    LeadAgent(String),
    Subagent(String),
    McpServer(String),
    Extension(String),
}

impl CedarPrincipal {
    pub fn id(&self) -> &str {
        match self {
            Self::LeadAgent(id)
            | Self::Subagent(id)
            | Self::McpServer(id)
            | Self::Extension(id) => id,
        }
    }

    pub fn entity_uid(&self) -> EntityUid {
        let kind = match self {
            Self::LeadAgent(_) => "LeadAgent",
            Self::Subagent(_) => "Subagent",
            Self::McpServer(_) => "McpServer",
            Self::Extension(_) => "Extension",
        };
        entity_uid(kind, self.id())
    }
}

pub(super) fn tool_action(access: &str) -> EntityUid {
    entity_uid("Action", access)
}

pub(super) fn tool_resource(tool: &str) -> EntityUid {
    entity_uid("Tool", tool)
}

fn entity_uid(kind: &str, id: &str) -> EntityUid {
    EntityUid::from_type_name_and_id(
        kind.parse().expect("valid Cedar entity type"),
        EntityId::new(id),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CedarConfigError {
    ManagedPolicyParse(String),
    PolicyParse(String),
    InvalidManagedPolicies,
}

impl std::fmt::Display for CedarConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ManagedPolicyParse(error) => write!(f, "invalid managed Cedar policy: {error}"),
            Self::PolicyParse(error) => write!(f, "invalid Cedar policy: {error}"),
            Self::InvalidManagedPolicies => {
                f.write_str("managed Cedar policies must be static forbids")
            }
        }
    }
}

impl std::error::Error for CedarConfigError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CedarEvaluation {
    pub decision: RuleDecision,
    pub determining_policy_ids: Vec<String>,
    pub errors: Vec<String>,
}

/// Immutable policy and entity snapshot. Construct it from trusted host policy and entities.
pub struct CedarEngine {
    authorizer: Authorizer,
    managed_forbids: PolicySet,
    policies: PolicySet,
    entities: Entities,
}

impl CedarEngine {
    pub fn new(
        managed_forbids: PolicySet,
        policies: PolicySet,
        entities: Entities,
    ) -> Result<Self, CedarConfigError> {
        if managed_forbids.templates().next().is_some()
            || managed_forbids
                .policies()
                .any(|policy| policy.effect() != Effect::Forbid)
        {
            return Err(CedarConfigError::InvalidManagedPolicies);
        }
        Ok(Self {
            authorizer: Authorizer::new(),
            managed_forbids,
            policies,
            entities,
        })
    }

    pub fn from_policy_text(
        managed_forbids: &str,
        policies: &str,
        entities: Entities,
    ) -> Result<Self, CedarConfigError> {
        let managed_forbids = managed_forbids
            .parse::<PolicySet>()
            .map_err(|error| CedarConfigError::ManagedPolicyParse(error.to_string()))?;
        let policies = policies
            .parse::<PolicySet>()
            .map_err(|error| CedarConfigError::PolicyParse(error.to_string()))?;
        Self::new(managed_forbids, policies, entities)
    }

    /// Evaluate one PARC request. Supply the authenticated principal and host-computed context.
    pub fn evaluate(
        &self,
        principal: &CedarPrincipal,
        action: EntityUid,
        resource: EntityUid,
        context: Context,
    ) -> CedarEvaluation {
        self.evaluate_request(principal, action, resource, context, true)
    }

    /// A managed-only policy evaluation accepts requests with no matching forbid.
    pub(super) fn evaluate_request(
        &self,
        principal: &CedarPrincipal,
        action: EntityUid,
        resource: EntityUid,
        context: Context,
        require_permit: bool,
    ) -> CedarEvaluation {
        let request = match Request::new(principal.entity_uid(), action, resource, context, None) {
            Ok(request) => request,
            Err(error) => {
                return CedarEvaluation {
                    decision: RuleDecision::Deny,
                    determining_policy_ids: Vec::new(),
                    errors: vec![error.to_string()],
                };
            }
        };

        // With a forbids-only set, a determining policy is an explicit veto.
        // A separate evaluation also prevents collisions in lower-layer policy IDs.
        let managed = self.evaluate_set(&request, &self.managed_forbids);
        if !managed.determining_policy_ids.is_empty() || !managed.errors.is_empty() {
            return managed;
        }
        if require_permit {
            self.evaluate_set(&request, &self.policies)
        } else {
            CedarEvaluation {
                decision: RuleDecision::Allow,
                ..managed
            }
        }
    }

    fn evaluate_set(&self, request: &Request, policies: &PolicySet) -> CedarEvaluation {
        let response: Response = self
            .authorizer
            .is_authorized(request, policies, &self.entities);
        let mut determining_policy_ids: Vec<_> = response
            .diagnostics()
            .reason()
            .map(ToString::to_string)
            .collect();
        determining_policy_ids.sort_unstable();
        let mut errors: Vec<_> = response
            .diagnostics()
            .errors()
            .map(ToString::to_string)
            .collect();
        errors.sort_unstable();
        CedarEvaluation {
            decision: if response.decision() == Decision::Allow && errors.is_empty() {
                RuleDecision::Allow
            } else {
                RuleDecision::Deny
            },
            determining_policy_ids,
            errors,
        }
    }
}
