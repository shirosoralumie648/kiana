use std::path::PathBuf;
use std::sync::Arc;

use kiana_json::js_trim;
use kiana_tui::theme::{AvailableTheme, Theme};
use kiana_tui::ui_kit::diff::ConfigurableDiffOptions;

use crate::cockpit::command_palette::{Action, Entry};
use crate::workbench::operations::i18n::MessageKey;

use super::super::terminal_runtime::cockpit_surfaces::PalettePage;
use super::InteractiveMode;

#[path = "cockpit_diff.rs"]
mod cockpit_diff;

const COMMANDS: &[(MessageKey, Action, &str)] = &[
    (
        MessageKey::CockpitPaletteModel,
        Action::OpenModels,
        "/model",
    ),
    (
        MessageKey::CockpitPaletteTheme,
        Action::OpenThemes,
        "/theme",
    ),
    (
        MessageKey::CockpitPaletteResume,
        Action::Command("/resume"),
        "/resume",
    ),
    (
        MessageKey::CockpitPaletteWork,
        Action::Command("/work board"),
        "/work board",
    ),
    (
        MessageKey::CockpitPaletteSettings,
        Action::Command("/settings"),
        "/settings",
    ),
    (
        MessageKey::CockpitPaletteConfig,
        Action::Command("/config"),
        "/config",
    ),
    (
        MessageKey::CockpitPaletteScoped,
        Action::Command("/scoped-models"),
        "/scoped-models",
    ),
    (
        MessageKey::CockpitPalettePlan,
        Action::Command("/plan"),
        "/plan",
    ),
    (
        MessageKey::CockpitPaletteThinking,
        Action::Command("/thinking"),
        "/thinking",
    ),
    (
        MessageKey::CockpitPaletteFast,
        Action::Command("/fast"),
        "/fast",
    ),
    (
        MessageKey::CockpitPalettePermissions,
        Action::Command("/permissions"),
        "/permissions",
    ),
    (
        MessageKey::CockpitPaletteNew,
        Action::Command("/new"),
        "/new",
    ),
    (
        MessageKey::CockpitPaletteSession,
        Action::Command("/session"),
        "/session",
    ),
    (
        MessageKey::CockpitPaletteTree,
        Action::Command("/tree"),
        "/tree",
    ),
    (
        MessageKey::CockpitPaletteTasks,
        Action::Command("/tasks"),
        "/tasks",
    ),
    (
        MessageKey::CockpitPaletteTodos,
        Action::Command("/todos"),
        "/todos",
    ),
    (
        MessageKey::CockpitPaletteContext,
        Action::Command("/context inspect"),
        "/context inspect",
    ),
    (
        MessageKey::CockpitPaletteHooks,
        Action::Command("/hooks"),
        "/hooks",
    ),
    (
        MessageKey::CockpitPaletteMcp,
        Action::Command("/mcp"),
        "/mcp",
    ),
    (
        MessageKey::CockpitPaletteMemory,
        Action::Command("/memory"),
        "/memory",
    ),
    (
        MessageKey::CockpitPaletteHandoff,
        Action::Command("/work handoff"),
        "/work handoff",
    ),
    (
        MessageKey::CockpitPaletteCompact,
        Action::Command("/compact"),
        "/compact",
    ),
    (
        MessageKey::CockpitPaletteRewind,
        Action::Command("/rewind"),
        "/rewind",
    ),
    (
        MessageKey::CockpitPaletteDiff,
        Action::Diff,
        "/diff --fullscreen",
    ),
    (
        MessageKey::CockpitPaletteRelease,
        Action::ReleaseNotes,
        "/release-notes all",
    ),
];

impl InteractiveMode {
    pub(in crate::interactive_mode) fn cockpit_palette_entries(
        &self,
        page: PalettePage,
    ) -> (MessageKey, Vec<Entry>) {
        match page {
            PalettePage::Commands => {
                let locale = self.cockpit_locale();
                (
                    MessageKey::CockpitPalette,
                    COMMANDS
                        .iter()
                        .map(|(key, action, command)| Entry {
                            action: action.clone(),
                            label: locale.text(*key),
                            detail: (*command).to_owned(),
                        })
                        .collect(),
                )
            }
            PalettePage::Models => {
                let session = self.session();
                crate::cockpit::bottom_pane::stage_model_manager_host(
                    session.model_runtime().clone(),
                    session.thinking_level(),
                    self.request_render_callback(),
                );
                (MessageKey::CockpitPaletteModel, self.cockpit_models())
            }
            PalettePage::Themes => (
                MessageKey::CockpitPaletteTheme,
                self.cockpit_themes()
                    .into_iter()
                    .map(|theme| Entry {
                        action: Action::SelectTheme(theme.name.clone()),
                        label: theme.name,
                        detail: String::new(),
                    })
                    .collect(),
            ),
        }
    }

    fn cockpit_models(&self) -> Vec<Entry> {
        let session = self.session();
        let scoped = session.scoped_models();
        let mut models = if scoped.is_empty() {
            session.model_runtime().get_available_snapshot()
        } else {
            scoped.into_iter().map(|scope| scope.model).collect()
        };
        let current = session.model();
        models.sort_by_key(|model| {
            !current
                .as_ref()
                .is_some_and(|current| model.id == current.id && model.provider == current.provider)
        });
        models
            .into_iter()
            .map(|model| {
                let reference = format!("{}/{}", model.provider, model.id);
                Entry {
                    action: Action::SelectModel {
                        reference: reference.clone(),
                        thinking: None,
                    },
                    label: model.name,
                    detail: reference,
                }
            })
            .collect()
    }

    fn cockpit_themes(&self) -> Vec<AvailableTheme> {
        let settings = self.settings_manager();
        let manager = self.session_manager();
        let mut paths = super::theme::configured_theme_paths(&settings, manager.get_cwd());
        let default_path = settings.agent_dir().join("themes");
        if default_path.exists() {
            paths.push(default_path);
        }
        let mut themes = kiana_tui::theme::list_available_themes(&paths).themes;
        let current = settings
            .get_theme_setting()
            .or_else(kiana_tui::theme::current_theme_name);
        themes.sort_by_key(|theme| current.as_ref() != Some(&theme.name));
        themes
    }

    pub(in crate::interactive_mode) fn resolve_cockpit_theme(
        &mut self,
        name: &str,
    ) -> Option<Arc<Theme>> {
        let theme = self
            .cockpit_themes()
            .into_iter()
            .find(|theme| theme.name == name)?;
        match theme.resolve(None) {
            Ok(theme) => Some(theme),
            Err(error) => {
                self.show_error(&error.to_string());
                None
            }
        }
    }

    pub(in crate::interactive_mode) fn run_cockpit_action(&mut self, action: Action) {
        match action {
            Action::OpenModels | Action::OpenThemes => {}
            Action::SelectModel {
                reference,
                thinking,
            } => {
                let mut mode = self.clone();
                tokio::task::spawn_local(async move {
                    mode.handle_model_with_effort(Some(reference), thinking)
                        .await
                });
            }
            Action::SelectTheme(theme) => self.handle_theme_command(&theme),
            Action::Command(command) => self.run_cockpit_command(command),
            Action::Diff => self.launch_cockpit_diff(None),
            Action::ReleaseNotes => self.show_cockpit_release_notes(),
        }
    }

    fn run_cockpit_command(&mut self, command: &str) {
        match command {
            "/resume" => self.show_session_selector(),
            "/tree" => self.show_tree_selector(None),
            "/settings" | "/config" => self.show_cockpit_settings(),
            "/scoped-models" => self.show_models_selector(),
            "/session" => self.handle_session_command(),
            "/permissions" => self.show_cockpit_permissions(),
            "/tasks" => self.show_cockpit_tasks(),
            "/plan" => {
                self.dispatch_plan_command(kiana_session::panel_commands::PlanCommand::Enter)
            }
            "/thinking" => self.handle_thinking_command(None),
            "/fast" => {
                let off = matches!(
                    self.session().fast_mode_state(),
                    kiana_ai::api::fast_mode::FastModeState::Off
                );
                self.handle_fast_command(if off { "on" } else { "off" });
            }
            "/rewind" => self.handle_rewind_command(""),
            "/context inspect" => self.show_cockpit_context(),
            "/mcp" if !self.handle_unavailable_mcp_command(command) => {
                self.dispatch_prompt(command, Vec::new())
            }
            "/new" | "/memory" | "/compact" => {
                let mut mode = self.clone();
                let command = command.to_owned();
                tokio::task::spawn_local(async move {
                    match command.as_str() {
                        "/new" => mode.handle_clear_command().await,
                        "/compact" => mode.handle_compact_command(None).await,
                        _ => mode.handle_memory_command(String::new()).await,
                    }
                });
            }
            _ => {
                self.try_dispatch_panel_command(command);
            }
        }
    }

    pub(super) fn try_cockpit_document_command(&mut self, text: &str) -> bool {
        if text.strip_prefix("/context").is_some_and(|argument| {
            argument.starts_with(char::is_whitespace) && js_trim(argument) == "inspect"
        }) {
            self.show_cockpit_context();
            return true;
        }
        let Some(argument) = text
            .strip_prefix("/diff")
            .filter(|argument| argument.is_empty() || argument.starts_with(' '))
        else {
            return false;
        };
        let path = js_trim(argument);
        if let Some(rest) = path
            .strip_prefix("--fullscreen")
            .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            let filter = js_trim(rest);
            self.launch_cockpit_diff((!filter.is_empty()).then(|| filter.to_owned()));
        } else {
            let mut mode = self.clone();
            let path = (!path.is_empty()).then(|| path.to_owned());
            tokio::task::spawn_local(async move {
                mode.handle_diff_command(path).await;
            });
        }
        true
    }

    fn show_cockpit_diff(&mut self, diff: super::diff::SessionDiff) {
        let options = self.session_diff_options();
        let locale = self.cockpit_locale();
        self.show_cockpit_document_with(
            move |width| cockpit_diff::render_cockpit_diff(&diff, &options, width, locale),
            MessageKey::CockpitPaletteDiff,
        );
    }

    pub(super) fn session_diff_options(&self) -> ConfigurableDiffOptions {
        let settings = self.settings_manager().get_diff_settings();
        ConfigurableDiffOptions {
            syntax_highlight: settings.syntax_highlight,
            word_level: settings.word_level,
            context_lines: usize::try_from(settings.context_lines).unwrap_or(usize::MAX),
            show_line_numbers: settings.show_line_numbers,
            ..Default::default()
        }
    }

    fn launch_cockpit_diff(&mut self, path: Option<String>) {
        let cwd = PathBuf::from(self.session_manager().get_cwd());
        let session_id = self.session().session_id();
        let cancel = tokio_util::sync::CancellationToken::new();
        if let Some(previous) = self
            .inner
            .borrow_mut()
            .diff_task_cancel
            .replace(cancel.clone())
        {
            previous.cancel();
        }
        let weak = self.downgrade();
        tokio::task::spawn_local(async move {
            let result =
                super::diff::collect_session_diff_async(&cwd, path.as_deref(), &cancel).await;
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let mut mode = InteractiveMode { inner };
            if cancel.is_cancelled() || session_id != mode.session().session_id() {
                return;
            }
            mode.inner.borrow_mut().diff_task_cancel = None;
            match result {
                Ok(diff) => mode.show_cockpit_diff(diff),
                Err(error) => mode.show_error(&error.to_string()),
            }
        });
    }
}
