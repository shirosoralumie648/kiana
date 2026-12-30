//! Run the local Agent print command after input and session selection.

use super::*;

pub(super) async fn run_headless_mode_inner(dispatch: ModeDispatch) -> CliResult<i32> {
    let ModeDispatch {
        app_mode,
        runtime,
        parsed,
        initial,
        stream_input,
        last_message,
        ..
    } = dispatch;
    if runtime.session().has_account_binding()
        && initial
            .initial_message
            .iter()
            .chain(&parsed.messages)
            .any(|text| text.trim_start().starts_with(['/', '!', ':']))
    {
        Output::process()
            .write_line_stderr("固定账号请求已暂停：请提交普通文本，当前不支持运行命令。");
        runtime.dispose().await;
        return Err(CliExit::new(2));
    }
    print_timings();
    let mode = to_print_output_mode(&parsed, app_mode);
    let desk_prompt = parsed.pm_desk
        && !stream_input
        && mode == PrintOutputMode::Text
        && initial
            .initial_message
            .iter()
            .chain(&parsed.messages)
            .any(|s| {
                let text = s.trim();
                !text.is_empty() && !text.starts_with(['/', ':', '!'])
            });
    let io = global_raw_stdout();
    // The selected protocol owns its input and invocation state.
    let exit_code = if stream_input {
        let stdio_control =
            (parsed.permission_prompt_tool.as_deref() == Some("stdio")).then(|| {
                let io = Arc::clone(&io);
                StdioControl::new(Arc::new(move |line| {
                    io.write_raw(&line);
                    Ok(())
                }))
            });
        Box::pin(run_headless_stream_mode(
            runtime,
            HeadlessStreamOptions {
                mode,
                auto_approve_ask: parsed.yes,
                stdio_control,
                last_message,
            },
            tokio::io::stdin(),
            io,
        ))
        .await
    } else {
        let doctor_policy = kiana_config::settings::load_policy::SettingsLoadPolicy {
            skip_user_project_local: parsed.no_config,
            read_only: true,
        };
        let doctor_hook = (!parsed.ephemeral).then(|| -> kiana_server::DoctorReportHook {
            Arc::new(move |doctor_args: String| {
                Box::pin(async move {
                    let argv = doctor_args
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    crate::doctor::render_headless_doctor_with_policy(&argv, doctor_policy).await
                })
            })
        });
        Box::pin(run_print_mode_with_last_message_and_doctor(
            runtime,
            PrintModeOptions {
                mode,
                messages: parsed.messages,
                initial_message: initial.initial_message,
                initial_images: initial.initial_images,
                auto_approve_ask: parsed.yes,
            },
            io,
            last_message,
            doctor_hook,
        ))
        .await
    };
    stop_theme_watcher();
    output_guard::restore_stdout();
    if exit_code != 0 && desk_prompt {
        Output::process().write_line_stderr(
            "工作台回复中断不会撤销已入队的委托。重发前请用 kiana work portfolio 核对。",
        );
    }
    Ok(exit_code)
}
