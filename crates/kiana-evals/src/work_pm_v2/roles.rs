//! Declarative roles for the shared agent runtime.

use indexmap::IndexMap;
use kiana_ext_api::system_prompt::BuildSystemPromptOptions;
use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::{
    OutputLanguage, PromptMode, build_delegated_system_prompt, build_layered_system_prompt,
};

use kiana_session::agent_definition::{AgentDefinition, AgentDefinitionSource, AgentModel};
use kiana_session::role_charter::{
    RoleCharter, RoleCharterAuthority, RoleCharterError, ValidatedRoleCharter,
    validate_role_charter,
};
use kiana_session::subagent::{CanonicalToolId, IsolationMode, ToolSelection};

use kiana_session::work_pm_v2::roles::{WorkerRole, restrict_role_tools};

use super::PmV2FeatureGate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PmRole {
    MasterPm,
    SubPm,
    Scout,
    Builder,
    Reviewer,
    Verifier,
}

/// Identity of the PM issuing a charter, supplied by the authenticated host dispatch context.
#[derive(Debug, Clone, Copy)]
pub struct PmRoleIssuer<'a> {
    pub role: PmRole,
    pub id: &'a str,
}

/// A role definition and its validated authority for dispatch through the shared runtime.
#[derive(Debug)]
pub struct PreparedPmRole {
    pub definition: AgentDefinition,
    /// Dispatch uses this authority for the write scope and ceilings that are not part
    /// of `AgentDefinition`, including cumulative tokens and dollar cost.
    pub charter: ValidatedRoleCharter,
}

impl PmV2FeatureGate {
    /// Validate a charter against the parent's delegation envelope and the role's fixed policy.
    pub fn role_definition_with_charter(
        self,
        role: PmRole,
        charter: &RoleCharter,
        issuer: PmRoleIssuer<'_>,
        parent: &RoleCharterAuthority,
    ) -> Result<Option<PreparedPmRole>, RoleCharterError> {
        if !self.workbench_enabled() || (role == PmRole::SubPm && !self.sub_pm_enabled()) {
            return Ok(None);
        }
        match (issuer.role, role) {
            (_, PmRole::MasterPm) => return Err(RoleCharterError::MasterPmLocked),
            (
                PmRole::MasterPm,
                PmRole::SubPm
                | PmRole::Scout
                | PmRole::Builder
                | PmRole::Reviewer
                | PmRole::Verifier,
            ) => {}
            (PmRole::SubPm, PmRole::Scout | PmRole::Builder | PmRole::Reviewer)
                if self.sub_pm_enabled() => {}
            _ => return Err(RoleCharterError::UnauthorizedIssuer),
        }
        if charter.issued_by != issuer.id {
            return Err(RoleCharterError::IssuerMismatch {
                expected: issuer.id.to_owned(),
                actual: charter.issued_by.clone(),
            });
        }

        let profile = role.profile();
        let tools = profile.tool_names(false);
        let mut ceiling = restrict_role_tools(parent, profile.permission_mode, profile.tools);
        if ceiling.permission_mode == PermissionMode::ReadOnly && role != PmRole::SubPm {
            ceiling.write_scope.clear();
        }

        let charter = validate_role_charter(charter, profile.name, role.prompt_mode(), &ceiling)?;
        let authority = charter.authority();
        let tools = tools
            .into_iter()
            .filter(|name| authority.tools.allows(&CanonicalToolId::parse(name)))
            .collect();
        let mut definition = role.compile_definition(profile, tools, Some(charter.prompt_text()));
        definition.permission_mode = Some(authority.permission_mode);
        definition.max_turns = authority.max_turns;
        if let Some(model) = charter.model() {
            definition.model = model.clone();
        }
        definition.effort = charter.thinking();
        Ok(Some(PreparedPmRole {
            definition,
            charter,
        }))
    }
}

struct RoleProfile {
    name: &'static str,
    assignment: &'static str,
    tools: &'static [&'static str],
    permission_mode: PermissionMode,
    isolation: IsolationMode,
}

impl RoleProfile {
    fn tool_names(&self, delegate_to_sub_pm: bool) -> Vec<String> {
        let delegated_pm = delegate_to_sub_pm.then_some("spawn_subpm");
        self.tools
            .iter()
            .copied()
            .chain(delegated_pm)
            .map(str::to_owned)
            .collect()
    }
}

impl PmRole {
    pub(super) fn definition(self, sub_pm_enabled: bool) -> AgentDefinition {
        let profile = self.profile();
        let tools = profile.tool_names(self == Self::MasterPm && sub_pm_enabled);
        self.compile_definition(profile, tools, None)
    }

    /// The locked mode contract for this Work role.
    pub fn prompt_mode(self) -> PromptMode {
        match self {
            Self::MasterPm => PromptMode::WorkMasterPm,
            Self::SubPm => PromptMode::WorkSubPm,
            Self::Scout | Self::Builder | Self::Reviewer => PromptMode::AgentPrecision,
            Self::Verifier => PromptMode::IndependentVerifier,
        }
    }

    fn profile(self) -> RoleProfile {
        use IsolationMode::{Shared, Worktree};
        use PermissionMode::{ReadOnly, Workspace};

        // PM-specific tools must be registered by the host. In particular, run_verification
        // executes the approved checks against a read-only snapshot, with scratch output separate.
        let (name, assignment, tools, permission_mode, isolation): (_, _, &[_], _, _) = match self {
            Self::MasterPm => (
                "master-pm",
                "Clarify goals and hard constraints, split the work, delegate, handle changes, \
                 and request independent acceptance. Inspect source and artifacts narrowly. \
                 Delegate implementation and broad exploration.",
                &[
                    "read_work_ledger",
                    "spawn_agent",
                    "message_agent",
                    "cancel_agent",
                    "edit_workbench",
                    "peek_source",
                    "peek_artifact",
                ],
                ReadOnly,
                Shared,
            ),
            Self::SubPm => (
                "sub-pm",
                "Coordinate only the assigned sub-goal and budget. Check the frozen interfaces, \
                 delegate within the authorized depth and write domains, and report milestones \
                 with independent verification receipts. Inspect narrowly without editing code.",
                &[
                    "read_work_ledger",
                    "spawn_agent",
                    "spawn_subpm",
                    "message_agent",
                    "cancel_agent",
                    "peek_source",
                    "peek_artifact",
                ],
                ReadOnly,
                Shared,
            ),
            Self::Scout => (
                "scout",
                "Explore the assigned area read-only. Return concrete locations, observations, \
                 and gaps with receipts. If shell access is available, use read-only commands.",
                WorkerRole::Scout.tools(),
                ReadOnly,
                Shared,
            ),
            Self::Builder => (
                "builder",
                "Implement and test the assigned change within the allocated worktree and write scope. \
                 Preserve frozen interfaces. If a boundary must change, stop affected work and submit a \
                 Change Request with evidence. Report your conclusion, evidence references, version anchor, \
                 and unknowns or risks. Mark completed work Submitted for independent review.",
                WorkerRole::Builder.tools(),
                Workspace,
                Worktree,
            ),
            Self::Reviewer => (
                "reviewer",
                "Independently test competing claims against the provided evidence. Report \
                 falsified hypotheses, supporting evidence, and unresolved risks. Keep all \
                 artifacts read-only and leave formal acceptance to the independent verifier.",
                WorkerRole::Reviewer.tools(),
                ReadOnly,
                Shared,
            ),
            Self::Verifier => (
                "verifier",
                "Independently verify the designated snapshot against the acceptance criteria. \
                 Use controlled verification and report verdicts with receipts. Production code \
                 is read-only. Report defects to the coordinator for separate remediation.",
                &[
                    "read",
                    "grep",
                    "find",
                    "ls",
                    "run_verification",
                    "record_verdict",
                ],
                ReadOnly,
                Shared,
            ),
        };

        RoleProfile {
            name,
            assignment,
            tools,
            permission_mode,
            isolation,
        }
    }

    fn compile_definition(
        self,
        profile: RoleProfile,
        tools: Vec<String>,
        charter: Option<&str>,
    ) -> AgentDefinition {
        let mut sections = IndexMap::from([
            ("role_template".into(), profile.assignment.into()),
            (
                "output_language".into(),
                OutputLanguage::default().system_rule(),
            ),
        ]);
        if let Some(charter) = charter {
            sections.insert("role_charter".into(), charter.into());
        }
        let input = BuildSystemPromptOptions {
            selected_tools: Some(tools.clone()),
            sections: Some(sections),
            ..Default::default()
        };
        let prompt = if self == Self::MasterPm {
            build_layered_system_prompt(self.prompt_mode(), &input)
        } else {
            build_delegated_system_prompt(self.prompt_mode(), &input)
        }
        .expect("built-in role section names are valid");

        AgentDefinition {
            name: profile.name.to_owned(),
            id: None,
            revision: None,
            kind: None,
            capabilities: Vec::new(),
            schema_version: None,
            description: profile.assignment.to_owned(),
            prompt: prompt.content,
            tools: Some(ToolSelection::from_items(tools)),
            disallowed_tools: Vec::new(),
            model: AgentModel::Inherit,
            effort: None,
            permission_mode: Some(profile.permission_mode),
            mcp_servers: Vec::new(),
            hooks: None,
            skills: Vec::new(),
            max_turns: None,
            memory: None,
            background: false,
            isolation: profile.isolation,
            initial_prompt: None,
            omit_claude_md: true,
            stages: None,
            source: AgentDefinitionSource::Builtin,
            file_path: None,
        }
    }
}
