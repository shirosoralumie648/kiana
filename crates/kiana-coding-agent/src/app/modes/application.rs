//! 先确定对话所属的产品入口，再选用终端或协议处理器。
//! 显式 Work 需要持久账本。恢复到主 PM 上下文时保留原焦点，避免把下一条消息投到首页。
//! 未指定 `--app` 时保留会话当前状态。

use super::*;
use crate::cli::args::Application;

/// Both the initial tab and a lazily created one enter the same session
/// mode. A persisted Work focus must not be silently redirected.
pub(super) fn open_application(
    session: &AgentSession,
    application: Application,
) -> std::result::Result<(), String> {
    let engine = session.work_engine();
    match application {
        Application::Agent => engine.switch_to_agents(),
        Application::Work if session.durable_work_store().is_none() => {
            return Err(
                "Work Home needs local continuity. Enable the Work ledger or open --app agent."
                    .into(),
            );
        }
        // 只有用户主动返回首页时才离开已选工作，恢复会话本身不应改变投递目标。
        Application::Work
            if engine.prompt_mode() == kiana_resources::system_prompt::PromptMode::WorkMasterPm =>
        {
            Ok(())
        }
        Application::Work => engine.open_pm_home(),
    }
    .map_err(|e| e.to_string())
}
pub(super) async fn dispatch_mode(dispatch: ModeDispatch) -> CliResult<i32> {
    if let Some(application) = dispatch.parsed.application {
        let session = dispatch.runtime.session();
        if let Some(handoff) = &dispatch.parsed.pm_handoff {
            let result = tokio::select! {
                biased;
                () = crate::work_cli::auto::worker::cancelled() => {
                    session.request_abort();
                    Err("Work auto controller exited during the handoff.".into())
                }
                result = Box::pin(super::super::personal_desk::receive(
                    &session,
                    handoff,
                    &dispatch.parsed.pm_source_dirs,
                )) => result,
            };
            // Runtime diagnostics go to stderr while print mode owns stdout.
            // Restore the command's output stream before emitting its result.
            dispatch.runtime.dispose().await;
            output_guard::restore_stdout();
            match &result {
                Ok(message) => dispatch.output.write_line_stdout(message),
                Err(error) => dispatch.output.write_line_stderr(error),
            };
            return Ok(match result.as_deref() {
                Ok(_) => 0,
                Err(message)
                    if message == kiana_session::personal_home::portfolio::UPSTREAM_REVIEW =>
                {
                    crate::work_cli::batch::UPSTREAM_STATUS
                }
                Err(_) => 1,
            });
        }
        let opened = open_application(&session, application);
        if let Err(error) = opened {
            dispatch.output.write_line_stderr(&error);
            return Err(CliExit::new(
                if application == Application::Work && session.durable_work_store().is_none() {
                    2
                } else {
                    1
                },
            ));
        }
    }
    if matches!(dispatch.app_mode, AppMode::Interactive | AppMode::Print) {
        report_model_choice(&dispatch);
    }
    match dispatch.app_mode {
        AppMode::Rpc => {
            print_timings();
            if dispatch.parsed.ephemeral {
                return Ok(
                    super::super::ephemeral_rpc::run(dispatch.runtime, &dispatch.output).await,
                );
            }
            let exit_code = run_rpc_mode(dispatch.runtime, global_raw_stdout()).await;
            Ok(exit_code)
        }
        AppMode::Interactive if dispatch.parsed.ephemeral => {
            report_diagnostics(&dispatch.startup_diagnostics, &dispatch.output);
            Ok(super::super::ephemeral_terminal::run(
                dispatch.runtime,
                dispatch.initial,
                dispatch.parsed.messages,
                &dispatch.output,
            )
            .await)
        }
        AppMode::Interactive => Box::pin(run_interactive_mode(dispatch)).await,
        AppMode::Print | AppMode::Json => Box::pin(run_headless_mode(dispatch)).await,
    }
}

fn report_model_choice(dispatch: &ModeDispatch) {
    let session = dispatch.runtime.session();
    let Some(model) = session.selected_model() else {
        return;
    };
    if session
        .model_runtime()
        .model_profile(&model)
        .origins
        .context_window
        == kiana_config::models::runtime::FieldSource::Unknown
    {
        dispatch.output.write_line_stderr(
            "这个模型的上下文窗口未知，可以在 models.json 中填写 contextWindow。",
        );
    }
    if let Some(notice) = &dispatch.model_fallback_message {
        dispatch.output.write_line_stderr(notice);
    }
}
