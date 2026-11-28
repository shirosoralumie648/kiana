//! `/memory` 的参数解析、管理操作和外部编辑器交接。

use kiana_session::memory_admin::{
    MemoryAdmin, MemoryAdminError, MemoryScope, format_audit, format_list, format_rebuild,
    format_show, format_status,
};
use kiana_tui::tui::TuiStopOptions;

use crate::external_editor::{
    ExternalEditorOptions, ExternalEditorOutcome, edit_in_external_editor_with_reason,
};

use super::InteractiveMode;

const USAGE: &str =
    "Usage: /memory [status|list|show <id>|edit <id>|rebuild|audit] [--scope user|project]";
const AUDIT_LIMIT: usize = 20;

enum MemoryCommand<'a> {
    Status,
    List(Option<MemoryScope>),
    Show(MemoryScope, &'a str),
    Edit(MemoryScope, &'a str),
    Rebuild(MemoryScope, bool),
    Audit(MemoryScope),
}

impl<'a> MemoryCommand<'a> {
    fn parse(args: &'a str) -> Option<Self> {
        let mut args = args.split_whitespace();
        let command = args.next().unwrap_or("status");
        let id = if matches!(command, "show" | "edit") {
            Some(args.next().filter(|id| !id.starts_with('-'))?)
        } else {
            None
        };
        let mut scope = None;
        let mut force = false;
        while let Some(arg) = args.next() {
            match arg {
                "--scope" if scope.is_none() && command != "status" => {
                    scope = Some(match args.next()? {
                        "user" => MemoryScope::User,
                        "project" => MemoryScope::Project,
                        _ => return None,
                    });
                }
                "--force" if command == "rebuild" && !force => force = true,
                _ => return None,
            }
        }
        let selected_scope = scope.unwrap_or(MemoryScope::Project);
        Some(match command {
            "status" => Self::Status,
            "list" => Self::List(scope),
            "show" => Self::Show(selected_scope, id?),
            "edit" => Self::Edit(selected_scope, id?),
            "rebuild" => Self::Rebuild(selected_scope, force),
            "audit" => Self::Audit(selected_scope),
            _ => return None,
        })
    }
}

impl InteractiveMode {
    pub(super) async fn handle_memory_command(&mut self, args: String) {
        let Some(command) = MemoryCommand::parse(&args) else {
            self.show_panel_text(USAGE);
            return;
        };
        let admin = self.session().memory_admin();
        let output = match command {
            MemoryCommand::Status => admin.status().map(|status| format_status(&status)),
            MemoryCommand::List(scope) => admin.list(scope).map(|entries| format_list(&entries)),
            MemoryCommand::Show(scope, id) => {
                admin.show(scope, id).map(|entry| format_show(&entry))
            }
            MemoryCommand::Rebuild(scope, force) => admin
                .rebuild(scope, force)
                .map(|view| format_rebuild(&view)),
            MemoryCommand::Audit(scope) => admin
                .audit(scope, AUDIT_LIMIT)
                .map(|view| format_audit(&view, AUDIT_LIMIT)),
            MemoryCommand::Edit(scope, id) => {
                if let Err(error) = self.edit_memory_entry(&admin, scope, id).await {
                    self.show_panel_text(&error.to_string());
                }
                return;
            }
        };
        match output {
            Ok(text) => self.show_panel_text(&text),
            Err(error) => self.show_panel_text(&error.to_string()),
        }
    }

    async fn edit_memory_entry(
        &mut self,
        admin: &MemoryAdmin,
        scope: MemoryScope,
        id: &str,
    ) -> Result<(), MemoryAdminError> {
        let original = admin.entry_text(scope, id).map_err(|error| match error {
            MemoryAdminError::Absent { .. } => MemoryAdminError::NotFound {
                scope,
                id: id.to_owned(),
            },
            error => error,
        })?;
        let command = self.settings_manager().get_external_editor_command();
        self.inner.borrow_mut().ui.stop(TuiStopOptions::default());
        let result = edit_in_external_editor_with_reason(ExternalEditorOptions {
            command,
            content: original.clone(),
        })
        .await;
        {
            let mut inner = self.inner.borrow_mut();
            inner.ui.start();
            inner.ui.request_render(true);
        }

        let edited = match result {
            Ok(ExternalEditorOutcome::Complete(bytes)) => String::from_utf8(bytes)
                .map_err(|error| MemoryAdminError::EditorFailed(error.to_string()))?,
            Ok(ExternalEditorOutcome::Failed(reason)) => {
                return Err(MemoryAdminError::EditorFailed(reason));
            }
            Err(error) => return Err(MemoryAdminError::EditorFailed(error.to_string())),
        };
        if edited != original {
            let current = admin.entry_text(scope, id).map_err(|error| match error {
                MemoryAdminError::NotFound { .. } | MemoryAdminError::Absent { .. } => {
                    MemoryAdminError::PinnedEntryChanged
                }
                error => error,
            })?;
            if current != original {
                return Err(MemoryAdminError::PinnedEntryChanged);
            }
            let outcome = admin.replace_from_text(scope, id, &edited)?;
            self.show_panel_text(&format!(
                "Updated memory entry {} (revision {}, {} scope).",
                outcome.id,
                outcome.revision,
                outcome.scope.as_str()
            ));
        }
        Ok(())
    }

    /// 运行和交互分派相同的 `/memory` 处理器。
    #[doc(hidden)]
    pub async fn test_handle_memory_command(&self, args: &str) {
        self.clone().handle_memory_command(args.to_owned()).await;
    }
}
