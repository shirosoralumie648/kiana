//! `/flow` 的会话侧实现：列出、预览、运行、状态、人工确认、继续与停止。
//! 执行与检查点由 `workflow` 运行时提供；`panel_commands::execute_headless` 把 `/flow` 与 `/workflow` 都指到这里。

use super::*;
use crate::workflow::GateDecision;
use tokio_util::sync::CancellationToken;

mod format;
use format::*;

const USAGE: &str = "用法：/flow list | preview <name> | run <name> [key=value ...] | run --yes <name> [key=value ...] | status [run] | resume <run> [--pause-id ID] [--retry] | approve <run> | stop <run>";

/// 执行一条 `/flow` 子命令，返回要展示给用户的文本；`/flow run` 执行到一半时可以被取消令牌中断。
pub(crate) async fn execute_with_cancel(
    session: &crate::AgentSession,
    args: &str,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let engine = session.work_engine();
    let args = args.trim();
    let (command, rest) = match args.split_once(char::is_whitespace) {
        Some((command, rest)) => (command, rest.trim()),
        None => (args, ""),
    };
    let result = match command {
        "" | "list" => list(&engine),
        "preview" => preview(session, &engine, rest),
        "run" => run(session, &engine, rest, cancel).await,
        "status" => status(&engine, rest),
        "resume" => resume(session, &engine, rest, cancel).await,
        "approve" => approve(session, &engine, rest, cancel).await,
        "stop" => stop(&engine, rest),
        other => Err(format!("未知的 /flow 子命令：{other}\n{USAGE}")),
    };
    result
        .map(|text| sanitize_multiline(&text))
        .map_err(|text| sanitize_multiline(&text))
}

fn error_text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn first_word(text: &str) -> &str {
    text.split_whitespace().next().unwrap_or("")
}

fn require_run_arg<'a>(rest: &'a str, command: &str) -> Result<&'a str, String> {
    let value = first_word(rest);
    if value.is_empty() {
        return Err(format!("/flow {command} 需要一个 run id\n{USAGE}"));
    }
    Ok(value)
}

fn require_trusted(session: &crate::AgentSession) -> Result<(), String> {
    if session.settings_manager().is_project_trusted() {
        Ok(())
    } else {
        Err("项目未信任，流程里的命令不会运行。请先运行 /trust 确认信任这个项目。".to_string())
    }
}

fn lookup_definition(engine: &WorkEngine, name: &str) -> Result<WorkflowDefinition, String> {
    match engine.workflow_definition(name) {
        Ok(definition) => Ok(definition),
        Err(error) => {
            if engine.workflow_ids().is_ok_and(|ids| ids.is_empty()) {
                Err(format!(
                    "项目里还没有流程。把 examples/workflows/*.yaml 复制到 .kiana/workflows/ 就能用。\n{error}"
                ))
            } else {
                Err(error_text(error))
            }
        }
    }
}

fn run_definition_name(engine: &WorkEngine, run_id: &str) -> String {
    engine
        .load_run(run_id)
        .ok()
        .and_then(|saved| {
            saved
                .definition
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "?".to_string())
}

fn run_state_label(engine: &WorkEngine, run_id: &str) -> String {
    if engine.load_run(run_id).is_ok_and(|saved| saved.cancelled) {
        return "已取消".to_string();
    }
    match engine.workflow_status(run_id) {
        Ok(status) => status_label(&status),
        Err(error) => error.to_string(),
    }
}

fn list(engine: &WorkEngine) -> Result<String, String> {
    let ids = engine.workflow_ids().map_err(error_text)?;
    if ids.is_empty() {
        return Ok(
            "项目里还没有流程。把 examples/workflows/*.yaml 复制到 .kiana/workflows/ 就能用。"
                .to_string(),
        );
    }
    let mut lines = Vec::new();
    for id in ids {
        let definition = match engine.workflow_definition(&id) {
            Ok(definition) => definition,
            Err(error) => {
                lines.push(format!("{id}：读不出来：{error}"));
                continue;
            }
        };
        let steps = definition_nodes(&definition).len();
        let suffix = match engine.latest_workflow_run(&id, None) {
            Ok(Some(run_id)) => format!(
                " · 最近一次 {run_id} · {}",
                run_state_label(engine, &run_id)
            ),
            Ok(None) => " · 还没有运行过".to_string(),
            Err(error) => format!(" · 状态读不出来：{error}"),
        };
        lines.push(format!(
            "{id}：{}（{steps} 步）{suffix}",
            definition_description(&definition)
        ));
    }
    Ok(lines.join("\n"))
}

fn preview(
    session: &crate::AgentSession,
    engine: &WorkEngine,
    rest: &str,
) -> Result<String, String> {
    let name = first_word(rest);
    if name.is_empty() {
        return Err(format!("/flow preview 需要一个流程名\n{USAGE}"));
    }
    let definition = lookup_definition(engine, name)?;
    Ok(preview_for_session(session, engine, &definition))
}

fn preview_for_session(
    session: &crate::AgentSession,
    engine: &WorkEngine,
    definition: &WorkflowDefinition,
) -> String {
    // An unattached Fleet avoids opening the durable Fleet or acquiring its lease.
    // This is an estimate; actual admission can differ and must recheck authority.
    let fleet = session.work_fleet(engine.authority());
    let host = engine.workflow_host(&fleet).ok();
    preview_text_with_host(definition, host.as_ref())
}

async fn run(
    session: &crate::AgentSession,
    engine: &WorkEngine,
    rest: &str,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let (rest, confirmed) = match rest.split_once(char::is_whitespace) {
        Some(("--yes", after)) => (after.trim_start(), true),
        None if rest == "--yes" => ("", true),
        _ => (rest, false),
    };
    let (name, values) = match rest.split_once(char::is_whitespace) {
        Some((name, values)) => (name, values.trim()),
        None => (rest, ""),
    };
    if name.is_empty() {
        return Err(format!("/flow run 需要一个流程名\n{USAGE}"));
    }
    require_trusted(session)?;
    let definition = lookup_definition(engine, name)?;
    let inputs = parse_inputs(&definition, values)?;
    let missing = missing_required_inputs(&definition, &inputs);
    if !missing.is_empty() {
        let example = missing
            .iter()
            .map(|key| format!("{key}=..."))
            .collect::<Vec<_>>()
            .join(" ");
        return Err(format!(
            "缺少必填输入：{}\n{}\n{USAGE}\n例如：/flow run --yes {name} {example}",
            missing.join("、"),
            preview_for_session(session, engine, &definition)
        ));
    }
    check_input_types(&definition, &inputs)?;
    let preview = preview_for_session(session, engine, &definition);
    if !confirmed {
        return Ok(format!(
            "{preview}\n\n还没开始。确认后运行：/flow run --yes {name}{}",
            if values.is_empty() {
                String::new()
            } else {
                format!(" {values}")
            }
        ));
    }
    let fleet = engine.fleet().map_err(error_text)?;
    let run_id = new_run_id(engine, name);
    let run = match engine.start_project_workflow(&fleet, definition, &run_id, inputs) {
        Ok(run) => run,
        // WorkEngineError::State 只有文本，撞名来自 start_with_owner 的 "already exists"。
        Err(WorkEngineError::State(message)) if message.contains("already exists") => {
            return Err(format!(
                "流程 run id 撞名了（{run_id}）：{message}\n请再运行一次。"
            ));
        }
        Err(error) => return Err(format!("{error}\n流程 {run_id} 没有启动。\n{preview}")),
    };
    let status = engine
        .advance_workflow_with_cancel(&run, cancel)
        .await
        .map_err(|error| {
            format!("{error}\n流程 {run_id} 已保存，可用 /flow status {run_id} 查看。\n{preview}")
        })?;
    Ok(describe_with_preview(&preview, &run, &status))
}

fn describe_with_preview(preview: &str, run: &WorkflowRun, status: &WorkflowStatus) -> String {
    format!("{preview}\n\n{}", describe_run(run.id(), status))
}

fn status(engine: &WorkEngine, rest: &str) -> Result<String, String> {
    let target = first_word(rest);
    if target.is_empty() {
        let runs = engine.workflow_runs().map_err(error_text)?;
        if runs.is_empty() {
            return Ok(
                "还没有运行过流程。用 /flow run <name> 看步骤，再加 --yes 开始。".to_string(),
            );
        }
        let mut lines = Vec::new();
        for run_id in runs {
            lines.push(format!(
                "{run_id} · {} · {}",
                run_definition_name(engine, &run_id),
                run_state_label(engine, &run_id)
            ));
        }
        return Ok(lines.join("\n"));
    }
    let (id, _) = engine.find_run(target).map_err(error_text)?;
    let snapshot = engine.workflow_snapshot(&id).map_err(error_text)?;
    let cancelled = engine.load_run(&id).is_ok_and(|saved| saved.cancelled);
    Ok(snapshot_text(&id, &snapshot, cancelled))
}

async fn resume(
    session: &crate::AgentSession,
    engine: &WorkEngine,
    rest: &str,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let id = require_run_arg(rest, "resume")?;
    let mut args = rest.split_whitespace().skip(1);
    let mut retry = false;
    let mut pause_id = None;
    while let Some(arg) = args.next() {
        match arg {
            "--retry" if !retry => retry = true,
            "--pause-id" if pause_id.is_none() => {
                pause_id = Some(args.next().ok_or_else(|| USAGE.to_string())?);
            }
            _ => return Err(USAGE.into()),
        }
    }
    require_trusted(session)?;
    let fleet = engine.fleet().map_err(error_text)?;
    let run = match pause_id {
        Some(pause_id) => {
            engine
                .resume_workflow_checked_at(&fleet, id, Some(pause_id))
                .await
        }
        None => engine.resume_workflow_checked(&fleet, id).await,
    }
    .map_err(error_text)?;
    let initial = run.status();
    let revision = run.graph_revision();
    let retry_target = match &initial {
        WorkflowStatus::Finished { .. } => return Err(format!("流程 {id} 已经结束，不能继续。")),
        WorkflowStatus::Failed { node_id, .. } if retry => Some(node_id),
        _ => None,
    };
    let (mut status, cancelled) = engine
        .advance_observing_cancel(&run, cancel)
        .await
        .map_err(error_text)?;
    if let WorkflowStatus::Failed { node_id, .. } = &status
        && retry_target == Some(node_id)
    {
        run.replay_node_async(node_id).await.map_err(error_text)?;
        status = engine
            .advance_workflow_with_cancel(&run, cancel)
            .await
            .map_err(error_text)?;
    }
    if !retry
        && unchanged_failure(&initial, &status, cancelled)
        && run.graph_revision() == revision
        && !run.cancellation_token().is_cancelled()
    {
        // The project YAML may have changed since this run was started.
        let preview = preview_for_session(session, engine, &run.definition());
        return Ok(describe_with_preview(&preview, &run, &status));
    }
    Ok(describe_run(id, &status))
}

fn unchanged_failure(initial: &WorkflowStatus, status: &WorkflowStatus, cancelled: bool) -> bool {
    !cancelled && matches!(status, WorkflowStatus::Failed { .. }) && status == initial
}

async fn approve(
    session: &crate::AgentSession,
    engine: &WorkEngine,
    rest: &str,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let id = require_run_arg(rest, "approve")?;
    require_trusted(session)?;
    let fleet = engine.fleet().map_err(error_text)?;
    let run = engine.attach_workflow(&fleet, id).map_err(error_text)?;
    match run.status() {
        WorkflowStatus::AwaitingHuman(_) => {}
        WorkflowStatus::Finished { .. } => {
            return Err(format!("流程 {id} 已经结束，没有要确认的。"));
        }
        status => {
            return Err(format!(
                "流程 {id} 没有在等人工确认（{}）。",
                status_label(&status)
            ));
        }
    }
    run.decide_gate_async(GateDecision::Approve { output: None })
        .await
        .map_err(error_text)?;
    let status = engine
        .advance_workflow_with_cancel(&run, cancel)
        .await
        .map_err(error_text)?;
    Ok(describe_run(id, &status))
}

fn stop(engine: &WorkEngine, rest: &str) -> Result<String, String> {
    let id = require_run_arg(rest, "stop")?;
    let (id, _) = engine.find_run(id).map_err(error_text)?;
    if matches!(
        engine.workflow_status(&id).map_err(error_text)?,
        WorkflowStatus::Finished { .. }
    ) {
        return Err(format!("流程 {id} 已经结束，不能停止。"));
    }
    engine.cancel_workflow(&id).map_err(error_text)?;
    Ok(format!("已停止流程 {id}。"))
}

impl WorkEngine {
    /// Starts a project-level workflow run visible from any session in this
    /// project. `/flow run` uses this: the run is not tied to one conversation,
    /// so a reopened session can still list, inspect, and resume it.
    ///
    /// Untrusted projects are refused here, so every caller gets the check.
    pub fn start_project_workflow(
        &self,
        fleet: &Fleet,
        definition: WorkflowDefinition,
        run_id: &str,
        inputs: Value,
    ) -> Result<WorkflowRun, WorkEngineError> {
        if !self.session.settings_manager().is_project_trusted() {
            return Err(WorkEngineError::Refused(
                "项目未信任，流程里的命令不会运行。请先运行 /trust 确认信任这个项目。".into(),
            ));
        }
        if self.on_pm_home() || self.prompt_mode() == PromptMode::WorkMasterPm {
            return Err(WorkEngineError::Refused(
                "请切换到本地项目的 Agent 标签执行此命令。".into(),
            ));
        }
        self.start_with_owner(fleet, definition, run_id, inputs, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_observed_only_by_the_linked_token_suppresses_the_failure_preview() {
        let parent = CancellationToken::new();
        let linked = parent.child_token();
        let failure = WorkflowStatus::Failed {
            node_id: "step4".into(),
            message: "execution timed out".into(),
        };
        assert!(unchanged_failure(&failure, &failure, linked.is_cancelled()));
        linked.cancel();
        assert!(!parent.is_cancelled());
        assert!(!unchanged_failure(
            &failure,
            &failure,
            linked.is_cancelled()
        ));
    }
}
