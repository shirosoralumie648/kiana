use std::fmt::{Display, Write};

use kiana_session::fleet::{AgentSnapshot, AgentTree, CancelPolicy, Fleet, SpawnRequest};
use kiana_session::panel_commands::sanitize_status_text;
use kiana_session::work_engine::WorkEngine;
use kiana_session::workflow::{GateDecision, WorkflowRun, WorkflowStatus};

use super::InteractiveMode;

pub(in crate::interactive_mode) fn work_engine_subcommands(name: &str) -> &'static [&'static str] {
    match name {
        "fleet" => &["status", "list", "dispatch", "cancel"],
        "workflow" => &[
            "list", "status", "start", "resume", "cancel", "approve", "rerun",
        ],
        "charter" => &["show", "list", "set"],
        _ => &[],
    }
}

impl InteractiveMode {
    pub(super) fn try_dispatch_work_engine_command(&mut self, text: &str) -> bool {
        let (name, args) = split_argument(text);
        let Some(name) = name.strip_prefix('/') else {
            return false;
        };
        if work_engine_subcommands(name).is_empty() {
            return false;
        }
        let weak = self.downgrade();
        let name = name.to_owned();
        let args = args.to_owned();
        tokio::task::spawn_local(async move {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let mut mode = InteractiveMode { inner };
            let session = mode.session();
            let engine = session.work_engine();
            let refusal = session.execution_refusal();
            let output = match name.as_str() {
                "fleet" => fleet_command(&mode, &engine, &args, refusal).await,
                "workflow" => workflow_command(&mode, &engine, &args, refusal).await,
                "charter" => charter_command(&engine, &args),
                _ => unreachable!("checked Work command"),
            };
            match output {
                Ok(output) => mode.show_panel_text(&output),
                Err(error) => mode.show_warning(&error),
            }
        });
        true
    }

    fn retain_work_fleet(&self, engine: &WorkEngine) -> Result<Fleet, String> {
        let session = self.session();
        let scope = (session.session_id(), session.session_cwd());
        let mut inner = self.inner.borrow_mut();
        let slot = &mut inner.workbench_ui.fleet;
        if let Some((current, fleet)) = slot.as_ref()
            && *current == scope
        {
            return Ok(fleet.clone());
        }
        slot.take();
        let fleet = engine.fleet().map_err(display_error)?;
        *slot = Some((scope, fleet.clone()));
        Ok(fleet)
    }
}

async fn fleet_command(
    mode: &InteractiveMode,
    engine: &WorkEngine,
    args: &str,
    refusal: Option<&str>,
) -> Result<String, String> {
    let (command, rest) = split_argument(args);
    match (command, rest) {
        ("" | "list" | "status", "") => {
            let fleet = mode.retain_work_fleet(engine)?;
            let mut output = String::from("Fleet");
            if let Some(limit) = engine.authority().rules.max_budget_usd {
                let _ = write!(output, " · worker budget ceiling ${limit:.4}");
            }
            let tree = fleet.list();
            if tree.is_empty() {
                output.push_str("\n  No fleet workers.");
            }
            format_tree(&mut output, &tree, 1);
            Ok(output)
        }
        ("status", id) => {
            let id = uuid::Uuid::parse_str(id).map_err(display_error)?;
            let worker = mode
                .retain_work_fleet(engine)?
                .inspect(id)
                .map_err(display_error)?;
            Ok(format_worker(&worker))
        }
        ("dispatch", rest) => {
            let (role, task) = split_argument(rest);
            if role.is_empty() || task.is_empty() {
                return Err("Usage: /fleet dispatch <role> <task>".into());
            }
            ensure_execution(refusal)?;
            let fleet = mode.retain_work_fleet(engine)?;
            let id = engine
                .dispatch(&fleet, SpawnRequest::new(role, task))
                .await
                .map_err(display_error)?;
            Ok(format!(
                "Dispatched fleet worker {id} ({})",
                sanitize_status_text(role)
            ))
        }
        ("cancel", id) if !id.is_empty() => {
            ensure_execution(refusal)?;
            let id = uuid::Uuid::parse_str(id).map_err(display_error)?;
            mode.retain_work_fleet(engine)?
                .cancel(id, CancelPolicy::Retain)
                .await
                .map_err(display_error)?;
            Ok(format!("Cancelled fleet worker {id}"))
        }
        _ => Err("Usage: /fleet [list|status [id]|dispatch <role> <task>|cancel <id>]".into()),
    }
}

fn format_tree(output: &mut String, nodes: &[AgentTree], depth: usize) {
    for node in nodes {
        let _ = write!(
            output,
            "\n{}{}",
            "  ".repeat(depth),
            format_worker(&node.agent)
        );
        format_tree(output, &node.children, depth + 1);
    }
}

fn format_worker(worker: &AgentSnapshot) -> String {
    let approval = if worker.needs_approval {
        " · needs approval"
    } else {
        ""
    };
    format!(
        "{} · {} · {:?} · {} tokens · ${:.4}{}",
        worker.agent_id,
        sanitize_status_text(&worker.role),
        worker.status,
        worker.tokens,
        worker.cost_usd,
        approval,
    )
}

async fn workflow_command(
    mode: &InteractiveMode,
    engine: &WorkEngine,
    args: &str,
    refusal: Option<&str>,
) -> Result<String, String> {
    let (command, id) = split_argument(args);
    match (command, id) {
        ("" | "list", "") => {
            let runs = engine.workflow_runs().map_err(display_error)?;
            let definitions = engine.workflow_ids().map_err(display_error)?;
            Ok(format!(
                "{}\n{}",
                format_ids("Workflow runs", &runs),
                format_ids("Workflow definitions", &definitions),
            ))
        }
        ("status", id) if !id.is_empty() => {
            let status = engine.workflow_status(id).map_err(display_error)?;
            Ok(format!("Workflow {id} · {}", workflow_status(status)))
        }
        ("start", id) if !id.is_empty() => {
            ensure_execution(refusal)?;
            let definition = engine.workflow_definition(id).map_err(display_error)?;
            let fleet = mode.retain_work_fleet(engine)?;
            let run_id = uuid::Uuid::new_v4().to_string();
            let run = engine
                .start_workflow(&fleet, definition, &run_id, serde_json::json!({}))
                .map_err(display_error)?;
            drive_workflow(mode, engine.clone(), run);
            Ok(format!("Started workflow {run_id}"))
        }
        ("resume", id) if !id.is_empty() => {
            ensure_execution(refusal)?;
            let fleet = mode.retain_work_fleet(engine)?;
            let run = engine.resume_workflow(&fleet, id).map_err(display_error)?;
            let run_id = run.id().to_owned();
            drive_workflow(mode, engine.clone(), run);
            Ok(format!("Resumed workflow {run_id}"))
        }
        ("cancel", id) if !id.is_empty() => {
            engine.cancel_workflow(id).map_err(display_error)?;
            Ok(format!("Cancelled workflow {id}"))
        }
        ("approve", arguments) if !arguments.is_empty() => {
            ensure_execution(refusal)?;
            let (id, output) = split_argument(arguments);
            let output = (!output.is_empty()).then(|| kiana_json::parse_native(output))
                .transpose().map_err(display_error)?;
            let fleet = mode.retain_work_fleet(engine)?;
            let run = engine.resume_workflow(&fleet, id).map_err(display_error)?;
            run.decide_gate_async(GateDecision::Approve { output })
                .await
                .map_err(display_error)?;
            let run_id = run.id().to_owned();
            drive_workflow(mode, engine.clone(), run);
            Ok(format!("Approved workflow {run_id}"))
        }
        ("rerun", arguments) => {
            let (id, node) = split_argument(arguments);
            if id.is_empty() || node.is_empty() {
                return Err("Usage: /workflow rerun <id> <node>".into());
            }
            ensure_execution(refusal)?;
            let fleet = mode.retain_work_fleet(engine)?;
            let run = engine.resume_workflow(&fleet, id).map_err(display_error)?;
            run.replay_node_async(node).await.map_err(display_error)?;
            let run_id = run.id().to_owned();
            drive_workflow(mode, engine.clone(), run);
            Ok(format!("Rerunning workflow {run_id} from {}", sanitize_status_text(node)))
        }
        _ => Err("Usage: /workflow [list|status <id>|start <definition>|resume <id>|cancel <id>|approve <id> [output-json]|rerun <id> <node>]".into()),
    }
}

fn drive_workflow(mode: &InteractiveMode, engine: WorkEngine, run: WorkflowRun) {
    let ui = mode.downgrade();
    let session_id = mode.session().session_id();
    tokio::task::spawn_local(async move {
        let result = engine.advance_workflow(&run).await;
        if let Some(inner) = ui.upgrade() {
            let mut mode = InteractiveMode { inner };
            if mode.session().session_id() != session_id {
                return;
            }
            let id = sanitize_status_text(run.id());
            match result {
                Ok(WorkflowStatus::Running { .. } | WorkflowStatus::Ready) => {}
                Ok(status @ WorkflowStatus::Failed { .. }) => {
                    mode.show_warning(&format!("Workflow {id} · {}", workflow_status(status)));
                }
                Ok(status) => {
                    mode.show_panel_text(&format!("Workflow {id} · {}", workflow_status(status)));
                }
                Err(error) => {
                    mode.show_warning(&format!("Workflow {id} · {}", display_error(error)))
                }
            }
        }
    });
}

fn workflow_status(status: WorkflowStatus) -> String {
    match status {
        WorkflowStatus::Ready => "ready".into(),
        WorkflowStatus::Running { node_id } => {
            format!("running · {}", sanitize_status_text(&node_id))
        }
        WorkflowStatus::Paused => "paused".into(),
        WorkflowStatus::AwaitingHuman(gate) => {
            format!(
                "awaiting approval · {}",
                sanitize_status_text(&gate.node_id)
            )
        }
        WorkflowStatus::Failed { node_id, message } => format!(
            "failed · {} · {}",
            sanitize_status_text(&node_id),
            sanitize_status_text(&message),
        ),
        WorkflowStatus::Finished { outcome, .. } => format!("finished · {outcome:?}"),
    }
}

fn charter_command(engine: &WorkEngine, args: &str) -> Result<String, String> {
    let (command, role) = split_argument(args);
    match (command, role) {
        ("" | "show", "") => {
            let mut output = format!("Prompt mode · {:?}", engine.prompt_mode());
            if let Some(active) = engine.active_charter().map_err(display_error)? {
                let charter = active.charter;
                let _ = write!(
                    output,
                    "\nActive charter {} ({}) · {}",
                    sanitize_status_text(&charter.charter_id),
                    sanitize_status_text(&charter.base_template),
                    sanitize_status_text(&charter.mission),
                );
            }
            Ok(output)
        }
        ("list", "") => {
            let roles: Vec<_> = engine
                .roles()
                .into_iter()
                .map(|role| role.role.id)
                .collect();
            let charters = engine.charter_ids().map_err(display_error)?;
            Ok(format!(
                "{}\n{}",
                format_ids("Roles", &roles),
                format_ids("Saved charters", &charters)
            ))
        }
        ("set", role) if !role.is_empty() => {
            let active = engine.set_active_charter(role).map_err(display_error)?;
            Ok(format!(
                "Active charter {} ({})",
                sanitize_status_text(&active.charter.charter_id),
                sanitize_status_text(&active.charter.base_template),
            ))
        }
        _ => Err("Usage: /charter [show|list|set <role>]".into()),
    }
}

fn format_ids(title: &str, ids: &[String]) -> String {
    let mut output = title.to_owned();
    if ids.is_empty() {
        output.push_str("\n  (none)");
    }
    for id in ids {
        let _ = write!(output, "\n  {}", sanitize_status_text(id));
    }
    output
}

fn split_argument(args: &str) -> (&str, &str) {
    let args = args.trim();
    let (word, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
    (word, rest.trim())
}

fn display_error(error: impl Display) -> String {
    sanitize_status_text(&error.to_string())
}

fn ensure_execution(refusal: Option<&str>) -> Result<(), String> {
    refusal.map_or(Ok(()), |reason| Err(sanitize_status_text(reason)))
}
