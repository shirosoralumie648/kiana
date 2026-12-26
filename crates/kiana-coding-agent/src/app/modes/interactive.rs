//! Choose the Kiana personal desk or conversation view.
use super::*;

fn inline_mode(runtime: &AgentSessionRuntime, parsed: &Args) -> bool {
    // Keep the caller’s viewport intact unless regular mode was requested.
    // The legacy settings default still applies to embedded terminals.
    parsed
        .tui_mode
        .or_else(|| {
            use kiana_config::settings::layers::ConfigLayerSource;
            let settings = runtime.session().settings_manager();
            settings
                .resolved()
                .origin("tuiMode")
                .filter(|source| *source != ConfigLayerSource::Builtin)
                .map(|_| settings.get_tui_mode())
        })
        .is_some_and(|mode| mode == kiana_config::settings::TuiMode::Regular)
}

fn report_model_startup_status(
    runtime: &AgentSessionRuntime,
    output: &Output,
    model_fallback_message: Option<String>,
) {
    let config_error =
        models_config_error(runtime.session().model_runtime().get_error().as_deref());
    if let Some(error) = &config_error {
        output.write_line_stderr(error);
    }
    if kiana_session::readonly_commands::selected_model_id(&runtime.session()).is_none() {
        if config_error.is_some() {
            output.write_line_stderr(MODELS_CONFIG_UNAVAILABLE_HELP);
        } else {
            output.write_line_stderr(NO_MODELS_HELP);
        }
    } else if let Some(warning) = model_fallback_message {
        output.write_line_stderr(&warning);
    }
}

pub(super) async fn run_interactive_mode(dispatch: ModeDispatch) -> CliResult<i32> {
    let ModeDispatch {
        runtime,
        output,
        mut parsed,
        agent_tab_extensions,
        startup_diagnostics,
        model_fallback_message,
        initial,
        startup_benchmark,
        agent_dir,
        session_cwd,
        ..
    } = dispatch;
    if !startup_benchmark {
        collect_startup_doctor_checks(agent_dir.clone(), session_cwd.clone());
    }
    report_diagnostics(&startup_diagnostics, &output);
    report_model_startup_status(&runtime, &output, model_fallback_message);
    stop_theme_watcher();
    output.flush().await;
    print_timings();
    crate::terminal_ui::signals::install();
    let work = parsed.application == Some(crate::cli::args::Application::Work);
    let mut messages = initial.initial_message.into_iter().collect::<Vec<_>>();
    messages.extend(std::mem::take(&mut parsed.messages));
    let inline = inline_mode(&runtime, &parsed);
    let native = parsed.pm_desk
        && !parsed.pm_classic
        && !startup_benchmark
        && messages.is_empty()
        && initial.initial_images.as_ref().is_none_or(Vec::is_empty);
    // A restored personal task uses the conversation view inside the Work
    // tab. Keep explicit directory grants restricted to the desk at home.
    let personal = native
        && (runtime.session().on_pm_home()
            || (parsed.pm_project_dirs.is_empty() && !crate::terminal_ui::rpc::external()));
    if personal
        || (!work
            && !startup_benchmark
            && !parsed.ephemeral
            && !parsed.no_session
            && parsed.remote.is_none()
            && !crate::terminal_ui::rpc::external())
    {
        output_guard::restore_stdout();
        let policy = runtime.session().settings_manager().load_policy();
        let shell = super::unified::Shell {
            args: parsed,
            agent_tab_extensions,
            agent_dir,
            output: output.clone(),
            policy,
            inline,
        };
        let launch = crate::terminal_ui::rpc::Launch {
            cwd: session_cwd,
            local_project: !work,
            work,
            messages,
            images: initial.initial_images.unwrap_or_default(),
            benchmark: false,
            inline,
        };
        return Box::pin(shell.run(runtime, launch)).await.map_err(|error| {
            output.write_line_stderr(&format!("Kiana · 交互终端启动失败 · {error}"));
            CliExit::new(1)
        });
    }
    // Preserve a focused personal Work until the user explicitly returns home.
    if native && (!parsed.pm_project_dirs.is_empty() || crate::terminal_ui::rpc::external()) {
        output.write_line_stderr(super::super::personal_desk::HOME_HINT);
    }
    if !parsed.pm_project_dirs.is_empty() {
        runtime.dispose().await;
        return Err(CliExit::new(2));
    }
    output_guard::restore_stdout();
    // The future is lazy and shares this runtime. Never transfer an executor
    // or a project directory authorization from a focused session.
    let desk_session = runtime.session();
    let desk = native.then_some(async move {
        Box::pin(super::super::work_tui::open(
            desk_session,
            None,
            crate::terminal_ui::Screen::open(inline),
        ))
        .await
    });
    let result = crate::terminal_ui::rpc::run(
        runtime,
        crate::terminal_ui::rpc::Launch {
            cwd: session_cwd,
            local_project: !work && parsed.remote.is_none(),
            work,
            messages,
            images: initial.initial_images.unwrap_or_default(),
            benchmark: startup_benchmark,
            inline,
        },
        desk,
        None,
    )
    .await;
    result.map_err(|error| {
        output.write_line_stderr(&format!("Kiana · 交互终端启动失败 · {error}"));
        CliExit::new(1)
    })
}
