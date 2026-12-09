//! IDE requests to pin context or exclude memory for a space.

use hyper::StatusCode;
use kiana_session::cockpit_projection::{ControlError, MAX_PIN_BYTES};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{IdeError, Space, files, paths};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pin {
    path: String,
    #[serde(default = "enabled")]
    pinned: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ExcludeMemory {
    #[serde(alias = "id")]
    memory_id: String,
    #[serde(default = "enabled")]
    excluded: bool,
}

pub(super) fn pin(space: &Space, request: Pin) -> Result<Value, IdeError> {
    let path = paths::relative_path(&request.path)?;
    if path.as_os_str().is_empty() {
        return Err(IdeError::invalid("A file path is required"));
    }
    paths::resolve(&space.root, &path, !request.pinned)?;
    let path = paths::wire_path(&path);
    if request.pinned && files::preview_text(&space.root, &path, MAX_PIN_BYTES).is_none() {
        return Err(IdeError::invalid(
            "Pin a readable UTF-8 file of at most 32 KiB",
        ));
    }
    space
        .context
        .set_pin(path.clone(), request.pinned)
        .map_err(control_error)?;
    Ok(json!({"ok": true, "path": path, "pinned": request.pinned}))
}

pub(super) fn exclude_memory(space: &Space, request: ExcludeMemory) -> Result<Value, IdeError> {
    space
        .context
        .set_memory_excluded(request.memory_id.clone(), request.excluded)
        .map_err(control_error)?;
    Ok(json!({"ok": true, "memory_id": request.memory_id, "excluded": request.excluded}))
}

fn control_error(error: ControlError) -> IdeError {
    match error {
        ControlError::InvalidMemoryId => IdeError::invalid("Invalid memory identifier"),
        ControlError::Capacity => IdeError::new(
            StatusCode::CONFLICT,
            "E_CONTEXT_CAPACITY",
            "Context selection is full",
        ),
    }
}

fn enabled() -> bool {
    true
}
