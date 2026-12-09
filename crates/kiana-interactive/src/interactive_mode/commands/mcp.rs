//! Read-only configuration viewer for sessions without a registered MCP command.

use kiana_extensions::builtins::mcp::config::LoadMcpConfigOptions;

use crate::components::mcp_dialog::{
    McpDialog, McpDialogCallbacks, McpDialogOptions, McpDialogSnapshot,
};

use super::super::InteractiveMode;
use super::{SelectorCreation, SelectorFocus, shared_component};

impl InteractiveMode {
    pub(crate) fn handle_unavailable_mcp_command(&mut self, text: &str) -> bool {
        let Some(args) = text.strip_prefix("/mcp") else {
            return false;
        };
        if !args.is_empty() && !args.starts_with(char::is_whitespace) {
            return false;
        }
        if self.is_extension_command(text) {
            return false;
        }

        if args.is_empty() {
            let session = self.session();
            let settings = self.settings_manager();
            let options = LoadMcpConfigOptions {
                agent_dir: if std::env::var_os("KIANA_CODING_AGENT_DIR").is_some() {
                    kiana_core::config::get_agent_dir()
                } else {
                    settings.agent_dir()
                },
                cwd: session.session_manager().get_cwd().into(),
                project_trusted: settings.is_project_trusted(),
            };
            let snapshot = McpDialogSnapshot::load_for_inspection(options);
            self.show_selector(move |_, done| SelectorCreation {
                component: shared_component(McpDialog::configuration_only(McpDialogOptions {
                    snapshot,
                    callbacks: McpDialogCallbacks {
                        on_close: Box::new(move || done.finish()),
                        ..Default::default()
                    },
                })),
                focus: SelectorFocus::Component,
                dispose: None,
            });
        } else {
            self.show_warning(
                "MCP actions require the MCP extension. Use /mcp to view the configuration.",
            );
        }
        self.clear_editor();
        true
    }
}
