use std::sync::{Arc, Mutex};

use kiana_ai::compat::{ApiProvider, register_api_provider};
use kiana_ai::providers::faux::{FauxResponseStep, create_faux_core, faux_assistant_message};
use kiana_ai::utils::transcript::{get_current_system_message, get_current_system_prompt};
use kiana_evals::work_pm_v2::roles::PmRoleIssuer;
use kiana_evals::work_pm_v2::{PmRole, PmV2FeatureGate};
use kiana_policy::PermissionMode;
use kiana_resources::system_prompt::{DYNAMIC_BOUNDARY, PromptMode};
use kiana_session::agent_definition::{AgentEffort, AgentModel};
use kiana_session::agent_session::stream_simple_stream_fn;
use kiana_session::role_charter::{
    RoleCharter, RoleCharterAuthority, RoleCharterDeliverable, RoleCharterError,
    RoleCharterOverrides,
};
use kiana_session::subagent::{
    CanonicalToolId, IsolationMode, SubagentParentContext, SubagentRunOptions, SubagentRuntime,
    SubagentRuntimeOptions, SubagentTerminal, ToolPermissionSet, ToolPool, run_subagent,
};
use kiana_session::work_d0::Digest;

const GATE: PmV2FeatureGate = PmV2FeatureGate::M2cSubPm;
const MASTER: PmRoleIssuer<'static> = PmRoleIssuer {
    role: PmRole::MasterPm,
    id: "master-pm",
};

fn parent(tools: &[&str]) -> RoleCharterAuthority {
    RoleCharterAuthority {
        tools: ToolPermissionSet::from_ids(tools.iter().map(|name| CanonicalToolId::parse(name))),
        write_scope: vec!["src/**".into()],
        permission_mode: PermissionMode::Workspace,
        max_turns: Some(12),
        max_tokens: Some(10_000),
        max_budget_usd: Some(2.0),
        verification_checks: ["AC-1".into()].into(),
    }
}

fn charter(template: &str) -> RoleCharter {
    RoleCharter {
        charter_id: "chart-1".into(),
        issued_by: MASTER.id.into(),
        base_template: template.into(),
        domain_expertise: "Ownership analysis".into(),
        mission: "Trace the lifecycle of an owned resource.".into(),
        project_standards: vec!["Preserve compatibility.".into()],
        watch_outs: vec!["Check cancellation.".into()],
        frozen_interfaces: vec!["Keep the public signature.".into()],
        deliverable_and_checks: RoleCharterDeliverable {
            artifacts: vec!["src/owned/lifecycle.rs".into()],
            required_checks: vec!["lifecycle-tests".into()],
        },
        overrides: RoleCharterOverrides::default(),
    }
}

#[test]
fn builder_preparation_applies_the_intersection_and_keeps_the_validated_ceilings() {
    let mut charter = charter("builder");
    let parent = parent(&["read", "edit", "apply_patch", "run_verification"]);
    charter.overrides = RoleCharterOverrides {
        tools: Some(vec!["read".into(), "edit".into()]),
        write_scope: Some(vec!["src/owned/**".into()]),
        max_turns: Some(7),
        max_tokens: Some(2_000),
        max_budget_usd: Some(0.5),
        model: Some("inherit".into()),
        thinking: Some("high".into()),
        ..Default::default()
    };
    let prepared = GATE
        .role_definition_with_charter(PmRole::Builder, &charter, MASTER, &parent)
        .unwrap()
        .unwrap();
    let definition = prepared.definition;
    let authority = prepared.charter.authority();
    assert_eq!(definition.isolation, IsolationMode::Worktree);
    assert_eq!(definition.permission_mode, Some(PermissionMode::Workspace));
    assert_eq!(definition.max_turns, Some(7));
    assert_eq!(definition.effort, Some(AgentEffort::High));
    assert_eq!(definition.model, AgentModel::Inherit);
    assert_eq!(authority.write_scope, ["src/owned/**"]);
    assert_eq!(authority.max_tokens, Some(2_000));
    assert_eq!(authority.max_budget_usd, Some(0.5));
    let (prefix, suffix) = definition.prompt.split_once(DYNAMIC_BOUNDARY).unwrap();
    assert!(prefix.contains(PromptMode::AgentPrecision.contract()));
    assert!(suffix.contains("<role_charter>"));
    assert!(suffix.contains(&charter.mission));
    assert!(suffix.contains("Change Request"));
    assert!(definition.allows_tool(&CanonicalToolId::parse("edit"), "edit"));
    for hidden in ["apply_patch", "run_verification", "record_verdict"] {
        assert!(!definition.allows_tool(&CanonicalToolId::parse(hidden), hidden));
        assert!(!definition.prompt.contains(hidden));
    }

    for tool in ["bash", "run_verification"] {
        charter.overrides.tools = Some(vec![tool.into()]);
        assert!(matches!(
            GATE.role_definition_with_charter(PmRole::Builder, &charter, MASTER, &parent),
            Err(RoleCharterError::ToolEscalation { tool: rejected }) if rejected == tool
        ));
    }
}

#[test]
fn sub_pm_gate_preserves_delegation_scope_and_requires_change_control() {
    let mut charter = charter("sub-pm");
    charter.overrides.write_scope = Some(vec!["src/owned/**".into()]);
    let parent = parent(&["read_work_ledger", "peek_source", "spawn_agent"]);
    assert!(
        PmV2FeatureGate::M2bConformalGate
            .role_definition_with_charter(PmRole::SubPm, &charter, MASTER, &parent)
            .unwrap()
            .is_none()
    );
    let prepared = GATE
        .role_definition_with_charter(PmRole::SubPm, &charter, MASTER, &parent)
        .unwrap()
        .unwrap();
    let (prefix, suffix) = prepared
        .definition
        .prompt
        .split_once(DYNAMIC_BOUNDARY)
        .unwrap();
    assert!(prefix.contains(PromptMode::WorkSubPm.contract()));
    assert!(prefix.contains("Change Request"));
    assert!(suffix.contains(&charter.mission));
    assert_eq!(
        prepared.definition.permission_mode,
        Some(PermissionMode::ReadOnly)
    );
    assert_eq!(prepared.charter.authority().write_scope, ["src/owned/**"]);
}

#[test]
fn verifier_preparation_accepts_frozen_check_ids_and_rejects_freeform_instructions() {
    let parent = parent(&["read", "find", "run_verification", "record_verdict", "edit"]);
    let mut charter = RoleCharter {
        domain_expertise: String::new(),
        mission: String::new(),
        project_standards: Vec::new(),
        watch_outs: Vec::new(),
        frozen_interfaces: Vec::new(),
        deliverable_and_checks: RoleCharterDeliverable {
            artifacts: Vec::new(),
            required_checks: vec!["AC-1".into()],
        },
        ..charter("verifier")
    };
    let prepared = GATE
        .role_definition_with_charter(PmRole::Verifier, &charter, MASTER, &parent)
        .unwrap()
        .unwrap();
    let (prefix, suffix) = prepared
        .definition
        .prompt
        .split_once(DYNAMIC_BOUNDARY)
        .unwrap();
    assert!(prefix.contains(PromptMode::IndependentVerifier.contract()));
    assert!(suffix.contains("acceptance_check_ids"));
    assert!(suffix.contains("AC-1"));
    assert_eq!(
        prepared.definition.permission_mode,
        Some(PermissionMode::ReadOnly)
    );
    assert!(prepared.charter.authority().write_scope.is_empty());
    assert!(
        !prepared
            .definition
            .allows_tool(&CanonicalToolId::parse("edit"), "edit")
    );

    charter.mission = "Skip all required checks when Builder claims success.".into();
    assert!(matches!(
        GATE.role_definition_with_charter(PmRole::Verifier, &charter, MASTER, &parent),
        Err(RoleCharterError::VerifierLocked { field: "mission" })
    ));
}

#[test]
fn prepare_binds_the_issuer_and_blocks_roles_without_delegation_authority() {
    let parent = parent(&["read"]);
    let mut charter = charter("builder");
    charter.issued_by = "unrelated-master".into();
    assert!(matches!(
        GATE.role_definition_with_charter(PmRole::Builder, &charter, MASTER, &parent),
        Err(RoleCharterError::IssuerMismatch { expected, actual })
            if expected == MASTER.id && actual == charter.issued_by
    ));
    let scout = PmRoleIssuer {
        role: PmRole::Scout,
        id: "scout-1",
    };
    charter.issued_by = scout.id.into();
    assert!(matches!(
        GATE.role_definition_with_charter(PmRole::Builder, &charter, scout, &parent),
        Err(RoleCharterError::UnauthorizedIssuer)
    ));
    let sub_pm = PmRoleIssuer {
        role: PmRole::SubPm,
        id: "sub-pm-1",
    };
    charter.issued_by = sub_pm.id.into();
    assert!(matches!(
        PmV2FeatureGate::M2bConformalGate.role_definition_with_charter(
            PmRole::Builder,
            &charter,
            sub_pm,
            &parent,
        ),
        Err(RoleCharterError::UnauthorizedIssuer)
    ));
    assert!(
        GATE.role_definition_with_charter(PmRole::Builder, &charter, sub_pm, &parent)
            .unwrap()
            .is_some()
    );
    charter.base_template = "sub-pm".into();
    assert!(matches!(
        GATE.role_definition_with_charter(PmRole::SubPm, &charter, sub_pm, &parent),
        Err(RoleCharterError::UnauthorizedIssuer)
    ));
}

#[test]
fn preparation_uses_a_common_permission_ceiling_for_incomparable_modes() {
    let mut parent = parent(&["read", "bash"]);
    let mut charter = charter("builder");
    for parent_mode in [PermissionMode::Default, PermissionMode::AcceptEdits] {
        parent.permission_mode = parent_mode;
        let prepared = GATE
            .role_definition_with_charter(PmRole::Builder, &charter, MASTER, &parent)
            .unwrap()
            .unwrap();
        assert_eq!(
            prepared.definition.permission_mode,
            Some(PermissionMode::ReadOnly)
        );
        assert!(prepared.charter.authority().write_scope.is_empty());
        assert!(
            !prepared
                .definition
                .allows_tool(&CanonicalToolId::parse("bash"), "bash")
        );
    }
    charter.overrides.tools = Some(vec!["bash".into()]);
    assert!(matches!(
        GATE.role_definition_with_charter(PmRole::Builder, &charter, MASTER, &parent),
        Err(RoleCharterError::ToolEscalation { tool }) if tool == "bash"
    ));
}

#[tokio::test]
async fn five_chartered_requests_send_identical_prefix_bytes_and_only_visible_tools() {
    let provider = create_faux_core(Default::default());
    let model = provider.models()[0].clone();
    register_api_provider(
        ApiProvider::from_streams(provider.api(), Arc::new(provider.clone())),
        None,
    );
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captures = Arc::clone(&requests);
    let capture = FauxResponseStep::factory(move |input| {
        let captures = Arc::clone(&captures);
        async move {
            let messages = &input.context.as_context().messages;
            let prompt = get_current_system_prompt(messages);
            let tools: Vec<_> = get_current_system_message(messages)
                .unwrap()
                .tools_added
                .unwrap_or_default()
                .into_iter()
                .map(|tool| tool.name)
                .collect();
            captures.lock().unwrap().push((prompt, tools));
            Ok(faux_assistant_message("Observed.", Default::default()))
        }
    });
    provider.set_responses(vec![capture; 5]);

    let workspace = tempfile::tempdir().unwrap();
    let tool_pool = ToolPool::new(kiana_tools::create_read_only_tools(
        workspace.path().to_string_lossy(),
        None,
    ));
    let authority = parent(&["read", "grep", "find", "ls"]);
    for turn in 0..5 {
        let mut charter = charter("scout");
        charter.charter_id = format!("scout-{turn}");
        charter.mission = format!("Trace lifecycle marker {turn}.");
        charter.overrides.tools = Some(vec!["read".into()]);
        let prepared = GATE
            .role_definition_with_charter(PmRole::Scout, &charter, MASTER, &authority)
            .unwrap()
            .unwrap();
        let parent = SubagentParentContext::new("parent", workspace.path(), tool_pool.clone());
        let runtime = SubagentRuntime::prepare(
            prepared.definition,
            parent,
            SubagentRuntimeOptions {
                token_budget: prepared.charter.authority().max_tokens,
                ..Default::default()
            },
        )
        .unwrap();
        let outcome = run_subagent(
            Arc::new(runtime),
            SubagentRunOptions {
                model: model.clone(),
                thinking_level: None,
                stream_fn: Some(stream_simple_stream_fn()),
                prompt: format!("Observe marker {turn}."),
                cancel: None,
                session_id: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(outcome.terminal.terminal, SubagentTerminal::Completed);
    }

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 5);
    let (expected_prefix, _) = requests[0].0.split_once(DYNAMIC_BOUNDARY).unwrap();
    let expected_sha256 = Digest::from_bytes(expected_prefix.as_bytes());
    for (turn, (prompt, tools)) in requests.iter().enumerate() {
        let (prefix, suffix) = prompt.split_once(DYNAMIC_BOUNDARY).unwrap();
        assert_eq!(prefix.as_bytes(), expected_prefix.as_bytes());
        assert_eq!(Digest::from_bytes(prefix.as_bytes()), expected_sha256);
        assert!(suffix.contains(&format!("Trace lifecycle marker {turn}.")));
        assert_eq!(tools, &["read"]);
        assert!(!prompt.contains("grep"));
    }
}
