//! Keep stable tool guidance in the system prompt. Session-specific planning
//! state is a separate, append-only reminder in the authorized request.

use std::fmt::Write;

use kiana_config::settings::{PlanContextInject, PlanMode, PlanTracking, PlanningSettings};
use kiana_ext_api::system_prompt::NormalizedBuildSystemPromptOptions;

use super::super::{PlanStepStatus, SessionPlanState};
use super::{EXIT_PLAN_MODE_NAME, TODO_WRITE_NAME, UPDATE_PLAN_NAME};
use crate::subagent::task_tool::TASK_TOOL_NAME;

pub(in crate::agent_session) fn update_section(
    options: &mut NormalizedBuildSystemPromptOptions,
    settings: &PlanningSettings,
) {
    let declared = |tool: &str| {
        options.selected_tools.iter().any(|name| name == tool)
            && !options.hidden_tools.iter().any(|name| name == tool)
    };
    let tracking_tool = match settings.tracking {
        PlanTracking::UpdatePlan => Some(UPDATE_PLAN_NAME),
        PlanTracking::TodoWrite => Some(TODO_WRITE_NAME),
        PlanTracking::TaskTools => Some(TASK_TOOL_NAME),
        PlanTracking::Off => None,
    };
    let Some(tool) = tracking_tool.filter(|tool| declared(tool)) else {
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

/// Emit a note only for a tracking tool this request can actually see.
/// Plan text is user data and never promoted to system instructions.
pub(in crate::agent_session) fn reminder(
    settings: &PlanningSettings,
    state: &SessionPlanState,
    declared: impl Fn(&str) -> bool,
) -> Option<String> {
    let tracking = match settings.tracking {
        PlanTracking::UpdatePlan => UPDATE_PLAN_NAME,
        PlanTracking::TodoWrite => TODO_WRITE_NAME,
        PlanTracking::TaskTools => TASK_TOOL_NAME,
        PlanTracking::Off => return None,
    };
    if !declared(tracking) {
        return None;
    }
    let active = settings.plan_mode != PlanMode::Off && state.plan_mode;
    let mut section = String::new();
    if active {
        section.push_str(
            "You are in plan mode. Explore the workspace with read-only tools and draft an actionable plan. Include the files to change and how to verify the result.\n",
        );
        if declared(EXIT_PLAN_MODE_NAME) {
            section.push_str("Call `ExitPlanMode` when the plan is ready.\n");
        }
        section.push_str(match settings.plan_mode {
            PlanMode::Advisory => "Start implementation after leaving plan mode.\n\n",
            PlanMode::Approval => "Wait for approval before implementing the plan.\n\n",
            PlanMode::Strict => "Wait for manual approval before implementing the plan.\n\n",
            PlanMode::Off => unreachable!("plan mode rules require an active plan mode"),
        });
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
            section.push_str("Current plan steps\n");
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
