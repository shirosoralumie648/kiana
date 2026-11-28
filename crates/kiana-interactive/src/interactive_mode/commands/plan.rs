//! Plan commands and the permission-mode shortcut.

use std::path::{Path, PathBuf};

use kiana_config::settings::PlanMode;
use kiana_permissions::PermissionMode;
use kiana_session::AgentSession;
use kiana_session::agent_session::{PromptOptions, SessionPlanState};
use kiana_session::panel_commands::{
    NO_SESSION_PLAN, PlanCommand, plan_step_counts, sanitize_status_text,
};
use kiana_tui::tui::TuiStopOptions;

use super::super::InteractiveMode;

impl InteractiveMode {
    pub(super) fn cycle_permission_mode(&mut self) {
        {
            let inner = self.inner.borrow();
            if inner.active_selector_token.is_some() || !inner.extension_dialogs.is_empty() {
                return;
            }
        }
        let session = self.session();
        let mode = session.permission_mode().unwrap_or_default();
        let plan_enabled =
            self.settings_manager().get_planning_settings().plan_mode != PlanMode::Off;
        let next = if session.plan_state().plan_mode {
            match session.leave_plan_mode_off() {
                Ok(()) => PermissionMode::Default,
                Err(error) => {
                    self.show_warning(&error.message);
                    return;
                }
            }
        } else {
            match mode {
                PermissionMode::Default => PermissionMode::AcceptEdits,
                PermissionMode::AcceptEdits if plan_enabled => {
                    match session.enter_plan_mode() {
                        Ok(()) => self.show_status("Permission mode: plan (read-only)"),
                        Err(error) => self.show_warning(&error.message),
                    }
                    return;
                }
                _ => PermissionMode::Default,
            }
        };
        if session.permission_mode() != Some(next) {
            session.set_permission_mode(next);
        }
        self.show_status(&format!("Permission mode: {}", next.as_str()));
    }

    pub(super) fn dispatch_plan_command(&mut self, command: PlanCommand<'_>) {
        let session = self.session();
        match command {
            PlanCommand::Enter => {
                if !session.plan_state().plan_mode
                    && let Err(error) = session.enter_plan_mode()
                {
                    self.show_warning(&error.message);
                    return;
                }
                self.show_plan_status(&session);
            }
            PlanCommand::Prompt(prompt) => {
                if let Err(error) = session.enter_plan_mode() {
                    self.show_warning(&error.message);
                    return;
                }
                self.flush_pending_bash_components();
                self.inner.borrow().editor.add_to_history(prompt);
                let prompt = prompt.to_string();
                let mut mode = self.clone();
                tokio::task::spawn_local(async move {
                    let options = PromptOptions {
                        expand_prompt_templates: Some(false),
                        streaming_behavior: Some(kiana_ext_api::events::StreamingBehavior::Steer),
                        ..Default::default()
                    };
                    if let Err(error) = session.prompt(prompt, options).await {
                        mode.show_warning(&error.to_string());
                    }
                });
            }
            PlanCommand::Status => self.show_plan_status(&session),
            PlanCommand::Edit => {
                let mut mode = self.clone();
                tokio::task::spawn_local(async move {
                    mode.edit_plan_file(&session).await;
                });
            }
            PlanCommand::Approve => {
                let plan = session.plan_state();
                if !plan.plan_mode {
                    self.show_warning("Not in plan mode.");
                } else if plan.steps.is_empty()
                    && plan
                        .content
                        .as_deref()
                        .is_none_or(|content| content.trim().is_empty())
                {
                    self.show_warning("No plan to approve.");
                } else {
                    let mut mode = self.clone();
                    tokio::task::spawn_local(async move {
                        match session.exit_plan_mode(None).await {
                            Ok(message) => mode.show_panel_text(message),
                            Err(error) => mode.show_warning(&error.message),
                        }
                    });
                }
            }
            PlanCommand::Off => match session.leave_plan_mode_off() {
                Ok(()) => self.show_plan_status(&session),
                Err(error) => self.show_warning(&error.message),
            },
        }
    }

    fn show_plan_status(&mut self, session: &AgentSession) {
        let plan = session.plan_state();
        if !plan.plan_mode
            && plan.plan_id.is_none()
            && plan.path.is_none()
            && plan.steps.is_empty()
            && plan.content.is_none()
        {
            self.show_panel_text(NO_SESSION_PLAN);
            return;
        }
        let mode = match plan
            .plan_mode
            .then(|| self.settings_manager().get_planning_settings().plan_mode)
        {
            Some(PlanMode::Advisory) => "advisory",
            Some(PlanMode::Approval) => "approval",
            Some(PlanMode::Strict) => "strict",
            Some(PlanMode::Off) | None => "off",
        };
        let id = sanitize_status_text(plan.plan_id.as_deref().unwrap_or("(none)"));
        let (completed, total) = plan_step_counts(&plan.steps);
        let file = plan.path.as_deref().map_or_else(
            || "(none)".to_string(),
            |path| {
                let display = sanitize_status_text(path);
                if resolve_plan_path(session, path).is_file() {
                    display
                } else {
                    format!("{display} (missing)")
                }
            },
        );
        self.show_panel_text(&format!(
            "Plan mode: {}\nplanId: {id}\nrevision: {}\nsteps: {completed}/{total} completed\napproved: {}\nfile: {file}",
            mode, plan.revision, plan.approved
        ));
    }

    async fn edit_plan_file(&mut self, session: &AgentSession) {
        let session_id = session.session_id();
        if self.session().session_id() != session_id {
            return;
        }
        let plan = session.plan_state();
        if !plan.plan_mode && plan.path.is_none() && plan.steps.is_empty() && plan.content.is_none()
        {
            self.show_warning("No plan file for this session.");
            return;
        }
        let resolved = match session.ensure_plan_file_for_edit() {
            Ok(path) => path,
            Err(error) => {
                self.show_warning(&error.message);
                return;
            }
        };
        let display_path = plan
            .path
            .clone()
            .unwrap_or_else(|| resolved.to_string_lossy().into_owned());
        let before = match std::fs::read_to_string(&resolved) {
            Ok(content) => content,
            Err(error) => {
                self.show_warning(&format!("Failed to read plan file: {error}"));
                return;
            }
        };
        let command = session.settings_manager().get_external_editor_command();
        let mut parts = command.split(' ');
        let mut editor = tokio::process::Command::new(parts.next().unwrap_or_default());
        editor.args(parts).arg(&resolved);

        // The prompt editor uses a temporary file. Here the editor must receive the plan path.
        self.inner.borrow_mut().ui.stop(TuiStopOptions::default());
        let status = editor.status().await;
        {
            let mut inner = self.inner.borrow_mut();
            inner.ui.start();
            inner.ui.request_render(true);
        }
        match status {
            Ok(status) if status.success() => {}
            Ok(status) => {
                self.show_warning(&format!("External editor exited with {status}"));
                return;
            }
            Err(error) => {
                self.show_warning(&format!("Failed to open plan in editor: {error}"));
                return;
            }
        }
        let content = match std::fs::read_to_string(&resolved) {
            Ok(content) => content,
            Err(error) => {
                self.show_warning(&format!("Failed to read plan file: {error}"));
                return;
            }
        };
        if content != before {
            let current = session.plan_state();
            if self.session().session_id() != session_id || plan_changed(&plan, &current) {
                self.show_warning("Plan changed while the editor was open. Reopen the plan to save its latest revision.");
                return;
            }
            if let Err(error) = session.apply_plan_file_edit(&resolved, &content) {
                self.show_warning(&error.message);
                return;
            }
        }
        self.show_panel_text(&format!(
            "Opened plan in editor: {}",
            sanitize_status_text(&display_path)
        ));
    }
}

fn resolve_plan_path(session: &AgentSession, path: &str) -> PathBuf {
    let path = path.trim();
    let path = path
        .strip_prefix("local://")
        .or_else(|| path.strip_prefix("local:/"))
        .unwrap_or(path);
    let cwd = session.session_manager().get_cwd().to_string();
    Path::new(&cwd).join(path)
}

fn plan_changed(before: &SessionPlanState, after: &SessionPlanState) -> bool {
    before.plan_id != after.plan_id
        || before.revision != after.revision
        || before.path != after.path
}
