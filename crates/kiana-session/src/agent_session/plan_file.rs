//! Render and atomically publish the session plan, and read back editor changes.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use kiana_agent_core::types::AgentToolError;
use kiana_policy::PermissionRequest;
use serde_json::{Value, json};

use super::super::{AgentSession, Core, SessionPlanState, lock, setup::workspace_paths};
use super::tool_error;

impl AgentSession {
    /// Project the active plan for an interactive client without exposing file paths.
    pub fn plan_for_review(&self) -> SessionPlanState {
        let mut state = lock(&self.core.plan_state).clone();
        state.path = None;
        state
    }

    /// Return the existing plan file or materialize a draft for an external editor.
    pub fn ensure_plan_file_for_edit(&self) -> Result<PathBuf, AgentToolError> {
        self.core
            .ensure_plan_file_for_edit()
            .map_err(|error| tool_error(format!("Could not open the plan file: {error}")))
    }

    /// Persist Markdown read back from the editor when its contents changed.
    pub fn apply_plan_file_edit(
        &self,
        path: &Path,
        new_content: &str,
    ) -> Result<bool, AgentToolError> {
        self.core.apply_plan_file_edit(path, new_content)
    }

    /// Read back the editor file and compare it with the Markdown read before opening the editor.
    pub fn read_back_plan_file_edit(
        &self,
        path: &Path,
        original_content: &str,
    ) -> Result<bool, AgentToolError> {
        let path = self.core.checked_editor_path(path)?;
        let content = read_plan_file(&path)
            .map_err(|error| tool_error(format!("Could not read the plan file: {error}")))?;
        if content == original_content {
            return Ok(false);
        }
        self.core.save_editor_content(&path, content)
    }
}

impl Core {
    fn plan_file_roots(&self, permissions: &Value) -> io::Result<Vec<PathBuf>> {
        let cwd = Path::new(&self.cwd);
        let agent_dir = std::path::absolute(self.settings_manager.agent_dir())?;
        Ok([agent_dir, cwd.to_path_buf()]
            .into_iter()
            .chain(workspace_paths(cwd, permissions).filter(|path| path.is_absolute()))
            .collect())
    }

    fn ensure_plan_file_for_edit(&self) -> io::Result<PathBuf> {
        let mut state = lock(&self.plan_state);
        if let Some(raw) = state.path.as_deref() {
            let raw = raw.trim();
            let raw = raw
                .strip_prefix("local://")
                .or_else(|| raw.strip_prefix("local:/"))
                .unwrap_or(raw);
            let path = self.checked_plan_path(raw)?;
            match read_plan_file(&path) {
                Ok(content) => {
                    // Legacy path-only plans need a baseline before the editor changes the file.
                    state.content.get_or_insert(content);
                    return Ok(path);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        self.write_plan_file(&state)
    }

    fn checked_plan_path(&self, path: &str) -> io::Result<PathBuf> {
        let config = self.settings_manager.resolved();
        let roots = self.plan_file_roots(&config.value()["permissions"])?;
        let path = resolve_inside(Path::new(&self.cwd), path, &roots).ok_or_else(|| {
            io::Error::new(io::ErrorKind::PermissionDenied, "Invalid plan file path")
        })?;
        path_text(&path)?;
        Ok(path)
    }

    fn checked_editor_path(&self, path: &Path) -> Result<PathBuf, AgentToolError> {
        let path = path_text(path).map_err(|error| tool_error(error.to_string()))?;
        self.checked_plan_path(path)
            .map_err(|error| tool_error(error.to_string()))
    }

    fn apply_plan_file_edit(&self, path: &Path, new_content: &str) -> Result<bool, AgentToolError> {
        let path = self.checked_editor_path(path)?;
        self.save_editor_content(&path, new_content.to_owned())
    }

    fn save_editor_content(&self, path: &Path, content: String) -> Result<bool, AgentToolError> {
        let path = path_text(path).map_err(|error| tool_error(error.to_string()))?;
        let session_id = self.session_id();
        self.save_plan_content_edit(Some(path.to_owned()), content, Some(&session_id), None)
    }

    pub(super) fn write_plan_file(&self, state: &SessionPlanState) -> io::Result<PathBuf> {
        let config = self.settings_manager.resolved();
        let roots = self.plan_file_roots(&config.value()["permissions"])?;
        let cwd = Path::new(&self.cwd);
        let directory = config.value()["planning"]["plansDirectory"]
            .as_str()
            .and_then(|configured| resolve_inside(cwd, configured, &roots))
            .unwrap_or_else(|| roots[0].join("plans"));
        let directory = resolve_inside(cwd, path_text(&directory)?, &roots).ok_or_else(|| {
            io::Error::new(io::ErrorKind::PermissionDenied, "Invalid plans directory")
        })?;
        fs::create_dir_all(&directory)?;
        let directory = directory.canonicalize()?;
        if resolve_inside(cwd, path_text(&directory)?, &roots).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Invalid plans directory",
            ));
        }
        check_directory_writable(&directory)?;

        let session_id = self.session_id();
        let id = plan_id(state, &session_id);
        let id_suffix = slug(id, 12).unwrap_or_else(|| "draft".into());
        let title = plan_title(state);
        let stem = slug(&title, 64)
            .or_else(|| state.steps.first().and_then(|step| slug(&step.step, 64)))
            .unwrap_or_else(|| format!("plan-{id_suffix}"));
        let document = render_plan(state, &session_id);
        let mut temp = tempfile::Builder::new()
            .suffix(".tmp")
            .tempfile_in(&directory)?;
        temp.write_all(document.as_bytes())?;
        temp.as_file().sync_all()?;

        let primary = directory.join(format!("{stem}.md"));
        let collision = directory.join(format!("{stem}-{id_suffix}.md"));
        for path in [primary, collision] {
            match temp.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    temp = error.file;
                    if belongs_to_plan(&path, id)? {
                        temp.persist(&path)?;
                        return Ok(path);
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Plan file name is in use",
        ))
    }
}

fn resolve_inside(cwd: &Path, path: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let request = PermissionRequest::from_tool_call("write", &json!({"path": path}), cwd);
    if request.paths_inside(roots) {
        request.paths.into_iter().next()
    } else {
        None
    }
}

fn path_text(path: &Path) -> io::Result<&str> {
    path.to_str()
        .filter(|value| !value.chars().any(char::is_control))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid plan file path"))
}

fn read_plan_file(path: &Path) -> io::Result<String> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid plan file",
        ));
    }
    fs::read_to_string(path)
}

fn check_directory_writable(directory: &Path) -> io::Result<()> {
    let permissions = fs::metadata(directory)?.permissions();
    if permissions.readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Plans directory is read-only",
        ));
    }
    Ok(())
}

pub(super) fn plan_id<'a>(state: &'a SessionPlanState, session_id: &'a str) -> &'a str {
    state
        .plan_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or(session_id)
}

fn id_field(id: &str) -> String {
    if id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        format!("planId: {id}")
    } else {
        format!(
            "planId: {}",
            kiana_json::stringify(&Value::String(id.to_owned()))
        )
    }
}

fn belongs_to_plan(path: &Path, id: &str) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            let prefix = format!("---\nkianaPlan: 1\n{}\n", id_field(id));
            Ok(BufReader::new(File::open(path)?)
                .fill_buf()?
                .starts_with(prefix.as_bytes()))
        }
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn slug(text: &str, max_bytes: usize) -> Option<String> {
    let mut stem = String::new();
    let mut separator = false;
    for character in text.chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() {
            let extra_bytes = usize::from(separator) + character.len_utf8();
            if stem.len() + extra_bytes > max_bytes {
                break;
            }
            if separator {
                stem.push('-');
            }
            stem.push(character);
            separator = false;
        } else {
            separator = !stem.is_empty();
        }
    }
    // These device names are reserved by Windows even with a file extension.
    if matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    {
        stem.insert_str(0, "plan-");
    }
    (!stem.is_empty()).then_some(stem)
}

pub(super) fn markdown_body(content: &str) -> &str {
    let mut lines = content
        .splitn(7, '\n')
        .map(|line| line.trim_end_matches('\r'));
    if lines.next() == Some("---")
        && lines.next() == Some("kianaPlan: 1")
        && lines
            .next()
            .is_some_and(|line| line.starts_with("planId: "))
        && lines
            .next()
            .is_some_and(|line| line.starts_with("revision: "))
        && matches!(lines.next(), Some("approved: true" | "approved: false"))
        && lines.next() == Some("---")
    {
        lines
            .next()
            .unwrap_or_default()
            .trim_start_matches(['\r', '\n'])
    } else {
        content
    }
}

fn first_heading(body: &str) -> Option<&str> {
    let line = body.trim_start().lines().next()?;
    let text = line.trim_start_matches('#');
    let hashes = line.len() - text.len();
    (1..=6).contains(&hashes).then_some(())?;
    let title = text.strip_prefix(' ')?.trim();
    (!title.is_empty()).then_some(title)
}

fn plan_title(state: &SessionPlanState) -> String {
    state
        .content
        .as_deref()
        .map(markdown_body)
        .and_then(first_heading)
        .map(str::to_owned)
        .or_else(|| {
            state
                .steps
                .first()
                .map(|step| step.step.split_whitespace().collect::<Vec<_>>().join(" "))
        })
        .unwrap_or_default()
}

pub(super) fn render_plan(state: &SessionPlanState, session_id: &str) -> String {
    let body = state
        .content
        .as_deref()
        .map(markdown_body)
        .unwrap_or_default()
        .trim();
    let title = plan_title(state);
    let mut document = format!(
        "---\nkianaPlan: 1\n{}\nrevision: {}\napproved: {}\n---\n\n",
        id_field(plan_id(state, session_id)),
        state.revision,
        state.approved,
    );
    let has_heading = first_heading(body).is_some();
    if !has_heading {
        document.push_str("# ");
        document.push_str(if title.is_empty() { "Plan" } else { &title });
        document.push('\n');
    }
    if !body.is_empty() {
        if !has_heading {
            document.push('\n');
        }
        document.push_str(body);
        document.push('\n');
    }

    let steps = state
        .steps
        .iter()
        .map(|step| {
            let label = step.step.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("- {} {label}\n", step.status.markdown_marker())
        })
        .collect::<String>();
    if !steps.is_empty()
        && !document
            .match_indices(&steps)
            .any(|(start, _)| start == 0 || document.as_bytes()[start - 1] == b'\n')
    {
        document.push('\n');
        document.push_str(&steps);
    }
    document
}
