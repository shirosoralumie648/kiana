//! Lazy tab startup uses the normal CLI session factory. Do not move the
//! working directory, continue a project transcript as the PM, or carry
//! project extensions and context files into a personal conversation.
use super::*;
use crate::app::{personal_desk, session_selection, startup_session, work_tui};
use crate::cli::args::Application;
use crate::terminal_ui::{
    Screen, rpc,
    shell::{self, Tab},
};
use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::trust::manager::{ProjectTrustStore, has_trust_requiring_project_resources};
use kiana_ext_api::types::InlineExtension;
use kiana_server::daemon::DeskExecutor;
use std::{io, rc::Rc};

#[derive(Clone)]
pub(super) struct Shell {
    pub(super) args: Args,
    pub(super) agent_tab_extensions: AgentTabExtensions,
    pub(super) agent_dir: String,
    pub(super) output: Output,
    pub(super) policy: SettingsLoadPolicy,
    pub(super) inline: bool,
}

type Result<T> = io::Result<T>;
type Executor = Option<Rc<dyn DeskExecutor>>;

impl Shell {
    fn executor(&self) -> Result<Executor> {
        crate::work_cli::batch::BrowserProjects::open(
            &self.args.pm_project_dirs,
            &self.args.pm_source_dirs,
            Path::new(&self.agent_dir),
            self.args.session_dir.as_deref(),
            self.policy.skip_user_project_local,
            true,
        )
        .map_err(io::Error::other)
    }
    pub(super) async fn run(
        self,
        runtime: AgentSessionRuntime,
        launch: rpc::Launch,
    ) -> Result<i32> {
        let first = if launch.work { Tab::Work } else { Tab::Agent };
        let executor = if launch.work { self.executor()? } else { None };
        shell::run(
            first,
            self.inline,
            |screen| run_tab(runtime, launch, executor, screen),
            |screen| {
                let settings = self.clone();
                async move { Box::pin(settings.start_other(first == Tab::Agent, screen)).await }
            },
        )
        .await
    }

    fn options(&self, desk: bool) -> Args {
        let a = &self.args;
        Args {
            pm_desk: desk,
            application: (!desk).then_some(Application::Agent),
            provider: a.provider.clone(),
            model: a.model.clone(),
            thinking: a.thinking,
            profile: a.profile.clone(),
            no_config: a.no_config,
            session_dir: a.session_dir.clone(),
            tools: a.tools.clone(),
            exclude_tools: a.exclude_tools.clone(),
            no_tools: a.no_tools,
            no_builtin_tools: a.no_builtin_tools,
            no_extensions: self.agent_tab_extensions.no_extensions,
            no_mcp: self.agent_tab_extensions.no_mcp,
            permission_mode: a.permission_mode,
            permission_deny: a.permission_deny.clone(),
            permission_ask: a.permission_ask.clone(),
            max_turns: a.max_turns,
            max_tokens: a.max_tokens,
            max_cost_usd: a.max_cost_usd,
            max_wall_clock_ms: a.max_wall_clock_ms,
            ..Default::default()
        }
    }

    async fn start_other(mut self, desk: bool, screen: Screen) -> Result<i32> {
        let mut parsed = self.options(desk);
        let source = std::env::current_dir()?.to_string_lossy().into_owned();
        let cwd = if desk {
            personal_desk::workspace(
                &mut parsed,
                source,
                &self.agent_dir,
                self.policy,
                &self.output,
            )
            .map_err(|_| io::Error::other("无法准备私人管家目录。"))?
        } else {
            // Startup no longer owns stdin. Unseen project configuration
            // stays off until the user opts in via the normal /trust panel.
            let trusted = !has_trust_requiring_project_resources(&source)
                || ProjectTrustStore::new(&self.agent_dir)
                    .get(&source)
                    .ok()
                    .flatten()
                    == Some(true);
            parsed.project_trust_override = Some(trusted);
            source
        };
        let app_mode = AppMode::Interactive;
        let settings =
            startup_session::load_startup_settings(startup_session::StartupSettingsOptions {
                parsed: &parsed,
                cwd: &cwd,
                agent_dir: &self.agent_dir,
                settings_policy: self.policy,
                cli_layer: None,
                no_config: self.policy.skip_user_project_local,
                app_mode,
                output: &self.output,
            })
            .await
            .map_err(|_| io::Error::other("标签配置无法读取。"))?;
        let manager = &settings.startup_settings_manager;
        let dir = session_selection::resolve_session_dir(parsed.session_dir.as_deref(), manager);
        let journal = session_selection::default_session(
            &parsed,
            &cwd,
            dir.as_deref(),
            manager,
            &self.output,
        )
        .map_err(|_| io::Error::other("会话正被占用或无法打开，请确认目录后重试。"))?;
        let extensions = if desk || parsed.no_mcp || parsed.no_extensions {
            Vec::new()
        } else {
            kiana_extensions::builtins::builtin_extensions()
                .into_iter()
                .filter(|extension| {
                    matches!(extension, InlineExtension::Named { name, .. } if name == "mcp")
                })
                .collect()
        };
        let options = startup_session::StartupRuntimeOptions {
            parsed: &parsed,
            temporary_api_key: None,
            cwd: &cwd,
            agent_dir: &self.agent_dir,
            startup_settings_manager: manager,
            settings_policy: self.policy,
            cli_layer: None,
            profile_selector: settings.profile_selector,
            startup_profile_warning: settings.startup_profile_warning.is_some(),
            extension_factories: &extensions,
            output: &self.output,
            app_mode,
            headless_plan: false,
            structured_output_schema: None,
            mcp_permission_session: None,
        };
        let runtime = Box::pin(startup_session::build_startup_runtime(options, journal))
            .await
            .map_err(|_| io::Error::other("会话初始化失败，请核对模型和项目配置。"))?
            .runtime;
        let app = if desk {
            Application::Work
        } else {
            Application::Agent
        };
        if let Err(message) = super::application::open_application(&runtime.session(), app) {
            runtime.dispose().await;
            return Err(io::Error::other(message));
        }
        self.args = parsed;
        let exec = if desk { self.executor()? } else { None };
        let launch = rpc::Launch {
            cwd,
            local_project: !desk,
            work: desk,
            messages: vec![],
            images: vec![],
            benchmark: false,
            inline: self.inline,
        };
        run_tab(runtime, launch, exec, screen).await
    }
}

async fn run_tab(
    runtime: AgentSessionRuntime,
    launch: rpc::Launch,
    executor: Executor,
    screen: Screen,
) -> Result<i32> {
    if launch.work {
        let session = runtime.session();
        if !session.on_pm_home() {
            // Preserve the restored PM task. Only an explicit /work home
            // hands this same screen to the desk, without project grants.
            let desk = work_tui::open(session, None, screen.for_handoff());
            return Box::pin(rpc::run(runtime, launch, Some(desk), Some(screen))).await;
        }
        let stop = tokio_util::sync::CancellationToken::new();
        let guard = stop.clone().drop_guard();
        crate::terminal_ui::signals::watch(&session, stop);
        let result = Box::pin(work_tui::open(session.clone(), executor, screen)).await;
        drop(guard);
        crate::terminal_ui::signals::settle(&session).await;
        runtime.dispose().await;
        result.map(|_| 0).map_err(io::Error::other)
    } else {
        Box::pin(rpc::run(
            runtime,
            launch,
            None::<std::future::Ready<std::result::Result<(), String>>>,
            Some(screen),
        ))
        .await
    }
}
