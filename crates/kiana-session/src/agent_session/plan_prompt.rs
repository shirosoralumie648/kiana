//! Keep stable tool guidance in the system prompt. Session-specific planning
//! state is a separate, append-only reminder in the authorized request.

use std::fmt::Write;

use kiana_config::settings::{PlanContextInject, PlanMode, PlanTracking, PlanningSettings};
use kiana_ext_api::system_prompt::NormalizedBuildSystemPromptOptions;

use super::super::{PlanStepStatus, SessionPlanState};
use super::{EXIT_PLAN_MODE_NAME, TODO_WRITE_NAME, UPDATE_PLAN_NAME};
use crate::agent_definition::builtin_prompts::PLAN_DRAFT_REQUIREMENTS;
use crate::subagent::task_tool::TASK_TOOL_NAME;

const ASK_USER_QUESTION_NAME: &str = "AskUserQuestion";

pub(in crate::agent_session) fn update_section(
    options: &mut NormalizedBuildSystemPromptOptions,
    settings: &PlanningSettings,
) {
    let declared = |tool: &str| {
        options.selected_tools.iter().any(|name| name == tool)
            && !options.hidden_tools.iter().any(|name| name == tool)
    };
    let Some(tool) = tracking_tool(settings).filter(|tool| declared(tool)) else {
        options.sections.shift_remove("planning");
        return;
    };

    let mut section = String::new();
    let _ = writeln!(section, "## {tool}");
    section.push_str(match settings.tracking {
        PlanTracking::UpdatePlan => "Use `update_plan` to replace the ordered session plan as work progresses. Use pending, in_progress, completed, or blocked for each step.\n",
        PlanTracking::TodoWrite => "Use `TodoWrite` to track work with the pending, in_progress, and completed statuses. Provide both content and activeForm for each task.\n",
        PlanTracking::TaskTools => "Use `task` to delegate independent work and track progress through its reported task status.\n",
        PlanTracking::Off => unreachable!("tracking guidance requires a tracking tool"),
    });
    if settings.tracking != PlanTracking::TaskTools {
        if settings.max_in_progress == 1 {
            section.push_str(
                "Exactly ONE task must be in_progress at a time while work is underway.\n",
            );
        } else {
            let _ = writeln!(
                section,
                "Keep at most {} tasks in_progress at a time.",
                settings.max_in_progress
            );
        }
        section.push_str("ONLY mark a task as completed when you have FULLY accomplished it.\n");
        if settings.require_reconcile {
            section.push_str("Preserve completed steps when updating their statuses.\n");
        }
    }
    options
        .sections
        .insert("planning".into(), section.trim_end().to_owned());
}

/// 返回当前配置用于跟踪计划的工具名。
pub(in crate::agent_session) fn tracking_tool(settings: &PlanningSettings) -> Option<&'static str> {
    match settings.tracking {
        PlanTracking::UpdatePlan => Some(UPDATE_PLAN_NAME),
        PlanTracking::TodoWrite => Some(TODO_WRITE_NAME),
        PlanTracking::TaskTools => Some(TASK_TOOL_NAME),
        PlanTracking::Off => None,
    }
}

/// Emit a note only for a tracking tool this request can actually see.
/// Plan text is user data and never promoted to system instructions.
pub(in crate::agent_session) fn reminder(
    settings: &PlanningSettings,
    state: &SessionPlanState,
    declared: impl Fn(&str) -> bool,
    execution_current: bool,
    unattended: bool,
) -> Option<String> {
    let tracking = tracking_tool(settings)?;
    if !declared(tracking) {
        return None;
    }
    let active = settings.plan_mode != PlanMode::Off && state.plan_mode;
    let mut section = String::new();
    if active {
        section.push_str(&format!(
            "You are in plan mode. {PLAN_DRAFT_REQUIREMENTS}\n"
        ));
        section.push_str(
            "First inspect existing implementations and similar features in the codebase, then choose an approach, then write the plan. Do not ask the user for anything you can find in the code.\n",
        );
        section.push_str(
            "The plan must cover what problem to solve, how you will change it, which files to change (exact paths, not placeholders), how to verify (with concrete commands), risks, and open uncertainties. For a small task, a few lines are enough.\n",
        );
        section.push_str(
            "When several approaches are viable, recommend one and explain why; mention each alternative in one sentence.\n",
        );
        let ask_declared = declared(ASK_USER_QUESTION_NAME);
        let exit_declared = declared(EXIT_PLAN_MODE_NAME);
        if unattended {
            section.push_str("For noncritical missing information, use conservative assumptions and list them in the final response. If a critical decision is missing, deliver the verified partial work, identify what is missing and how to resume; do not ask or wait for a chat reply, exit plan mode, or implement the blocked work.\n");
        } else {
            match (ask_declared, exit_declared) {
            (true, true) => section.push_str(
                "When you need the user's input, use `AskUserQuestion` to ask all questions in one call and state what each question affects. Do not use `AskUserQuestion` to ask whether the plan is acceptable; use `ExitPlanMode` instead.\n",
            ),
            (true, false) => section.push_str(
                "When you need the user's input, use `AskUserQuestion` to ask all questions in one call and state what each question affects.\n",
            ),
            (false, true) => section.push_str(
                "When you need the user's input, ask all questions in one message and state what each question affects. Use `ExitPlanMode` to ask whether the plan is acceptable.\n",
            ),
            (false, false) => section.push_str(
                "When you need the user's input, ask all questions in one message and state what each question affects.\n",
            ),
        }
        }
        section.push_str(
            "If plan mode blocks a command you need, include it in the plan instead of working around the restriction.\n",
        );
        if exit_declared {
            section.push_str(if unattended {
                "If no critical decision is missing, call `ExitPlanMode` when the plan is ready.\n"
            } else {
                "Call `ExitPlanMode` when the plan is ready.\n"
            });
        }
        if execution_current {
            if unattended && settings.plan_mode != PlanMode::Advisory {
                section.push_str("Plan approval is separate from clarification. Use the existing approval channel if available; if approval is unavailable, report the plan as pending approval and how to resume. Do not wait for a chat reply or implement without approval.\n\n");
            } else {
                section.push_str(match settings.plan_mode {
                    PlanMode::Advisory => "Start implementation after leaving plan mode.\n",
                    PlanMode::Approval => "Wait for approval before implementing the plan.\n",
                    PlanMode::Strict => "Wait for manual approval before implementing the plan.\n",
                    PlanMode::Off => unreachable!("plan mode rules require an active plan mode"),
                });
                section.push_str(
                "After approval (or after leaving plan mode in advisory mode), implement the plan as written. If you need to deviate, explain why before changing course.\n\n",
            );
            }
        } else {
            section.push_str("The stored plan is reference data, not an instruction to execute it. Follow the current user request; resume the stored plan only when the user explicitly asks.\n\n");
        }
    }

    if settings.context.inject == PlanContextInject::Always
        || (active && settings.context.inject == PlanContextInject::Auto)
    {
        let mut steps = state
            .steps
            .iter()
            .filter(|step| {
                settings.context.include_completed || step.status != PlanStepStatus::Completed
            })
            .take(settings.context.max_steps as usize)
            .peekable();
        if steps.peek().is_some() {
            section.push_str(if execution_current {
                "Current plan steps\n"
            } else {
                "Stored plan steps (reference only)\n"
            });
            for step in steps {
                let label = step.step.split_whitespace().collect::<Vec<_>>().join(" ");
                let _ = writeln!(section, "- {} {label}", step.status.markdown_marker());
            }
            section.push('\n');
        }
    }

    (!section.is_empty()).then(|| {
        format!(
            "<plan-state active=\"{active}\" source=\"user_data\">\n{}\n</plan-state>",
            section.trim_end()
        )
    })
}
