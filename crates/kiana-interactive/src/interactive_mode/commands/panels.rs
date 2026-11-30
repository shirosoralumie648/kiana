//! Routes built-in TUI panel commands before ordinary messages.

use std::cell::RefCell;
use std::rc::Rc;

use kiana_theme::{THEME, ThemeColor};
use kiana_tui::layout_node::SharedComponent;
use kiana_tui::text::truncate_to_width;
use kiana_tui::tui::{Component, Focusable};

use crate::components::permissions_dialog::{PermissionsDialog, PermissionsView};
use crate::components::todo_panel::TodoPanel;
use crate::tui_renderer::SharedComponentProxy;

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus, misc::mode_cycle_hotkeys};

impl InteractiveMode {
    /// 尝试把一条输入作为面板命令处理。
    ///
    /// 返回 `true` 表示已经处理（成功打开面板或显示用法），调用方必须清空编辑器并
    /// `return`；`false` 表示不是面板命令，继续走内置/bash/消息分支。
    ///
    /// `text` 已由 `dispatch_submit` 做 JS `trim`；这里仍按防御性再 trim 一次。
    pub(crate) fn try_dispatch_panel_command(&mut self, text: &str) -> bool {
        let text = text.trim();
        if self.try_dispatch_workbench_slash(text) {
            return true;
        }
        // 文本面板共用异步入口。`/work` 与 `/restore` 的输出依赖账本或 checkpoint I/O。
        if text == "/work"
            || text.starts_with("/work ")
            || text == "/restore"
            || text.starts_with("/restore ")
            || matches!(
                text.split_whitespace().next(),
                Some("/context" | "/sandbox")
            )
        {
            let input = text.to_string();
            let weak = self.downgrade();
            tokio::task::spawn_local(async move {
                if let Some(inner) = weak.upgrade() {
                    InteractiveMode { inner }.handle_text_command(&input).await;
                }
            });
            return true;
        }
        if text == "/permissions" {
            self.show_permissions_selector();
            return true;
        }
        if text.starts_with("/permissions ") {
            self.show_warning("Usage: /permissions");
            return true;
        }
        if text == "/agents" {
            let session = self.session();
            let settings = self.settings_manager();
            let manager = session.session_manager();
            use kiana_session::agent_definition::{
                AgentDefinitionLoader, AgentDefinitionRoot, AgentDefinitionSource,
            };
            let mut loader =
                AgentDefinitionLoader::new().with_cli_definitions(session.cli_agent_definitions());
            loader.add_root(AgentDefinitionRoot::new(
                AgentDefinitionSource::User,
                settings.agent_dir().join("agents"),
            ));
            if settings.is_project_trusted() {
                loader.add_root(AgentDefinitionRoot::new(
                    AgentDefinitionSource::Project,
                    std::path::Path::new(manager.get_cwd()).join(".kiana/agents"),
                ));
            }
            #[cfg(unix)]
            loader.add_root(AgentDefinitionRoot::new(
                AgentDefinitionSource::Policy,
                "/etc/kiana/agents",
            ));
            let report = loader.load();
            self.show_inspection(
                "Agents",
                crate::components::agents_dialog::agent_rows(report),
            );
            return true;
        }
        if text == "/skills" {
            let skills = self.session().resource_loader().get_skills();
            let mut rows = crate::components::skills_dialog::skill_rows(skills);
            rows.extend(crate::components::skills_dialog::skill_path_diagnostics(
                &self.settings_manager(),
                self.session_manager().get_cwd(),
            ));
            self.show_inspection("Skills", rows);
            return true;
        }
        if text.starts_with("/agents ") || text.starts_with("/skills ") {
            self.show_warning(if text.starts_with("/agents ") {
                "Usage: /agents"
            } else {
                "Usage: /skills"
            });
            return true;
        }
        if text == "/hooks" {
            self.show_hooks_selector();
            return true;
        }
        if text.starts_with("/hooks ") {
            self.show_warning("Usage: /hooks");
            return true;
        }
        if text == "/tasks" {
            self.show_tasks_selector();
            return true;
        }
        if text.starts_with("/tasks ") {
            self.show_warning("Usage: /tasks");
            return true;
        }
        if text.split_whitespace().next() == Some("/todos") {
            if text == "/todos" {
                self.show_todos_selector();
            } else {
                self.show_warning("Usage: /todos");
            }
            return true;
        }
        if text == "/queue" {
            self.show_queue_selector();
            return true;
        }
        if text.starts_with("/queue ") {
            let translator = self.inner.borrow().render_core_host.translator();
            self.show_warning(&translator.t("queue.usage", &[]));
            return true;
        }
        false
    }
}

impl InteractiveMode {
    fn show_todos_selector(&mut self) {
        let steps = self.session().plan_state().steps;
        self.show_selector(move |mode, done| {
            let panel = Rc::new(RefCell::new(
                TodoPanel::new(steps).dismissible(move || done.finish()),
            ));
            mode.inner.borrow_mut().todo_dialog = Rc::downgrade(&panel);
            SelectorCreation {
                component: kiana_tui::layout_node::shared(panel),
                focus: SelectorFocus::Component,
                dispose: None,
            }
        });
    }

    /// 执行文本面板命令并把稳定文本写进聊天区。错误显示为警告。
    pub(crate) async fn handle_text_command(&mut self, text: &str) {
        let session = self.session();
        match kiana_session::panel_commands::execute_headless(&session, text).await {
            Some(Ok(output)) => self.show_panel_text(&output),
            Some(Err(message)) => self.show_warning(&message),
            None => self.show_warning(kiana_session::panel_commands::WORK_COMMAND_USAGE),
        }
        if text == "/work" || text.starts_with("/work ") {
            self.refresh_workbench_now().await;
        }
    }
}

// Keep shortcut labels on the mode picker, using the same resolved keys as /hotkeys.
pub(super) fn with_permission_mode_shortcuts(component: SharedComponent) -> SharedComponent {
    if component
        .borrow()
        .as_any()
        .is_some_and(|any| any.is::<PermissionsDialog>())
    {
        return Rc::new(RefCell::new(PermissionModeShortcuts(
            SharedComponentProxy::new(component),
        )));
    }
    component
}

struct PermissionModeShortcuts(SharedComponentProxy);

impl Component for PermissionModeShortcuts {
    fn render(&mut self, width: usize) -> Vec<String> {
        let mut lines = self.0.render(width);
        let dialog = self.0.component().borrow();
        let selecting_mode = dialog
            .as_any()
            .and_then(|any| any.downcast_ref::<PermissionsDialog>())
            .is_some_and(|dialog| matches!(dialog.view(), PermissionsView::ModeSelect { .. }));
        if selecting_mode {
            let theme = THEME.current().expect("theme initialized");
            let hints = mode_cycle_hotkeys().map(|(key, action)| {
                let hint = theme.fg(ThemeColor::Muted, &format!(" {key} · {action}"));
                truncate_to_width(&hint, width, "…", false)
            });
            let before_border = lines.len().saturating_sub(1);
            lines.splice(before_border..before_border, hints);
        }
        lines
    }

    fn handle_input(&mut self, data: &str) {
        self.0.handle_input(data);
    }

    fn as_focusable(&mut self) -> Option<&mut dyn Focusable> {
        self.0.as_focusable()
    }
}
