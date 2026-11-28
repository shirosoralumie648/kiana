//! Built-in tool renderers, including the notebook and LSP summaries.

use std::sync::Arc;

use indexmap::IndexMap;
use kiana_core::ansi::strip_ansi;
use kiana_core::shell::sanitize_binary_output;
use kiana_tui::components::text_component::Text;

use crate::index::ToolName;
use crate::render_utils::{get_text_output, normalize_display_text};

#[path = "renderers/mod.rs"]
mod base;

pub use base::{
    ToolRenderers, bash, create_shell_renderers, edit, edit_renderers, find, find_renderers, grep,
    grep_renderers, ls, ls_renderers, read, read_renderers, write, write_renderers,
};

/// Built-in renderers in tool registry order.
pub fn create_all_tool_renderers() -> IndexMap<ToolName, ToolRenderers> {
    let mut renderers = base::create_all_tool_renderers();
    renderers.insert(ToolName::NotebookEdit, notebook_edit_renderers());
    renderers.insert(ToolName::Lsp, lsp_renderers());
    renderers
}

/// Fill missing renderer slots from the built-in tool with the same name.
pub fn with_built_in_renderers(
    tool_name: &str,
    definition: Option<ToolRenderers>,
) -> Option<ToolRenderers> {
    let built_in = match tool_name {
        "notebook_edit" => notebook_edit_renderers(),
        "lsp" => lsp_renderers(),
        _ => return base::with_built_in_renderers(tool_name, definition),
    };
    Some(match definition {
        None => built_in,
        Some(definition) => ToolRenderers {
            render_shell: definition.render_shell,
            render_call: definition.render_call.or(built_in.render_call),
            render_result: definition.render_result.or(built_in.render_result),
        },
    })
}

pub(crate) fn notebook_edit_renderers() -> ToolRenderers {
    summary_renderers("notebook_edit", "edit_mode", "replace", "notebook_path")
}

pub(crate) fn lsp_renderers() -> ToolRenderers {
    summary_renderers("lsp", "operation", "", "filePath")
}

fn summary_renderers(
    name: &'static str,
    operation_key: &'static str,
    default_operation: &'static str,
    path_key: &'static str,
) -> ToolRenderers {
    ToolRenderers {
        render_shell: None,
        render_call: Some(Arc::new(move |args, _, _| {
            let mut summary = name.to_owned();
            for field in [
                args[operation_key].as_str().unwrap_or(default_operation),
                args[path_key].as_str().unwrap_or_default(),
            ] {
                if !field.is_empty() {
                    summary.push(' ');
                    summary.push_str(&sanitize_binary_output(&strip_ansi(field)));
                }
            }
            Box::new(Text::with_padding(summary, 0, 0))
        })),
        render_result: Some(Arc::new(|result, _, _, _| {
            let text = get_text_output(Some(result), false);
            let summary = text.lines().next().unwrap_or_default();
            Box::new(Text::with_padding(normalize_display_text(summary), 0, 0))
        })),
    }
}
