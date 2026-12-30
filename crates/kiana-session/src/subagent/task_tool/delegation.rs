//! 解析委派任务与工作包，按分配结果选择执行者，将运行结果交回 task 工具。

use super::*;

/// 在会话线程上执行一次真实委派（由 `TaskDelegator` 的会话实现调用）。
pub async fn run_delegation(
    session: &AgentSession,
    request: TaskRequest,
    cancel: Option<CancellationToken>,
) -> Result<TaskOutcome, AgentToolError> {
    run_delegation_with_options(session, request, cancel, WorkOptions::default()).await
}

pub(crate) async fn run_delegation_with_options(
    session: &AgentSession,
    request: TaskRequest,
    cancel: Option<CancellationToken>,
    work_options: WorkOptions,
) -> Result<TaskOutcome, AgentToolError> {
    run_delegation_and_reply(session, request, cancel, work_options, None)
        .await
        .map(|(report, _)| report)
}

/// Keep the actual final answer separate from host diagnostics, evidence,
/// extra PM instructions and the machine-readable result sent to the parent.
pub(crate) async fn run_delegation_and_reply(
    session: &AgentSession,
    mut request: TaskRequest,
    cancel: Option<CancellationToken>,
    work_options: WorkOptions,
    tools: Option<&[String]>,
) -> Result<(TaskOutcome, Option<String>), AgentToolError> {
    if tools.is_some_and(|cap| {
        request.run_in_background || cap.is_empty() || !crate::personal_home::team::valid_tools(cap)
    }) {
        return Err(tool_error("Invalid team worker tool scope"));
    }
    let mut assignment = Assignment::authorize(session, &request, work_options).await?;
    if let Some(escalation) = assignment
        .bind_contract(session, &mut request, cancel.clone())
        .await?
    {
        return Ok((escalation, None));
    }
    assignment.prepare_package(session, request.final_submission)?;
    if request.run_in_background {
        assignment
            .background(session, request, cancel)
            .await
            .map(|report| (report, None))
    } else {
        assignment.foreground(session, request, cancel, tools).await
    }
}

struct PackageDispatch {
    definition: Box<crate::agent_definition::AgentDefinition>,
    remaining: u64,
    receipt: Value,
}

struct Assignment {
    agent: String,
    prompt: String,
    engagement: engagement::EngagementDecision,
    runtime_options: crate::subagent::SubagentRuntimeOptions,
    work_options: WorkOptions,
    turn_cap: Option<u32>,
    package_dispatch: Option<PackageDispatch>,
}

async fn resolve_target_and_route(
    session: &AgentSession,
    request: &TaskRequest,
    mut target: Option<WorkId>,
    is_pm: bool,
) -> Result<(Option<WorkId>, engagement::EngagementDecision), AgentToolError> {
    if !is_pm {
        return Ok((
            target,
            classify_engagement(session, request, false, false, false),
        ));
    }
    session.check_pm_assignment(target).map_err(tool_error)?;
    let existing = target.is_some();
    if session.on_pm_home() && target.is_none() {
        let objective = if request.description.is_empty() {
            request.prompt.clone()
        } else {
            request.description.clone()
        };
        let header = session
            .create_pm_work(objective, request.acceptance_criteria.clone())
            .await
            .map_err(|error| tool_error(format!("Cannot create Work: {error}")))?;
        target = Some(header.work_id);
    }
    let work_id = target.ok_or_else(|| tool_error("PM delegation has no Work route target"))?;
    let header = session
        .work_engine()
        .status(work_id)
        .await
        .map_err(|error| tool_error(error.to_string()))?;
    if !header.is_writable_by(&session.session_id()) {
        return Err(tool_error("Work is not writable by the current session"));
    }
    // Use the same verified header for classification and its journal entry.
    // Only a Project PM decision can carry governance across short follow-ups.
    let known_project = existing && session.project_report(&header).is_some();
    let mut engagement = classify_engagement(session, request, true, existing, known_project);
    if request.subagent_type.is_none()
        && request.sub_pm.is_none()
        && !request.resumable
        && !engagement.is_project()
    {
        engagement.worker = session.recommend_worker(&request.prompt).await;
    }
    let mut route = engagement.details(true);
    route["event"] = json!("planned");
    route["sessionId"] = json!(session.session_id());
    route["workId"] = json!(work_id.0);
    route["parentTurnId"] = json!(session.current_turn_id());
    route["workUid"] = json!(header.work_uid);
    let project_route = engagement.is_project() && request.sub_pm.is_none();
    route["requiresProjectPm"] = json!(project_route);
    route["handoff"] = json!(if request.sub_pm.is_some() {
        "sub_pm_to_worker"
    } else if project_route {
        "pending_project_pm"
    } else {
        "direct_worker"
    });
    session
        .append_work_control(&session.session_id(), engagement::ROUTE_ENTRY, route)
        .map_err(tool_error)?;
    Ok((target, engagement))
}

fn classify_engagement(
    session: &AgentSession,
    request: &TaskRequest,
    is_pm: bool,
    existing: bool,
    known_project: bool,
) -> engagement::EngagementDecision {
    engagement::classify(
        &request.description,
        &request.prompt,
        &request.acceptance_criteria,
        is_pm,
        existing,
        request.sub_pm.is_some(),
        request.run_in_background,
    )
    .with_project_history(known_project)
    .with_preferences(if is_pm {
        session.settings_manager().get_work_engagement_settings()
    } else {
        kiana_config::settings::WorkEngagementSettings::default()
    })
    .constrain_for_request(
        request.resumable,
        matches!(
            request.subagent_type.as_deref(),
            None | Some("general-purpose" | "explore" | "reviewer")
        ),
    )
}

impl Assignment {
    /// Validate caller, role and execution channel before allocating a new
    /// Work. A question at Home, or an unavailable queue, creates no record.
    async fn authorize(
        session: &AgentSession,
        request: &TaskRequest,
        mut work_options: WorkOptions,
    ) -> Result<Self, AgentToolError> {
        let agent = request
            .subagent_type
            .clone()
            .unwrap_or_else(|| "general-purpose".to_string());
        let store = session.durable_work_store();
        let session_dir = if request.resumable {
            let store = store.as_ref().ok_or_else(|| {
                tool_error("work_store_unavailable: resumable work requires a durable work store")
            })?;
            work_options.recovery = crate::subagent::WorkRecovery::Resume;
            Some(
                store
                    .offline_session_path(&session.session_id())
                    .join("worker-transcripts"),
            )
        } else {
            None
        };
        let is_pm =
            session.prompt_mode() == kiana_resources::system_prompt::PromptMode::WorkMasterPm;
        if is_pm
            && request
                .acceptance_criteria
                .iter()
                .all(|c| c.trim().is_empty())
        {
            return Err(tool_error(
                "acceptance_criteria is required: state deterministic checks (e.g. `tests_passed:cargo test`, `file:src/lib.rs exists`) so the result can be verified",
            ));
        }
        let focused = session.active_work();
        if let Some(package) = &request.sub_pm {
            if !is_pm || agent != "sub-pm" || request.run_in_background || request.resumable {
                return Err(tool_error(
                    "Sub-PM requires a foreground project PM assignment, subagent_type=sub-pm and no resumable authority",
                ));
            }
            package.validate()?;
        } else if is_pm && agent == "sub-pm" {
            return Err(tool_error(
                "Sub-PM requires explicit sub_pm.worker and sub_pm.token_budget",
            ));
        }
        if !is_pm && (request.work_id.is_some() || request.final_submission) {
            return Err(tool_error(
                "Only the project PM may target a Work or request its verification",
            ));
        }
        if is_pm && store.is_none() {
            return Err(tool_error("PM delegation requires a durable Work ledger"));
        }
        if is_pm && focused.is_none() && !session.on_pm_home() {
            // Never silently allocate a numeric Work for a UID-only ledger entry.
            return Err(tool_error(
                "The focused Work requires a governed workflow with its stable UID",
            ));
        }
        if request.work_id.is_some() && !session.on_pm_home() && request.work_id != focused {
            return Err(tool_error("The requested task belongs to a different Work"));
        }
        if request.run_in_background {
            if session.background_task_manager().is_none() {
                return Err(tool_error(
                    "background_continuity_unavailable: background work requires continuity.background",
                ));
            }
            if store.is_none() {
                return Err(tool_error(
                    "work_store_unavailable: background work requires a durable work store",
                ));
            }
        }
        let (target, engagement) =
            resolve_target_and_route(session, request, focused.or(request.work_id), is_pm).await?;
        let runtime_options = crate::subagent::SubagentRuntimeOptions {
            session_dir,
            acceptance_criteria: request.acceptance_criteria.clone(),
            pm_assignment: is_pm,
            pm_verify_on_completion: is_pm && request.run_in_background && request.final_submission,
            follow_up: work_options.follow_up.clone(),
            ..Default::default()
        };
        work_options.approval = if session.worker_approval_available() && store.is_some() {
            crate::subagent::WorkApproval::Interactive
        } else {
            crate::subagent::WorkApproval::Headless
        };
        work_options.work_id = target;
        // Project PM 委派默认严格：Worker 成功只是提交，Unverified/Failed 都拒绝。
        // 普通 Agent 的委派不要求验收条件，没有自动检查时记 Unverified 而不是失败。
        work_options.acceptance_policy = if is_pm {
            crate::subagent::WorkAcceptancePolicy::RequirePassed
        } else {
            crate::subagent::WorkAcceptancePolicy::AllowUnverified
        };
        work_options.store = store.map(|store| store as Arc<dyn crate::subagent::WorkStore>);

        Ok(Self {
            agent: engagement.worker.map(String::from).unwrap_or(agent),
            prompt: request.prompt.clone(),
            engagement,
            runtime_options,
            work_options,
            turn_cap: None,
            package_dispatch: None,
        })
    }

    /// A Sub-PM escalation is final for this assignment. Only a validated
    /// package can proceed to the worker and use the remaining token budget.
    async fn background(
        self,
        session: &AgentSession,
        request: TaskRequest,
        cancel: Option<CancellationToken>,
    ) -> Result<TaskOutcome, AgentToolError> {
        let Self {
            agent,
            prompt,
            engagement,
            runtime_options,
            work_options,
            package_dispatch,
            turn_cap,
        } = self;
        let degradation_reason =
            crate::work_d0::routing_types::DegradationReason::DefaultSerial.as_str();
        let parent_turn_id = session.current_turn_id();
        let is_pm = runtime_options.pm_assignment;
        let (definition, package_receipt) = if let Some(dispatch) = package_dispatch {
            (*dispatch.definition, Some(dispatch.receipt))
        } else {
            (
                session
                    .load_subagent_definition(&agent)
                    .map_err(|e| tool_error(format!("task_launch_rejected: {e}")))?,
                None,
            )
        };
        let handle = Box::pin(session.spawn_subagent_with_work_in_background(
            bounded(definition, turn_cap),
            runtime_options,
            prompt,
            cancel,
            work_options,
        ))
        .await;
        let handle =
            handle.map_err(|error| tool_error(format!("task_launch_rejected: {error}")))?;
        let mut details = json!({
            "background": true,
            "verificationRequested": request.final_submission,
            "taskId": handle.task_id,
            "workId": handle.work_id.0,
            "runId": handle.run_id.0,
            "generation": 1,
            "degradationReason": degradation_reason,
            "outputPath": handle.output_path.to_string_lossy(),
            "isolation": null,
            "agent": agent,
            "description": request.description,
            "parentTurnId": parent_turn_id,
            "status": "background",
            "acceptanceCriteria": request.acceptance_criteria,
            "persisted": true,
            "engagement": engagement.details(is_pm),
        });
        if let Some(mut receipt) = package_receipt {
            if receipt["role"] == "project_pm" {
                details["engagement"]["executionPath"] = json!("project_pm_then_worker");
                receipt["action"] = json!("worker_started");
                receipt["taskId"] = json!(&handle.task_id);
                // The launch is already committed. A journal error must not
                // cause the caller to retry a worker that is still running.
                if let Err(error) = session.append_work_control(
                    receipt["owner"].as_str().unwrap_or_default(),
                    super::PROJECT_ENTRY,
                    receipt.clone(),
                ) {
                    session.record_continuity_diagnostic(format!(
                        "Cannot record Project PM launch: {error}"
                    ));
                    details["receiptError"] = json!(error);
                }
                details["projectPm"] = receipt;
            } else {
                details["subPm"] = receipt;
                details["engagement"]["executionPath"] = json!("sub_pm_then_worker");
            }
        }
        Ok(TaskOutcome {
            content: format!(
                "task {} queued in the background (agent `{agent}`, work {}, run {})",
                handle.task_id, handle.work_id.0, handle.run_id.0
            ),
            details,
            is_error: false,
        })
    }

    async fn foreground(
        self,
        session: &AgentSession,
        request: TaskRequest,
        cancel: Option<CancellationToken>,
        tools: Option<&[String]>,
    ) -> Result<(TaskOutcome, Option<String>), AgentToolError> {
        let Self {
            agent,
            prompt,
            engagement,
            runtime_options,
            work_options,
            package_dispatch,
            turn_cap,
        } = self;
        let is_pm = runtime_options.pm_assignment;
        let persisted = work_options.store.is_some();
        let parent_turn_id = session.current_turn_id();
        let auto_apply_cancel = cancel.clone();
        let (outcome, lead) = launch_foreground(
            session,
            (&agent, tools, turn_cap),
            runtime_options,
            prompt,
            cancel,
            work_options,
            package_dispatch,
        )
        .await?;

        let final_submission = request.final_submission;
        let work_id = outcome.result.work_id;
        let run_id = outcome.result.run_id.clone();
        let worker_status = outcome.result.terminal.status().to_owned();
        let retained_isolation = outcome.result.isolation.clone();
        let denied = matches!(
            &outcome.result.terminal,
            WorkTerminal::Failed { stop_reason: Some(reason), .. } if matches!(reason.as_str(), "permission_denied" | "approval_expired")
        );
        let (mut report, reply) = foreground_task_outcome(
            session,
            request,
            agent,
            parent_turn_id,
            persisted,
            engagement.details(is_pm),
            outcome,
        );
        crate::subagent::isolation::handoff::maybe_auto_apply(
            session,
            &mut report,
            retained_isolation,
            auto_apply_cancel,
        )
        .await;
        if is_pm {
            report.content.push_str(&format!(
                "\n\nWork {} · Run {} · {}",
                work_id.0,
                run_id.as_ref().map_or("unknown", |run| run.0.as_str()),
                report.details["status"].as_str().unwrap_or("unknown")
            ));
        }
        if final_submission
            && report.details["persisted"] == true
            && let Some(run_id) = run_id
        {
            append_verification(session, work_id, &run_id, &mut report).await;
        }
        if let Some(receipt) = lead {
            outcome::append_package_result(session, &mut report, receipt, &worker_status);
        }
        if is_pm && (denied || final_submission) {
            session.note_pm_delivery(work_id, report.is_error, denied);
            if denied {
                report.content.push_str("\nReport this permission blocker and the unverified result to the user. Wait for a new decision before retrying.");
            } else if report.is_error {
                report.content.push_str(&format!(
                    "\nFor corrections keep work_id={} and the original checks. Do not create a replacement Work.",
                    work_id.0
                ));
            }
        }
        Ok((report, reply))
    }
}

async fn launch_foreground(
    session: &AgentSession,
    worker: (&str, Option<&[String]>, Option<u32>),
    runtime_options: crate::subagent::SubagentRuntimeOptions,
    prompt: String,
    cancel: Option<CancellationToken>,
    work_options: WorkOptions,
    package_dispatch: Option<PackageDispatch>,
) -> Result<(crate::subagent::WorkRunOutcome, Option<Value>), AgentToolError> {
    use crate::subagent::{CanonicalToolId, ToolSelection};
    let (agent, tools, turn_cap) = worker;
    let (mut definition, lead) = if let Some(package) = package_dispatch {
        (*package.definition, Some(package.receipt))
    } else {
        let definition = session
            .load_subagent_definition(agent)
            .map_err(|e| tool_error(format!("task_launch_rejected: {e}")))?;
        (definition, None)
    };
    if let Some(allowed) = tools {
        // Preserve narrower local definitions, deny rules, and the parent policy.
        // Staged definitions can resolve additional workers outside this cap.
        if definition.stages.is_some() {
            return Err(tool_error(
                "Team assignments require a single execution worker",
            ));
        }
        let tools = allowed
            .iter()
            .filter(|name| {
                definition
                    .tools
                    .as_ref()
                    .is_none_or(|set| set.allows(&CanonicalToolId::parse(name), name))
            })
            .cloned();
        definition.tools = Some(ToolSelection::from_items(tools));
    }
    Box::pin(session.spawn_subagent_with_work(
        bounded(definition, turn_cap),
        runtime_options,
        prompt,
        cancel,
        work_options,
    ))
    .await
    .map(|outcome| (outcome, lead))
    .map_err(|error| tool_error(format!("task_launch_rejected: {error}")))
}

mod contract;
mod outcome;
use outcome::{append_verification, foreground_task_outcome};

/// A Work cap may narrow an agent's own definition but cannot raise it.
fn bounded(
    mut definition: crate::agent_definition::AgentDefinition,
    cap: Option<u32>,
) -> crate::agent_definition::AgentDefinition {
    if let Some(limit) = cap {
        definition.max_turns = Some(definition.max_turns.unwrap_or(limit).min(limit));
    }
    definition
}
