//! Reads and remembers the project runtime environment for an IDE Space.

use std::path::{Path, PathBuf};

use hyper::StatusCode;
use kiana_core::project_environment::{self, EnvironmentChoice, ProjectEnvironment, Runtime};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::daemon::query_param;

use super::{IdeError, paths, space::Space};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SelectEnvironment {
    runtime: String,
    #[serde(default)]
    choice: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
}

pub(super) fn read(space: &Space, query: Option<&str>) -> Result<Value, IdeError> {
    let raw = query_param(query, "cwd").unwrap_or_default();
    let cwd = resolve_cwd(space, &raw)?;
    if !space.trusted() {
        return Ok(untrusted_value(space, &cwd));
    }
    Ok(value(space, &cwd))
}

pub(super) fn select(space: &Space, request: SelectEnvironment) -> Result<Value, IdeError> {
    if !space.trusted() {
        return Err(IdeError::new(
            StatusCode::FORBIDDEN,
            "E_WORKSPACE_UNTRUSTED",
            "Trust this Space before changing its runtime environment",
        ));
    }
    let runtime = Runtime::from_id(&request.runtime)
        .ok_or_else(|| IdeError::invalid("Unknown runtime name"))?;
    let cwd = resolve_cwd(space, request.cwd.as_deref().unwrap_or_default())?;
    project_environment::select_environment(
        &space.root,
        &cwd,
        runtime,
        request.choice.as_deref(),
        true,
    )
    .map_err(|message| {
        IdeError::with_message(StatusCode::BAD_REQUEST, "E_INVALID_ENV_CHOICE", message)
    })?;
    Ok(value(space, &cwd))
}

fn resolve_cwd(space: &Space, raw: &str) -> Result<PathBuf, IdeError> {
    let relative = paths::relative_path(raw)?;
    let resolved = paths::resolve(&space.root, &relative, false)?;
    if !resolved.metadata()?.is_dir() {
        return Err(IdeError::invalid("Environment cwd must be a directory"));
    }
    Ok(resolved)
}

fn relative_cwd(space: &Space, cwd: &Path) -> String {
    cwd.strip_prefix(&space.root)
        .map(paths::wire_path)
        .unwrap_or_default()
}

fn untrusted_value(space: &Space, cwd: &Path) -> Value {
    json!({
        "trusted": false,
        "cwd": relative_cwd(space, cwd),
        "summary": [],
        "problems": [],
        "choices": [],
        "selection_required": false,
        "envrc_present": false,
        "envrc_preview": null,
    })
}

fn value(space: &Space, cwd: &Path) -> Value {
    let environment = ProjectEnvironment::resolve(&space.root, cwd, true);
    let problems: Vec<String> = environment
        .python_problem
        .iter()
        .cloned()
        .chain(environment.node_warning())
        .chain(environment.rust_problem.iter().cloned())
        .chain(environment.go_problem.iter().cloned())
        .chain(environment.java_problem.iter().cloned())
        .collect();
    let choices: Vec<Value> = environment.choices.iter().map(choice_json).collect();
    let preview = environment
        .envrc_present
        .then(|| project_environment::envrc_preview(&space.root, cwd))
        .flatten();
    json!({
        "trusted": true,
        "cwd": relative_cwd(space, cwd),
        "summary": environment.summary_lines(),
        "problems": problems,
        "choices": choices,
        "selection_required": environment.selection_required,
        "envrc_present": environment.envrc_present,
        "envrc_preview": preview,
    })
}

fn choice_json(choice: &EnvironmentChoice) -> Value {
    json!({
        "runtime": choice.runtime.id(),
        "id": choice.id,
        "label": choice.label,
        "source": choice.source,
        "version": choice.version,
        "root": choice.root.to_string_lossy(),
        "bin": choice.bin.to_string_lossy(),
    })
}
