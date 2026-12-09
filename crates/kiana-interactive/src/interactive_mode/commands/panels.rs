//! Routes built-in TUI panel commands before ordinary messages.

use std::cell::RefCell;
use std::rc::Rc;

use crate::components::todo_panel::TodoPanel;

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus};

mod work_engine;

pub(in crate::interactive_mode) use work_engine::work_engine_subcommands;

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
        if self.try_dispatch_work_engine_command(text) {
            return true;
        }
        // 文本面板共用异步入口。`/work` 与 `/restore` 的输出依赖账本或 checkpoint I/O。
        if matches!(
            text.split_whitespace().next(),
            Some("/work" | "/restore" | "/context" | "/sandbox")
        ) {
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
            self.show_cockpit_permissions();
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
            self.show_cockpit_tasks();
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
        use kiana_session::panel_commands::{
            WORK_COMMAND_USAGE, execute_headless, execute_work, work_headless_policy,
        };

        let session = self.session();
        let work_args = text
            .strip_prefix("/work")
            .filter(|args| args.is_empty() || args.starts_with(char::is_whitespace));
        let output = if let Some(args) = work_args {
            if self.settings_manager().get_workbench_settings().readonly
                && work_headless_policy(args)
                    == Some(kiana_session::command_registry::HeadlessPolicy::Unsupported)
            {
                let message = match args.split_whitespace().next() {
                    Some("focus" | "use" | "clear") => {
                        "Workbench is read-only. Work focus change blocked."
                    }
                    _ => "Workbench is read-only. Work change blocked.",
                };
                self.show_warning(message);
                return;
            }
            if args.trim() == "handoff" {
                Some(super::super::workbench_runtime::focused_work_handoff(&session).await)
            } else {
                Some(execute_work(&session, args).await)
            }
        } else {
            execute_headless(&session, text).await
        };
        match output {
            Some(Ok(output)) => self.show_panel_text(&output),
            Some(Err(message)) => self.show_warning(&message),
            None => self.show_warning(WORK_COMMAND_USAGE),
        }
        if work_args.is_some() {
            self.refresh_workbench_now().await;
        }
    }
}
