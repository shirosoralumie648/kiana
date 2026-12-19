//! Choose the Kiana personal desk or conversation view.
use super::*;

pub(super) async fn run_interactive_mode(dispatch: ModeDispatch) -> CliResult<i32> {
    let ModeDispatch {
        runtime,
        output,
        parsed,
        startup_diagnostics,
        model_fallback_message,
        initial,
        startup_benchmark,
        agent_dir,
        no_config,
        session_cwd,
        ..
    } = dispatch;
    if !startup_benchmark {
        collect_startup_doctor_checks(agent_dir.clone(), session_cwd.clone());
    }
    report_diagnostics(&startup_diagnostics, &output);
    if kiana_session::readonly_commands::selected_model_id(&runtime.session()).is_none() {
        output.write_line_stderr(NO_MODELS_HELP);
    } else if let Some(warning) = model_fallback_message {
        output.write_line_stderr(&warning);
    }
    stop_theme_watcher();
    output.flush().await;
    print_timings();
    let work = parsed.application == Some(crate::cli::args::Application::Work);
    let mut messages = initial.initial_message.into_iter().collect::<Vec<_>>();
    messages.extend(parsed.messages);
    // The merged settings include the Agent default. Only an explicitly
    // configured mode should override Work's fullscreen default.
    let inline = parsed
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
        .map_or(!work && !parsed.pm_desk, |mode| {
            mode == kiana_config::settings::TuiMode::Regular
        });
    let native = parsed.pm_desk
        && !parsed.pm_classic
        && !startup_benchmark
        && messages.is_empty()
        && initial.initial_images.as_ref().is_none_or(Vec::is_empty);
    if native && runtime.session().on_pm_home() {
        output_guard::restore_stdout();
        // This permission is local to the terminal. The companion web
        // client still has its own, independent authorization boundary.
        let projects = crate::work_cli::batch::BrowserProjects::open(
            &parsed.pm_project_dirs,
            &parsed.pm_source_dirs,
            std::path::Path::new(&agent_dir),
            parsed.session_dir.as_deref(),
            no_config,
            true,
        );
        let result = match projects {
            Ok(executor) => {
                Box::pin(super::super::work_tui::open(
                    runtime.session(),
                    executor,
                    inline,
                ))
                .await
            }
            Err(reason) => Err(reason),
        };
        runtime.dispose().await;
        return result.map(|_| 0).map_err(|error| {
            output.write_line_stderr(&format!("Kiana Work · {error}"));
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
    let desk = native.then(|| {
        Box::pin(super::super::work_tui::open(
            runtime.session(),
            None,
            inline,
        ))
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
    )
    .await;
    result.map_err(|error| {
        output.write_line_stderr(&format!("Kiana · 交互终端启动失败 · {error}"));
        CliExit::new(1)
    })
}
