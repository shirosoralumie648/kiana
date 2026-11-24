//! Configuration viewer for sessions without a registered MCP command.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::{Rc, Weak};

use kiana_builtin_extensions::mcp::config::LoadMcpConfigOptions;

use crate::components::mcp_dialog::{
    McpDialog, McpDialogCallbacks, McpDialogOptions, McpDialogSnapshot, write_mcp_server_enabled,
};

use super::super::{InteractiveMode, InteractiveModeInner};
use super::{SelectorCreation, SelectorFocus};

/// 对话框的共享槽位（刷新回调在构造前创建）。
type DialogSlot = Rc<RefCell<Weak<RefCell<McpDialog>>>>;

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
            self.show_mcp_configuration();
        } else {
            self.show_warning(
                "MCP actions require the MCP extension. Use /mcp to view the configuration.",
            );
        }
        self.clear_editor();
        true
    }

    fn show_mcp_configuration(&mut self) {
        let session = self.session();
        let settings = self.settings_manager();
        let cwd = PathBuf::from(session.session_manager().get_cwd());
        let options = LoadMcpConfigOptions {
            agent_dir: kiana_core::config::get_agent_dir(),
            cwd,
            project_trusted: settings.is_project_trusted(),
        };
        let snapshot = McpDialogSnapshot::load(options.clone());
        let weak = self.downgrade();

        self.show_selector(move |_mode, done| {
            let slot: DialogSlot = Rc::new(RefCell::new(Weak::new()));

            let callbacks = McpDialogCallbacks {
                on_toggle: {
                    let slot = Rc::clone(&slot);
                    let weak = weak.clone();
                    let options = options.clone();
                    Box::new(move |row, enabled| {
                        write_mcp_server_enabled(row, enabled)?;
                        schedule_refresh(&slot, &options, &weak);
                        Ok(())
                    })
                },
                on_refresh: {
                    let slot = Rc::clone(&slot);
                    let weak = weak.clone();
                    let options = options.clone();
                    Box::new(move || schedule_refresh(&slot, &options, &weak))
                },
                on_close: Box::new(move || done.finish()),
                ..Default::default()
            };

            let dialog = Rc::new(RefCell::new(McpDialog::configuration_only(
                McpDialogOptions {
                    snapshot,
                    callbacks,
                },
            )));
            *slot.borrow_mut() = Rc::downgrade(&dialog);
            SelectorCreation {
                component: kiana_tui::layout_node::shared(Rc::clone(&dialog)),
                focus: SelectorFocus::Component,
                dispose: None,
            }
        });
    }
}

/// 重新读取 `mcp.json` 并回填面板（延迟到本次输入分发之后）。
fn schedule_refresh(
    slot: &DialogSlot,
    options: &LoadMcpConfigOptions,
    weak: &Weak<RefCell<InteractiveModeInner>>,
) {
    let slot = Rc::clone(slot);
    let options = options.clone();
    let weak = weak.clone();
    tokio::task::spawn_local(async move {
        let dialog = slot.borrow().upgrade();
        if let Some(dialog) = dialog {
            let snapshot = McpDialogSnapshot::load(options);
            dialog.borrow_mut().set_snapshot(snapshot);
        }
        if let Some(inner) = weak.upgrade() {
            InteractiveMode { inner }.request_render();
        }
    });
}
