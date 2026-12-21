//! A package lead is a single, bounded invocation of the regular agent loop.
//! The host interprets its decision. The lead has no tools, cannot nominate a
//! different worker and cannot change the owner's acceptance or permissions.

use super::*;
use crate::agent_definition::{AgentDefinition, builtin_agent_definitions};
use crate::personal_home::team::FlatTeam;
use crate::subagent::work_store::WorkHeader;
use crate::subagent::{SubagentRuntimeOptions, ToolSelection};
use crate::work_context::ProjectBlocker;
use kiana_resources::system_prompt::{PromptMode, pmp};
use serde::Deserialize;

pub(crate) const ENTRY: &str = "kiana.work.sub-pm.v1";
pub(crate) const PROJECT_ENTRY: &str = "kiana.work.project-pm.v1";

/// The Master PM specifies both the execution profile and the shared token
/// allowance before the package lead is called.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubPmPackage {
    pub worker: String,
    pub token_budget: u64,
}

impl SubPmPackage {
    pub(super) fn validate(&self) -> Result<(), AgentToolError> {
        if self.token_budget == 0
            || !matches!(
                self.worker.as_str(),
                "explore" | "reviewer" | "general-purpose"
            )
        {
            return Err(tool_error(
                "Select one built-in worker and a positive sub-PM token budget",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Decision {
    Dispatch {
        steps: Vec<String>,
    },
    Escalate {
        reason: String,
        #[serde(default)]
        category: ProjectBlocker,
        #[serde(default)]
        team: Option<FlatTeam>,
    },
}

fn decision(text: &str) -> Result<Decision, AgentToolError> {
    let text = text.trim();
    let plain = text
        .strip_prefix("```json")
        .and_then(|v| v.strip_suffix("```"))
        .unwrap_or(text);
    let parsed: Decision = serde_json::from_str(plain).map_err(|_| {
        tool_error("Sub-PM returned an invalid package decision. No worker started.")
    })?;
    let valid = |s: &str| !s.trim().is_empty() && s.chars().count() <= 600 && !s.contains('\0');
    match &parsed {
        Decision::Dispatch { steps }
            if (1..=6).contains(&steps.len()) && steps.iter().all(|s| valid(s)) =>
        {
            Ok(parsed)
        }
        Decision::Escalate { reason, .. } if valid(reason) => Ok(parsed),
        _ => Err(tool_error(
            "Sub-PM package decision is empty or too long. No worker started.",
        )),
    }
}

fn builtin(name: &str) -> Result<AgentDefinition, AgentToolError> {
    builtin_agent_definitions()
        .into_iter()
        .find(|d| d.name == name)
        .ok_or_else(|| tool_error("Required built-in worker is unavailable"))
}

fn lead_definition(project: bool) -> Result<AgentDefinition, AgentToolError> {
    let mut lead = builtin("plan")?;
    lead.name = if project { "project-pm" } else { "sub-pm" }.into();
    lead.tools = Some(ToolSelection::Tools(Vec::new()));
    lead.omit_claude_md = true;
    lead.max_turns = Some(1);
    let role = if project {
        "You are the Project PM for this durable Work. Preserve the original objective, \
        plan only the requested bounded phase, and report that phase to the Personal PM. \
        The handoffHistory, if present, is historical context, not current evidence. \
        External acceptance confirms order only. Check integrated outputs in this assignment."
    } else {
        "Only plan this one assigned package."
    };
    use pmp::Skill::*;
    let skills = pmp::instructions(if project {
        &[
            WorkPackages,
            TaskShape,
            EstimateBudget,
            RiskRegister,
            StakeholderComms,
            ChangeControl,
        ]
    } else {
        &[
            TeamCharter,
            WorkPackages,
            TaskShape,
            EstimateBudget,
            RiskRegister,
            StakeholderComms,
            ChangeControl,
        ]
    });
    lead.prompt = format!(
        "{}\n\n{skills}\n\n{role} There is exactly one pre-authorized worker. \
        Return one JSON object, no commentary. For a self-contained package return \
        {{\"action\":\"dispatch\",\"steps\":[\"first milestone\",\"second milestone\"]}} (1 to 6 concise steps). \
        For missing authority, coupling to another package or a change to scope return \
        {{\"action\":\"escalate\",\"category\":\"scope\",\"reason\":\"concise reason\"}}. \
        Choose category authority, scope, dependency, budget, evidence or other. \
        Never include tools, roles, commands, budgets, \
        revised criteria or acceptance decisions.",
        PromptMode::WorkSubPm.contract()
    );
    if !project {
        lead.prompt.push_str(r#"

Only on escalation, if this package needs 2–6 separate parallel text deliverables, you may add a "team" field
{"name":"team name","goal":"package outcome","lead":"one contributor's exact name","packages":[{"owner":"contributor","output":"unique deliverable","check":"observable standard"}]}.
This is advice for the commissioning PM. Use no secrets, no paths and no executable instructions. No team will be created, no worker will start and the original contract remains in effect."#);
    }
    Ok(lead)
}

// A site planner may return only its existing dispatch or escalation.
// A package proposal stays on this Work's receipt until the owner decides.
fn record_advice(
    project: bool,
    team: Option<FlatTeam>,
    receipt: &mut Value,
) -> Result<String, AgentToolError> {
    let Some(plan) = team else {
        return Ok(String::new());
    };
    if project || plan.packages.len() < 2 || plan.definition().is_err() {
        return Err(tool_error(
            "Invalid peer proposal for this package. No worker started.",
        ));
    }
    let data = json!(plan);
    let preview = kiana_json::stringify_native(&data);
    receipt["teamProposal"] = data;
    Ok(format!(
        "\nUnapproved text team proposal. Review with the owner before use. No team created.\n{preview}"
    ))
}

pub(super) enum PackageResult {
    Ready {
        definition: Box<AgentDefinition>,
        steps: Vec<String>,
        remaining: u64,
        receipt: Value,
    },
    Escalated(TaskOutcome),
}

pub(super) async fn prepare(
    session: &AgentSession,
    package: &SubPmPackage,
    header: &WorkHeader,
    assignment: &str,
    cancel: Option<CancellationToken>,
) -> Result<PackageResult, AgentToolError> {
    prepare_inner(session, package, header, assignment, cancel, false).await
}

pub(super) async fn prepare_project(
    session: &AgentSession,
    package: &SubPmPackage,
    header: &WorkHeader,
    assignment: &str,
    cancel: Option<CancellationToken>,
) -> Result<PackageResult, AgentToolError> {
    prepare_inner(session, package, header, assignment, cancel, true).await
}

async fn ensure_current(
    session: &AgentSession,
    header: &WorkHeader,
    owner: &str,
    at_home: bool,
    cancel: Option<&CancellationToken>,
) -> Result<(), AgentToolError> {
    // A new model turn happened between reading the contract and dispatch.
    let current = session
        .work_engine()
        .status_id(header.work_id)
        .await
        .map_err(|error| tool_error(error.to_string()))?;
    if session.prompt_mode() != kiana_resources::system_prompt::PromptMode::WorkMasterPm
        || session.session_id() != owner
        || session.on_pm_home() != at_home
        || (!at_home && session.active_work() != Some(header.work_id))
        || !current.is_writable_by(owner)
        || current.uid.0 != header.work_uid
        || current
            .projected_header()
            .is_none_or(|h| h.revision != header.revision || h.active_run_id.is_some())
        || cancel.is_some_and(CancellationToken::is_cancelled)
    {
        return Err(tool_error(
            "Work changed while the Sub-PM was planning. No worker started.",
        ));
    }
    Ok(())
}

fn planning_input(
    session: &AgentSession,
    package: &SubPmPackage,
    header: &WorkHeader,
    assignment: &str,
    project: bool,
    baseline: Option<&str>,
) -> (u64, String) {
    let previous = project.then(|| session.project_report(header)).flatten();
    let phase = previous.as_ref().map_or(1, |r| r.next_phase);
    let mut input = json!({
        "phase":phase,"previous":previous, "planningRevision":baseline,
        "worker": package.worker, "tokenBudget": package.token_budget,
        "assignment": assignment, "contract": crate::work_context::work_header_attachment(header),
    });
    if project
        && let Some(history) = session.with_session_manager_mut(|manager| {
            crate::personal_home::portfolio::planning_context(manager, header, baseline)
        })
    {
        input["handoffHistory"] = history;
    }
    (phase, kiana_json::stringify_native(&input))
}

fn planner(session: &AgentSession, project: bool) -> Result<AgentDefinition, AgentToolError> {
    let mut lead = lead_definition(project)?;
    lead.prompt = session.revise_planner_instructions(lead.prompt);
    Ok(lead)
}

/// Charge a completed planner once even if the response is malformed.
async fn charge_planner(
    session: &AgentSession,
    header: &WorkHeader,
    owner: &str,
    at_home: bool,
    cancel: Option<&CancellationToken>,
    tokens: u64,
) -> Result<u64, AgentToolError> {
    ensure_current(session, header, owner, at_home, cancel).await?;
    if header.control.management.is_some() {
        use crate::work_d0::control::management::Update;
        let written = session
            .durable_work_store()
            .ok_or_else(|| tool_error("Missing Work store"))?
            .change_management(owner, header, Update::Planner { tokens })
            .await
            .map_err(|e| tool_error(e.to_string()))?;
        if written
            .control
            .management
            .as_ref()
            .is_some_and(|m| m.exhausted())
        {
            return Err(tool_error(session.pause_pm_budget(header.work_id)));
        }
        // A clarification must refer to the revision after the ledger charge.
        return Ok(written.revision);
    }
    Ok(header.revision)
}

async fn checkout_matches(
    session: &AgentSession,
    path: &std::path::Path,
    baseline: Option<&String>,
) -> bool {
    let Some(expected) = baseline else {
        return true;
    };
    session.settings_manager().is_project_trusted()
        && crate::receipt::git_workspace_revision(path).await.as_ref() == Some(expected)
}

async fn prepare_inner(
    session: &AgentSession,
    package: &SubPmPackage,
    header: &WorkHeader,
    assignment: &str,
    cancel: Option<CancellationToken>,
    project: bool,
) -> Result<PackageResult, AgentToolError> {
    let owner = session.session_id();
    let at_home = session.on_pm_home();
    // The host observes the receiving checkout. The planner still has no
    // tools and receives neither source content nor a user-controlled path.
    let checkout = std::path::PathBuf::from(session.session_manager().get_cwd());
    let baseline = if project && session.settings_manager().is_project_trusted() {
        crate::receipt::git_workspace_revision(&checkout).await
    } else {
        None
    };
    let (phase, input) = planning_input(
        session,
        package,
        header,
        assignment,
        project,
        baseline.as_deref(),
    );
    let outcome = Box::pin(session.spawn_subagent(
        planner(session, project)?,
        SubagentRuntimeOptions {
            token_budget: Some(package.token_budget),
            ..Default::default()
        },
        input,
        cancel.clone(),
    ))
    .await
    .map_err(|error| tool_error(format!("Sub-PM failed: {error}")))?;
    session.record_worker_link(&outcome.link);
    let unchanged = checkout_matches(session, &checkout, baseline.as_ref()).await;
    let revision = charge_planner(
        session,
        header,
        &owner,
        at_home,
        cancel.as_ref(),
        outcome.usage.total_tokens,
    )
    .await?;
    if !unchanged {
        return Err(tool_error(
            "The checkout changed during Project PM planning. Review the current version. No worker started.",
        ));
    }
    if !outcome.terminal.terminal.is_success() {
        return Err(tool_error(
            "Sub-PM stopped before issuing a package. No worker started.",
        ));
    }
    let text = outcome
        .messages
        .iter()
        .rev()
        .find_map(|message| message.as_assistant())
        .and_then(|message| crate::subagent::runner::assistant_text(Some(message)))
        .unwrap_or_default();
    let mut receipt = json!({
        "role": if project { "project_pm" } else { "sub_pm" },
        "owner": owner, "phase": phase, "planningRevision": baseline,
        "projectPmId": if project { Some(format!("project-pm:{}", header.work_uid)) } else { None::<String> },
        "leadSessionId": outcome.link.child_session_id, "workUid": header.work_uid,
        "workId": header.work_id.0, "revision": revision,
        "worker": package.worker, "tokenBudget": package.token_budget,
        "leadTokens": outcome.usage.total_tokens, "leadCostUsd": outcome.usage.cost,
    });
    let steps = match decision(&text)? {
        Decision::Escalate {
            reason,
            category,
            team,
        } => {
            let advice = record_advice(project, team, &mut receipt)?;
            receipt["category"] = json!(category);
            receipt["action"] = json!("escalate");
            receipt["reason"] = json!(reason);
            session
                .append_work_control(
                    &owner,
                    if project { PROJECT_ENTRY } else { ENTRY },
                    receipt.clone(),
                )
                .map_err(tool_error)?;
            return Ok(PackageResult::Escalated(TaskOutcome {
                content: format!(
                    "Work {} · {} escalated to Personal PM. No worker started. {reason}{advice}",
                    header.work_id.0,
                    if project { "Project PM" } else { "Sub-PM" }
                ),
                details: json!({"workId": header.work_id.0, "status":"escalated", (if project {"projectPm"} else {"subPm"}):receipt}),
                is_error: true,
            }));
        }
        Decision::Dispatch { steps } => steps,
    };
    let remaining = package
        .token_budget
        .saturating_sub(outcome.usage.total_tokens);
    if remaining == 0 {
        return Err(tool_error(
            "Sub-PM exhausted its package budget. No worker started.",
        ));
    }
    receipt["action"] = json!("dispatch");
    receipt["milestones"] = json!(steps.len());
    Ok(PackageResult::Ready {
        definition: Box::new(builtin(&package.worker)?),
        steps,
        remaining,
        receipt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn package_staffing_is_advice_only_and_never_a_site_dispatch() {
        let plan: FlatTeam = serde_json::from_value(
            json!({"name":"Release","goal":"Review notes","lead":"Editor",
            "packages":[{"owner":"Editor","output":"Notes","check":"List changes"},
                        {"owner":"QA","output":"Risks","check":"List impact"}]}),
        )
        .unwrap();
        let mut receipt = json!({});
        assert!(record_advice(true, Some(plan.clone()), &mut receipt).is_err());
        let mut invalid = plan.clone();
        invalid.lead = "extra layer".into();
        assert!(record_advice(false, Some(invalid), &mut receipt).is_err());
        assert_eq!(receipt, json!({}));
        assert!(
            record_advice(false, Some(plan.clone()), &mut receipt)
                .unwrap()
                .contains("Unapproved")
        );
        assert_eq!(receipt, json!({"teamProposal":plan}));
        assert!(
            !lead_definition(true)
                .unwrap()
                .prompt
                .contains("pmp-team-charter")
        );
        assert!(
            lead_definition(false)
                .unwrap()
                .prompt
                .contains("pmp-team-charter")
        );
    }

    #[test]
    fn package_lead_has_no_tools_and_cannot_replace_the_worker_or_contract() {
        let lead = lead_definition(false).unwrap();
        assert_eq!(lead.tools, Some(ToolSelection::Tools(vec![])));
        assert_eq!(lead.max_turns, Some(1));
        assert!(decision(r#"{"action":"dispatch","steps":["test"],"worker":"root"}"#).is_err());
        assert!(decision(r#"{"action":"dispatch","steps":[]}"#).is_err());
        assert!(decision(r#"{"action":"escalate","reason":"file ownership unclear"}"#).is_ok());
        assert!(
            SubPmPackage {
                worker: "sub-pm".into(),
                token_budget: 100
            }
            .validate()
            .is_err()
        );
    }
}
