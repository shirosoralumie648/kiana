//! `--recover continue|discard` 的无头恢复入口：无任务时零副作用退出，有任务时按显式选择处理。

use super::*;
use kiana_session::agent_session::interrupted_continuation_prompt;

async fn finish_noop(
    parsed: &Args,
    app_mode: AppMode,
    session_id: String,
    runtime: &AgentSessionRuntime,
) -> i32 {
    let line =
        kiana_server::session_recover_noop_line(to_print_output_mode(parsed, app_mode), session_id);
    runtime.dispose().await;
    if let Some(line) = line {
        let io = global_raw_stdout();
        io.write_raw(&line);
        io.flush().await;
    }
    stop_theme_watcher();
    output_guard::restore_stdout();
    0
}

async fn finish_error(output: &Output, error: &str, runtime: &AgentSessionRuntime) -> i32 {
    output.write_line_stderr(&format!("Error: {error}"));
    runtime.dispose().await;
    stop_theme_watcher();
    output_guard::restore_stdout();
    1
}

pub(super) async fn run(mut dispatch: ModeDispatch) -> CliResult<i32> {
    let action = dispatch.parsed.recover.clone().unwrap_or_default();
    let session = dispatch.runtime.session();
    let session_id = session.session_id();
    if action == "discard" {
        if let Some(task) = session.interrupted_task()
            && let Err(error) = session.dismiss_interrupted_task(&task)
        {
            return Ok(finish_error(&dispatch.output, &error, &dispatch.runtime).await);
        }
        return Ok(finish_noop(
            &dispatch.parsed,
            dispatch.app_mode,
            session_id,
            &dispatch.runtime,
        )
        .await);
    }
    let Some(task) = session.interrupted_task() else {
        return Ok(finish_noop(
            &dispatch.parsed,
            dispatch.app_mode,
            session_id,
            &dispatch.runtime,
        )
        .await);
    };
    if let Err(error) = session.prepare_interrupted_task(&task) {
        return Ok(finish_error(&dispatch.output, &error, &dispatch.runtime).await);
    }
    let prompt = interrupted_continuation_prompt(&task);
    dispatch.parsed.messages = vec![prompt];
    dispatch.parsed.file_args.clear();
    let initial = prepare_initial_message(
        &mut dispatch.parsed,
        None,
        session.get_active_tool_names(),
        &dispatch.output,
    )
    .await;
    match initial {
        Ok(initial) => dispatch.initial = initial,
        Err(exit) => {
            session.clear_interruption_guard();
            return Err(exit);
        }
    }
    run_headless_mode_inner(dispatch).await
}
