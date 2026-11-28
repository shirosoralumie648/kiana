//! Cell-level editing for Jupyter notebooks.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

use kiana_agent_core::types::{
    AgentTool, AgentToolError, AgentToolResult, AgentToolUpdateCallback, BoxFuture,
};
use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};
use kiana_ext_api::tool_types::{ToolDefinition, ToolDefinitionExecute};
use kiana_ext_api::types::ExtensionToolContextApi;
use kiana_sandbox::ExecutionPolicy;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::definition::wrap_tool_definition;
use crate::file_mutation_queue::try_with_file_mutation_queue;
use crate::path_utils::resolve_to_cwd;
use crate::read::{
    PriorReadStatus, ReadRecord, ReadStateRegistry, ToolOperationError, effective_cwd,
    file_changed_since_read_error, fingerprint_bytes, prior_read_verification_error,
    read_before_write_error, read_not_text_error, sandbox_denied_error,
};
use crate::renderers::notebook_edit_renderers;

const NAME: &str = "notebook_edit";

/// Session state and write policy for NotebookEdit.
#[derive(Debug, Clone, Default)]
pub struct NotebookEditToolOptions {
    pub read_state: Option<Arc<ReadStateRegistry>>,
    pub execution_policy: Option<Arc<ExecutionPolicy>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotebookEditInput {
    notebook_path: String,
    cell_id: Option<String>,
    new_source: String,
    cell_type: Option<CellType>,
    #[serde(default)]
    edit_mode: EditMode,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum CellType {
    Code,
    Markdown,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum EditMode {
    #[default]
    Replace,
    Insert,
    Delete,
}

struct NotebookEditExecute {
    cwd: String,
    read_state: Arc<ReadStateRegistry>,
    execution_policy: Option<Arc<ExecutionPolicy>>,
}

fn error(name: &str, message: impl Into<String>) -> AgentToolError {
    AgentToolError {
        name: Some(name.to_owned()),
        message: message.into(),
        stack: None,
    }
}

fn invalid_input(message: impl Into<String>) -> AgentToolError {
    error("InvalidNotebookEditInput", message)
}

fn invalid_notebook(message: impl Into<String>) -> AgentToolError {
    error("InvalidNotebook", message)
}

fn operation_error(operation: ToolOperationError) -> AgentToolError {
    error(
        operation.code.as_deref().unwrap_or("NotebookIoError"),
        operation.message,
    )
}

fn io_error(operation: &str, path: &Path, cause: io::Error) -> AgentToolError {
    operation_error(ToolOperationError::from_io(operation, path, cause))
}

// A rename could otherwise replace a read-only file in a writable directory.
fn writable_permissions(path: &Path) -> Result<fs::Permissions, AgentToolError> {
    let permissions = fs::metadata(path)
        .map_err(|cause| io_error("stat", path, cause))?
        .permissions();
    if permissions.readonly() {
        return Err(io_error(
            "write",
            path,
            io::ErrorKind::PermissionDenied.into(),
        ));
    }
    Ok(permissions)
}

fn check_cancelled(signal: &CancellationToken) -> Result<(), AgentToolError> {
    if signal.is_cancelled() {
        return Err(error("AbortError", "Operation aborted"));
    }
    Ok(())
}

fn require_prior_read(
    state: &ReadStateRegistry,
    path: &Path,
) -> Result<ReadRecord, AgentToolError> {
    match state.check_prior_read(path) {
        // Notebook Read renders cells and records a fingerprint without JSON line ranges.
        PriorReadStatus::Fresh(record) => Ok(record),
        PriorReadStatus::Missing => Err(read_before_write_error(path)),
        PriorReadStatus::Changed(reason) => Err(file_changed_since_read_error(path, &reason)),
        PriorReadStatus::Unverifiable(reason) => Err(prior_read_verification_error(path, &reason)),
        PriorReadStatus::NotText => Err(read_not_text_error(path)),
    }
}

fn cell_index(cells: &[JsonValue], id: &str) -> Result<usize, AgentToolError> {
    cells
        .iter()
        .position(|cell| cell["id"].as_str() == Some(id))
        .or_else(|| {
            let index = id.strip_prefix("cell-")?;
            if !index.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            index
                .parse::<usize>()
                .ok()
                .filter(|index| *index < cells.len())
        })
        .ok_or_else(|| {
            error(
                "NotebookCellNotFound",
                format!("Cell with ID {id:?} not found in notebook."),
            )
        })
}

fn apply_edit(
    nb: &mut JsonValue,
    input: NotebookEditInput,
) -> Result<(String, usize), AgentToolError> {
    let format = nb["nbformat"].as_u64().unwrap_or_default();
    let minor = nb["nbformat_minor"].as_u64().unwrap_or_default();
    let cells = nb
        .get_mut("cells")
        .and_then(JsonValue::as_array_mut)
        .ok_or_else(|| invalid_notebook("Invalid notebook: expected a cells array."))?;
    let index = input
        .cell_id
        .as_deref()
        .map(|id| cell_index(cells, id))
        .transpose()?;

    match input.edit_mode {
        EditMode::Insert => {
            let cell_type = input.cell_type.ok_or_else(|| {
                invalid_input("Cell type is required when using edit_mode=insert.")
            })?;
            let mut cell = json!({"cell_type": cell_type});
            if format > 4 || (format == 4 && minor >= 5) {
                let ids: HashSet<&str> = cells
                    .iter()
                    .filter_map(|cell| cell["id"].as_str())
                    .collect();
                let id = (cells.len()..)
                    .map(|index| format!("kiana-{index}"))
                    .find(|id| !ids.contains(id.as_str()))
                    .expect("a finite notebook cannot exhaust cell IDs");
                cell["id"] = json!(id);
            }
            cell["source"] = json!(input.new_source);
            cell["metadata"] = json!({});
            if matches!(cell_type, CellType::Code) {
                cell["execution_count"] = JsonValue::Null;
                cell["outputs"] = json!([]);
            }
            let index = index.map_or(0, |index| index + 1);
            let id = cell["id"]
                .as_str()
                .map_or_else(|| format!("cell-{index}"), str::to_owned);
            cells.insert(index, cell);
            Ok((id, index))
        }
        EditMode::Replace | EditMode::Delete => {
            let index = index
                .ok_or_else(|| invalid_input("Cell ID must be specified for replace or delete."))?;
            let id = input.cell_id.expect("resolved cell index requires an ID");
            if matches!(input.edit_mode, EditMode::Delete) {
                cells.remove(index);
            } else {
                let cell = cells[index].as_object_mut().ok_or_else(|| {
                    invalid_notebook(format!("Invalid notebook: cell {index} must be an object."))
                })?;
                if let Some(parts) = cell.get("source").and_then(JsonValue::as_array) {
                    let current: String = parts.iter().filter_map(JsonValue::as_str).collect();
                    if current != input.new_source {
                        cell.insert(
                            "source".to_owned(),
                            json!(input.new_source.split_inclusive('\n').collect::<Vec<_>>()),
                        );
                    }
                } else {
                    cell.insert("source".to_owned(), json!(input.new_source));
                }
                if let Some(cell_type) = input.cell_type {
                    if matches!(cell_type, CellType::Code)
                        && cell.get("cell_type").and_then(JsonValue::as_str) != Some("code")
                    {
                        cell.shift_remove("attachments");
                    }
                    cell.insert("cell_type".to_owned(), json!(cell_type));
                }
                if cell.get("cell_type").and_then(JsonValue::as_str) == Some("code") {
                    cell.insert("execution_count".to_owned(), JsonValue::Null);
                    cell.insert("outputs".to_owned(), json!([]));
                } else if matches!(input.cell_type, Some(CellType::Markdown)) {
                    cell.shift_remove("execution_count");
                    cell.shift_remove("outputs");
                }
            }
            Ok((id, index))
        }
    }
}

impl NotebookEditExecute {
    fn edit(
        &self,
        absolute_path: &Path,
        input: NotebookEditInput,
        policy: &ExecutionPolicy,
        signal: &CancellationToken,
    ) -> Result<AgentToolResult<JsonValue>, AgentToolError> {
        check_cancelled(signal)?;
        let path = policy
            .check_write_path(absolute_path)
            .map_err(sandbox_denied_error)?;
        let before = require_prior_read(&self.read_state, &path)?;
        let original = fs::read(&path).map_err(|cause| io_error("read", &path, cause))?;
        if fingerprint_bytes(&original) != before.content_hash {
            return Err(file_changed_since_read_error(&path, "content hash changed"));
        }

        let source = std::str::from_utf8(&original)
            .map_err(|cause| invalid_notebook(format!("Invalid notebook JSON: {cause}")))?;
        let mut nb = kiana_json::parse(source.strip_prefix('\u{feff}').unwrap_or(source))
            .map_err(|cause| invalid_notebook(format!("Invalid notebook JSON: {cause}")))?;
        let mode = input.edit_mode;
        let (cell_id, cell_index) = apply_edit(&mut nb, input)?;
        let mut updated = kiana_json::stringify_pretty(&nb, 1);
        updated.push('\n');

        check_cancelled(signal)?;
        let parent = path
            .parent()
            .expect("a regular file has a parent directory");
        policy
            .check_write_path(parent)
            .map_err(sandbox_denied_error)?;
        let permissions = writable_permissions(&path)?;
        writable_permissions(parent)?;
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .map_err(|cause| io_error("open", &path, cause))?;

        let mut staged = tempfile::Builder::new()
            .prefix(".kiana-notebook-")
            .suffix(".staging")
            .tempfile_in(parent)
            .map_err(|cause| io_error("create", parent, cause))?;
        staged
            .write_all(updated.as_bytes())
            .and_then(|()| staged.as_file().set_permissions(permissions))
            .and_then(|()| staged.as_file().sync_all())
            .map_err(|cause| io_error("write", &path, cause))?;

        if policy
            .check_write_path(absolute_path)
            .map_err(sandbox_denied_error)?
            != path
        {
            return Err(file_changed_since_read_error(
                &path,
                "the write target changed",
            ));
        }
        let current = require_prior_read(&self.read_state, &path)?;
        if (
            current.dev,
            current.ino,
            current.mtime,
            current.content_hash,
        ) != (before.dev, before.ino, before.mtime, before.content_hash)
        {
            return Err(file_changed_since_read_error(
                &path,
                "the file changed during the edit",
            ));
        }
        check_cancelled(signal)?;
        if std::env::var_os("KIANA_NOTEBOOK_CRASH_BEFORE_RENAME").is_some_and(|value| value == "1")
        {
            // abort skips Drop. Unlink the fully written staging file before injecting the crash.
            staged
                .close()
                .map_err(|cause| io_error("unlink", parent, cause))?;
            std::process::abort();
        }
        staged
            .persist(&path)
            .map_err(|cause| io_error("rename", &path, cause.error))?;
        // Preserve the same scope as Notebook Read, which exposes cells rather than JSON lines.
        self.read_state
            .record_write(&path, updated.as_bytes(), false);

        let action = match mode {
            EditMode::Replace => "Replaced",
            EditMode::Insert => "Inserted",
            EditMode::Delete => "Deleted",
        };
        Ok(AgentToolResult {
            content: vec![UserContentBlock::Text(TextContent {
                kind_text: TextKind::Text,
                text: format!("{action} cell {cell_id:?} in notebook {}.", path.display()),
                text_signature: None,
            })],
            details: json!({"cell_id": cell_id, "cell_index": cell_index, "edit_mode": mode}),
            structured_content: None,
            usage: None,
            is_error: None,
            terminate: None,
        })
    }
}

impl ToolDefinitionExecute for NotebookEditExecute {
    fn execute<'a>(
        &'a self,
        _tool_call_id: &'a str,
        params: JsonValue,
        signal: Option<&'a CancellationToken>,
        _on_update: Option<AgentToolUpdateCallback>,
        ctx: Arc<dyn ExtensionToolContextApi>,
    ) -> BoxFuture<'a, Result<AgentToolResult<JsonValue>, AgentToolError>> {
        Box::pin(async move {
            let signal = signal.cloned().unwrap_or_default();
            check_cancelled(&signal)?;
            let input: NotebookEditInput =
                serde_json::from_value(params).map_err(|cause| invalid_input(cause.to_string()))?;
            if Path::new(&input.notebook_path)
                .extension()
                .is_none_or(|ext| ext != "ipynb")
            {
                return Err(invalid_input(
                    "File must be a Jupyter notebook (.ipynb file).",
                ));
            }
            if matches!(input.edit_mode, EditMode::Insert) && input.cell_type.is_none() {
                return Err(invalid_input(
                    "Cell type is required when using edit_mode=insert.",
                ));
            }
            let cwd = effective_cwd(&ctx, &self.cwd);
            let path = resolve_to_cwd(&input.notebook_path, &cwd);
            let policy = self
                .execution_policy
                .clone()
                .unwrap_or_else(|| Arc::new(ExecutionPolicy::from_env(&cwd)));
            tokio::select! {
                biased;
                () = signal.cancelled() => Err(error("AbortError", "Operation aborted")),
                result = try_with_file_mutation_queue(path.clone(), || async {
                    self.edit(&path, input, &policy, &signal)
                }) => result.map_err(operation_error)?,
            }
        })
    }
}

/// Construct the NotebookEdit definition.
pub fn create_notebook_edit_tool_definition(
    cwd: impl Into<String>,
    options: Option<NotebookEditToolOptions>,
) -> ToolDefinition {
    let options = options.unwrap_or_default();
    let renderers = notebook_edit_renderers();
    ToolDefinition {
        name: NAME.to_owned(),
        label: NAME.to_owned(),
        description: "Replace, insert, or delete a cell in a Jupyter notebook (.ipynb). Read the notebook before editing it.".to_owned(),
        prompt_snippet: Some("Edit cells in a Jupyter notebook".to_owned()),
        prompt_guidelines: None,
        parameters: json!({
            "type": "object",
            "properties": {
                "notebook_path": {"type": "string", "description": "Path to the Jupyter notebook."},
                "cell_id": {"type": "string", "description": "Cell ID or cell-N index. Insert after this cell, or at the beginning when omitted."},
                "new_source": {"type": "string", "description": "New cell source. Use an empty string for delete."},
                "cell_type": {"type": "string", "enum": ["code", "markdown"], "description": "Required for insert. Defaults to the current type for replace."},
                "edit_mode": {"type": "string", "enum": ["replace", "insert", "delete"], "description": "Defaults to replace."}
            },
            "required": ["notebook_path", "new_source"],
            "additionalProperties": false
        }),
        constrained_sampling: None,
        render_shell: renderers.render_shell,
        prepare_arguments: None,
        output_schema: None,
        exposure: None,
        namespace: None,
        reaches_tools: None,
        annotations: None,
        default_active: Some(true),
        prepare_loadout: None,
        execution_mode: None,
        execute: Arc::new(NotebookEditExecute {
            cwd: cwd.into(),
            read_state: options.read_state.unwrap_or_else(ReadStateRegistry::global),
            execution_policy: options.execution_policy,
        }),
        render_call: renderers.render_call,
        render_result: renderers.render_result,
    }
}

/// Construct the NotebookEdit tool for standalone execution.
pub fn create_notebook_edit_tool(
    cwd: impl Into<String>,
    options: Option<NotebookEditToolOptions>,
) -> AgentTool {
    wrap_tool_definition(create_notebook_edit_tool_definition(cwd, options), None)
}
